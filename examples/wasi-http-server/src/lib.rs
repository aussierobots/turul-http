//! A `wasi:http` component: a host runs it once for each request. For targets other than `wasm32-wasip2` it is empty.
//! To run it, with `wasmtime` installed:
//!
//! ```text
//! cargo build -p example-wasi-http-server --target wasm32-wasip2
//! wasmtime serve -S cli target/wasm32-wasip2/debug/example_wasi_http_server.wasm
//! curl -d hello http://127.0.0.1:8080/echo
//! ```
//!
//! - `POST /echo` answers with the request body
//! - `GET /events` streams five events; `/events?forever` streams until the client leaves
//! - `GET /slow` takes longer than the request timeout
//! - `POST /call?URL` posts to `URL` and answers with what it said
#![forbid(unsafe_code)]
#![cfg(all(target_arch = "wasm32", target_env = "p2"))]

use std::time::Duration;

use turul_http::wasi::wasip2::exports::http::incoming_handler::Guest;
use turul_http::wasi::wasip2::http::types::{IncomingRequest, ResponseOutparam};
use turul_http::wasi::{ServeConfig, WasiClient, serve, wasip2};
use turul_http::{
    Body, Bytes, HttpClient, Request, RequestContext, Response, SendOptions, StatusCode,
};
use turul_rt::{Runtime, RuntimeHandle};

const MAX_BODY: usize = 1024 * 1024;

struct Component;
wasip2::http::proxy::export!(Component);

impl Guest for Component {
    fn handle(request: IncomingRequest, outparam: ResponseOutparam) {
        let runtime = Runtime::builder().build().expect("the runtime builds");
        let handle = runtime.handle();
        let asked = request.path_with_query().unwrap_or_default();
        runtime.block_on(async {
            let inner = handle.clone();
            let handler =
                move |request: Request<Body>, cx: RequestContext| route(inner.clone(), request, cx);
            let mut config = ServeConfig::default();
            config.limits.max_body_bytes = MAX_BODY;
            config.request_timeout = Some(Duration::from_secs(2));
            serve(&handler, &handle, &config, request, outparam).await;
            // The host keeps a component's standard error: one line for each request that has ended.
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
        "/echo" => match request.into_body().collect(MAX_BODY).await {
            Ok(bytes) => Response::new(Body::full(bytes)),
            Err(error) => text(StatusCode::PAYLOAD_TOO_LARGE, error.to_string()),
        },
        // Events 200 ms apart, sent as they are made.
        "/events" => {
            let (sender, body) = Body::channel(1, 1024);
            cx.spawn(async move {
                let count = if query == "forever" { u64::MAX } else { 5 };
                for number in 0..count {
                    let event = Bytes::from(format!("data: {number}\n\n"));
                    if sender.send(event).await.is_err() {
                        return;
                    }
                    runtime
                        .sleep_until(runtime.now() + Duration::from_millis(200))
                        .await;
                }
            });
            Response::new(body)
        }
        "/slow" => {
            runtime
                .sleep_until(runtime.now() + Duration::from_secs(10))
                .await;
            text(StatusCode::OK, "too late".to_owned())
        }
        "/call" => call(runtime, query).await,
        _ => text(StatusCode::NOT_FOUND, "no such path".to_owned()),
    }
}

async fn call(runtime: RuntimeHandle, url: String) -> Response<Body> {
    let Ok(outgoing) = Request::post(url).body(Body::from("from the component")) else {
        return text(StatusCode::BAD_REQUEST, "no address to call".to_owned());
    };
    let options = SendOptions {
        deadline: Some(runtime.now() + Duration::from_secs(1)),
        cancel: None,
    };
    let answer = match WasiClient::new(runtime).send(outgoing, options).await {
        Ok(response) => response.into_body().collect(MAX_BODY).await,
        Err(error) => return text(StatusCode::BAD_GATEWAY, error.to_string()),
    };
    match answer {
        Ok(bytes) => text(
            StatusCode::OK,
            format!("said: {}", String::from_utf8_lossy(&bytes)),
        ),
        Err(error) => text(StatusCode::BAD_GATEWAY, error.to_string()),
    }
}

fn text(status: StatusCode, body: String) -> Response<Body> {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
}
