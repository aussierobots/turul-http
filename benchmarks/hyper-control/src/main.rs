//! `hyper-control serve WORKERS`: prints `listening ADDR` and serves until a line arrives on standard input or it ends.
//!
//! `CONTROL_NATIVE` puts the same hyper server on a native runtime instead, on the facade's sockets, with the scheduler
//! named by `TURUL_RT_NATIVE_CANDIDATE`.

#![forbid(unsafe_code)]

// The transport's own adapter and connection timer, so that a control differs from the server it is compared against by
// the server alone.
#[path = "../../../crates/turul-http/src/hyper/bridge.rs"]
mod bridge;
#[allow(dead_code)]
#[path = "../../../crates/turul-http/src/socket.rs"]
mod socket;
#[path = "../../../crates/turul-http/src/hyper/timer.rs"]
mod timer;

use std::sync::Arc;

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpListener;
use turul_http_rpc::Control;

type Failed = Box<dyn std::error::Error>;

async fn answer(
    control: Arc<Control>,
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    let path = request.uri().path().to_owned();
    let body = request.into_body().collect().await?.to_bytes();
    let (status, reply) = control.answer(&path, &body).await;
    let mut response = Response::new(Full::new(Bytes::from(reply)));
    *response.status_mut() = status.try_into().expect("a status");
    if path == "/rpc" && status == 200 {
        response
            .headers_mut()
            .insert("content-type", "application/json".parse().expect("a value"));
    }
    Ok(response)
}

/// The same server on a native runtime, with the transport's own stream adapter and connection timer.
fn native(workers: usize) -> Result<(), Failed> {
    let scheduler = std::env::var("TURUL_RT_NATIVE_CANDIDATE")?;
    let runtime = turul_rt::Runtime::builder()
        .backend("native")
        .scheduler(scheduler)
        .worker_threads(workers)
        .build()?;
    let handle = runtime.handle();
    runtime.block_on(async {
        let listener = turul_rt::net::TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
        println!("listening {}", listener.local_addr()?);
        let control = Arc::new(Control::default());
        let spawner = handle.clone();
        drop(spawner.spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let (control, timers) = (Arc::clone(&control), handle.clone());
                drop(handle.spawn(async move {
                    let service = service_fn(move |request| answer(Arc::clone(&control), request));
                    let mut builder = http1::Builder::new();
                    builder.timer(timer::ConnectionTimer::new(timers));
                    if std::env::var_os("TURUL_RPC_NO_TIMEOUTS").is_some() {
                        builder.header_read_timeout(None);
                    }
                    let _ = builder
                        .serve_connection(bridge::Io::new(stream), service)
                        .await;
                }));
            }
        }));
        Ok::<(), Failed>(())
    })?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(())
}

// A control is a plain tokio server, spawned the way one is.
#[allow(clippy::disallowed_methods)]
fn main() -> Result<(), Failed> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, workers] = args.as_slice() else {
        return Err("usage: serve WORKERS".into());
    };
    if mode != "serve" {
        return Err("usage: serve WORKERS".into());
    }
    if std::env::var_os("CONTROL_NATIVE").is_some() {
        return native(workers.parse()?);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers.parse()?)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        println!("listening {}", listener.local_addr()?);
        let control = Arc::new(Control::default());
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let _ = stream.set_nodelay(true);
                let control = Arc::clone(&control);
                tokio::spawn(async move {
                    let service = service_fn(move |request| answer(Arc::clone(&control), request));
                    // A connection the load drops is not the server's failure.
                    let mut builder = http1::Builder::new();
                    builder.timer(TokioTimer::new());
                    if std::env::var_os("TURUL_RPC_NO_TIMEOUTS").is_some() {
                        builder.header_read_timeout(None);
                    }
                    let _ = builder
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        let mut line = String::new();
        BufReader::new(tokio::io::stdin())
            .read_line(&mut line)
            .await?;
        Ok::<_, Failed>(())
    })
}
