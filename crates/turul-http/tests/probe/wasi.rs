//! A component for the checks of the `wasi:http` adapter that the example has no reason to show: trailers both ways, a
//! cancelled call, a timeout releasing a handler's tasks and a client that leaves a silent stream.
//! `scripts/check-wasm.sh` runs it under `wasmtime serve`, beside `scripts/host-test-server.py`. For targets other than
//! `wasm32-wasip2` it is empty.
#![forbid(unsafe_code)]
#![cfg(all(target_arch = "wasm32", target_env = "p2"))]

use std::future::{pending, poll_fn};
use std::pin::Pin;
use std::time::Duration;

use http_body::Body as _;
use turul_http::http::HeaderValue;
use turul_http::wasi::wasip2::exports::http::incoming_handler::Guest;
use turul_http::wasi::wasip2::http::types::{IncomingRequest, ResponseOutparam};
use turul_http::wasi::{ServeConfig, WasiClient, serve, wasip2};
use turul_http::{
    Body, BodyError, Bytes, HeaderMap, HttpClient, Request, RequestContext, Response, SendOptions,
};
use turul_rt::{CancellationToken, Runtime, RuntimeHandle};

const CHECKSUM: &str = "x-checksum";

struct Probe;
wasip2::http::proxy::export!(Probe);

impl Guest for Probe {
    fn handle(request: IncomingRequest, outparam: ResponseOutparam) {
        let runtime = Runtime::builder().build().expect("the runtime builds");
        let handle = runtime.handle();
        let asked = request.path_with_query().unwrap_or_default();
        runtime.block_on(async {
            let inner = handle.clone();
            let handler =
                move |request: Request<Body>, cx: RequestContext| route(inner.clone(), request, cx);
            let config = ServeConfig {
                request_timeout: Some(Duration::from_secs(2)),
                ..ServeConfig::default()
            };
            serve(&handler, &handle, &config, request, outparam).await;
            // A turn for tasks that were cancelled, while the runtime still stands: what is released by now was
            // released by the adapter, and what only its teardown drops is reported after this.
            handle
                .sleep_until(handle.now() + Duration::from_millis(100))
                .await;
            eprintln!("served {asked}");
        });
    }
}

async fn route(
    runtime: RuntimeHandle,
    request: Request<Body>,
    cx: RequestContext,
) -> Response<Body> {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or("").to_owned();
    match path.as_str() {
        // Answers with the request's data and, as its own trailer, the request's.
        "/trailers" => match read(request.into_body()).await {
            Ok((data, checksum)) => {
                let checksum = checksum.unwrap_or(HeaderValue::from_static("none"));
                let mut response = Response::new(with_trailer(data, checksum).await);
                response
                    .headers_mut()
                    .insert("trailer", HeaderValue::from_static(CHECKSUM));
                response
            }
            Err(error) => Response::new(Body::from(error.to_string())),
        },
        "/call-trailers" => Response::new(Body::from(call_trailers(runtime, query).await)),
        "/call-cancel" => Response::new(Body::from(call_cancel(runtime, query).await)),
        // Never answers, with a task of the request's still running: the timeout has to release it.
        "/held" => {
            let released = Released;
            drop(cx.spawn(async move {
                let _released = released;
                pending::<()>().await;
            }));
            pending().await
        }
        // One event, then nothing but keep-alives, which are all that can find the client gone.
        "/quiet" => {
            let (sender, body) = Body::channel(1, 64);
            drop(cx.spawn(async move {
                if sender.send(Bytes::from("data: 0\n\n")).await.is_ok() {
                    sender.closed().await;
                }
            }));
            Response::new(body.heartbeat(Duration::from_millis(200), Bytes::from(": alive\n\n")))
        }
        _ => Response::new(Body::from("no such path")),
    }
}

/// Says when it is dropped.
struct Released;

impl Drop for Released {
    fn drop(&mut self) {
        eprintln!("released");
    }
}

/// A body's data and its checksum trailer.
async fn read(mut body: Body) -> Result<(Vec<u8>, Option<HeaderValue>), BodyError> {
    let mut data = Vec::new();
    let mut checksum = None;
    while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
        match frame?.into_data() {
            Ok(bytes) => data.extend_from_slice(&bytes),
            Err(frame) => {
                if let Ok(trailers) = frame.into_trailers() {
                    checksum = trailers.get(CHECKSUM).cloned();
                }
            }
        }
    }
    Ok((data, checksum))
}

/// A body of `data` followed by a checksum trailer.
async fn with_trailer(data: impl Into<Bytes>, checksum: HeaderValue) -> Body {
    let (sender, body) = Body::channel(2, 64 * 1024);
    sender.send(data.into()).await.expect("room for the data");
    let mut trailers = HeaderMap::new();
    trailers.insert(CHECKSUM, checksum);
    sender
        .send_trailers(trailers)
        .await
        .expect("room for the trailer");
    body
}

/// Posts a body with a trailer to `url` and says what came back.
async fn call_trailers(runtime: RuntimeHandle, url: String) -> String {
    let body = with_trailer("ping", HeaderValue::from_static("from-component")).await;
    let Ok(request) = Request::post(url).header("trailer", CHECKSUM).body(body) else {
        return "no address to call".to_owned();
    };
    let response = match WasiClient::new(runtime)
        .send(request, SendOptions::default())
        .await
    {
        Ok(response) => response,
        Err(error) => return error.to_string(),
    };
    match read(response.into_body()).await {
        Ok((data, checksum)) => format!(
            "{}; response trailer {}",
            String::from_utf8_lossy(&data),
            checksum
                .as_ref()
                .and_then(|value| value.to_str().ok())
                .unwrap_or("none")
        ),
        Err(error) => error.to_string(),
    }
}

/// Cancels a call that `base` never answers, and says how it ended and whether the server saw it go. The server is
/// asked from inside the same invocation, so the host tearing the component down cannot pass for the cancellation.
async fn call_cancel(runtime: RuntimeHandle, base: String) -> String {
    let client = WasiClient::new(runtime.clone());
    let before = get(&client, format!("{base}/let-go")).await;
    let token = CancellationToken::new();
    let stopper = token.clone();
    let later = runtime.clone();
    drop(runtime.spawn(async move {
        later
            .sleep_until(later.now() + Duration::from_millis(200))
            .await;
        stopper.cancel();
    }));
    let Ok(request) = Request::get(format!("{base}/hold")).body(Body::empty()) else {
        return "no address to call".to_owned();
    };
    let options = SendOptions {
        deadline: None,
        cancel: Some(token),
    };
    let outcome = match client.send(request, options).await {
        Ok(_) => "answered".to_owned(),
        Err(error) => error.to_string(),
    };
    runtime
        .sleep_until(runtime.now() + Duration::from_millis(500))
        .await;
    let seen = if get(&client, format!("{base}/let-go")).await == before {
        "the server still has its reader"
    } else {
        "the server saw it leave"
    };
    format!("{outcome}; {seen}")
}

async fn get(client: &WasiClient, url: String) -> String {
    let Ok(request) = Request::get(url).body(Body::empty()) else {
        return "no address to call".to_owned();
    };
    let response = match client.send(request, SendOptions::default()).await {
        Ok(response) => response,
        Err(error) => return error.to_string(),
    };
    match response.into_body().collect(64).await {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => error.to_string(),
    }
}
