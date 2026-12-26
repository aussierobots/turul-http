//! `http-cost VARIANT REQUESTS`: one connection over an in-memory pipe, client and server on one thread, one request
//! after another. Each variant adds or removes one part of the HTTP path, so that the difference between two of them
//! is what that part costs.

#![forbid(unsafe_code)]

// The adapter and the connection timer are the transport's own sources, not copies.
#[path = "../../../crates/turul-http/src/hyper/bridge.rs"]
mod bridge;
#[allow(dead_code)]
#[path = "../../../crates/turul-http/src/socket.rs"]
mod socket;
#[path = "../../../crates/turul-http/src/hyper/timer.rs"]
mod timer;

use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::io::{self, Read as _};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use futures_io::{AsyncRead, AsyncWrite};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use turul_http::hyper::{Config, Server};
use turul_http::{Body, Request, RequestContext, Response};
use turul_rt::{Runtime, RuntimeHandle};
use turul_rt_core::BoxFuture;
use turul_rt_core::net::Listener;

#[cfg(feature = "count")]
#[global_allocator]
static ALLOCATOR: dhat::Alloc = dhat::Alloc;

const REQUEST: &[u8] = b"POST /rpc HTTP/1.1\r\nhost: bench\r\ncontent-length: 45\r\n\r\n{\"jsonrpc\":\"2.0\",\"method\":\"ping\",\"id\":123456}";

/// One direction of the pipe.
#[derive(Default)]
struct Half {
    data: VecDeque<u8>,
    reader: Option<Waker>,
}

struct Pipe {
    incoming: Arc<Mutex<Half>>,
    outgoing: Arc<Mutex<Half>>,
}

fn pipe() -> (Pipe, Pipe) {
    let (there, back) = (Arc::<Mutex<Half>>::default(), Arc::<Mutex<Half>>::default());
    (
        Pipe {
            incoming: Arc::clone(&there),
            outgoing: Arc::clone(&back),
        },
        Pipe {
            incoming: back,
            outgoing: there,
        },
    )
}

impl Pipe {
    fn put(&self, bytes: &[u8]) {
        let mut half = self.outgoing.lock().unwrap();
        half.data.extend(bytes);
        let reader = half.reader.take();
        drop(half);
        if let Some(reader) = reader {
            reader.wake();
        }
    }
}

impl AsyncRead for Pipe {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let mut half = self.incoming.lock().unwrap();
        if half.data.is_empty() {
            half.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        Poll::Ready(half.data.read(buf))
    }
}

impl AsyncWrite for Pipe {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.put(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// The pipe as hyper's stream with no buffer between: the floor the adapter is measured against.
struct Direct(Pipe);

impl hyper::rt::Read for Direct {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut buf: hyper::rt::ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let mut half = self.0.incoming.lock().unwrap();
        if half.data.is_empty() {
            half.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let read = {
            let front = half.data.as_slices().0;
            let read = front.len().min(buf.remaining());
            buf.put_slice(&front[..read]);
            read
        };
        half.data.drain(..read);
        Poll::Ready(Ok(()))
    }
}

impl hyper::rt::Write for Direct {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.put(buf);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Hands out one pipe and then waits for ever.
struct Once {
    pipe: Mutex<Option<Pipe>>,
    taken: AtomicBool,
}

impl Listener for Once {
    type Io = Pipe;

    fn accept(&self) -> BoxFuture<'_, io::Result<(Pipe, SocketAddr)>> {
        Box::pin(async move {
            if !self.taken.swap(true, Ordering::SeqCst) {
                let pipe = self.pipe.lock().unwrap().take().expect("one pipe");
                return Ok((pipe, SocketAddr::from(([127, 0, 0, 1], 1))));
            }
            std::future::pending().await
        })
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(SocketAddr::from(([127, 0, 0, 1], 1)))
    }
}

async fn plain(
    request: hyper::Request<Incoming>,
) -> Result<hyper::Response<Full<Bytes>>, hyper::Error> {
    let _ = request.into_body().collect().await?.to_bytes();
    Ok(hyper::Response::new(Full::new(Bytes::from_static(b"hi"))))
}

async fn serve_plain<I>(io: I, timer: Option<RuntimeHandle>, boxes: usize)
where
    I: hyper::rt::Read + hyper::rt::Write + Unpin,
{
    let mut builder = http1::Builder::new();
    if let Some(runtime) = timer {
        builder.timer(timer::ConnectionTimer::new(runtime));
    }
    type Answer =
        Pin<Box<dyn Future<Output = Result<hyper::Response<Full<Bytes>>, hyper::Error>> + Send>>;
    let served = match boxes {
        0 => builder.serve_connection(io, service_fn(plain)).await,
        1 => {
            builder
                .serve_connection(
                    io,
                    service_fn(|request| -> Answer { Box::pin(plain(request)) }),
                )
                .await
        }
        _ => {
            builder
                .serve_connection(
                    io,
                    service_fn(|request| -> Answer {
                        let inner: Answer = Box::pin(plain(request));
                        Box::pin(inner)
                    }),
                )
                .await
        }
    };
    served.expect("the connection is served");
}

async fn drive(io: &mut Pipe, requests: u64) {
    let mut got = Vec::with_capacity(512);
    let mut chunk = [0_u8; 512];
    for _ in 0..requests {
        io.put(REQUEST);
        got.clear();
        while !got.ends_with(b"\r\n\r\nhi") {
            let read = poll_fn(|cx| Pin::new(&mut *io).poll_read(cx, &mut chunk))
                .await
                .unwrap();
            got.extend_from_slice(&chunk[..read]);
        }
    }
    assert!(got.starts_with(b"HTTP/1.1 200"));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [variant, requests] = args.as_slice() else {
        panic!("usage: VARIANT REQUESTS");
    };
    let requests: u64 = requests.parse().expect("a number");
    let runtime = Runtime::builder()
        .backend("tokio")
        .current_thread()
        .build()
        .expect("runtime builds");
    let handle = runtime.handle();
    #[cfg(feature = "count")]
    let _profiler = match std::env::var("SITES") {
        Ok(file) => dhat::Profiler::builder().file_name(file).build(),
        Err(_) => dhat::Profiler::builder().testing().build(),
    };
    runtime.block_on(async {
        let (server_end, mut client_end) = pipe();
        let mut server = None;
        match variant.as_str() {
            "direct" => drop(handle.spawn(serve_plain(Direct(server_end), None, 0))),
            "bridge" => drop(handle.spawn(serve_plain(bridge::Io::new(server_end), None, 0))),
            "bridge-timer" => drop(handle.spawn(serve_plain(
                bridge::Io::new(server_end),
                Some(handle.clone()),
                0,
            ))),
            "bridge-box1" => drop(handle.spawn(serve_plain(bridge::Io::new(server_end), None, 1))),
            "bridge-box2" => drop(handle.spawn(serve_plain(bridge::Io::new(server_end), None, 2))),
            turul => {
                let listener = Once {
                    pipe: Mutex::new(Some(server_end)),
                    taken: AtomicBool::new(false),
                };
                let mut config = Config::default();
                if turul == "turul-notimeouts" {
                    config.request_timeout = None;
                    config.header_read_timeout = None;
                    config.write_timeout = None;
                }
                let ask = match turul {
                    "turul" | "turul-notimeouts" => 0,
                    "turul-token" => 1,
                    "turul-spawn" => 2,
                    other => panic!("no variant {other}"),
                };
                let handler = move |request: Request<Body>, cx: RequestContext| async move {
                    let _ = request.into_body().collect(1 << 20).await;
                    if ask == 1 {
                        std::hint::black_box(cx.shutdown());
                    }
                    if ask == 2 {
                        drop(cx.spawn(async {}));
                    }
                    Response::new(Body::from("hi"))
                };
                server = Some(
                    Server::builder()
                        .listener(listener)
                        .handler(handler)
                        .config(config)
                        .runtime(&handle)
                        .build()
                        .expect("server builds"),
                );
            }
        }
        // The client is a task beside the server, so a wake between them stays in the runtime's queue.
        let variant = variant.clone();
        handle
            .spawn(async move {
                // Outside the count: the first requests make the connection's buffers.
                drive(&mut client_end, 100).await;
                #[cfg(feature = "count")]
                let before = std::env::var_os("SITES")
                    .is_none()
                    .then(dhat::HeapStats::get);
                // The benchmark times itself; the transport's clock is what it measures.
                #[allow(clippy::disallowed_methods)]
                let started = Instant::now();
                drive(&mut client_end, requests).await;
                let nanos = started.elapsed().as_nanos() as f64 / requests as f64;
                #[cfg(feature = "count")]
                if let Some(before) = before {
                    let after = dhat::HeapStats::get();
                    print!(
                        "allocations={:.2}\tbytes={:.0}\t",
                        (after.total_blocks - before.total_blocks) as f64 / requests as f64,
                        (after.total_bytes - before.total_bytes) as f64 / requests as f64,
                    );
                }
                println!("variant={variant}\trequests={requests}\tns={nanos:.1}");
            })
            .await
            .expect("the client finishes");
        drop(server);
    });
}
