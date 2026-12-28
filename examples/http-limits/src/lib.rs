//! A handler that asks for a stream's place before it does anything, and says where work computes, and the limits the
//! server and client are given beside the defaults that need no setting.

use std::time::Duration;

use turul_http::hyper::{ClientConfig, Config};
use turul_http::prelude::*;
use turul_rt::TaskClass;
use turul_sse::{EventStream, StreamConfig};

pub fn server_limits() -> Config {
    Config {
        max_streams: Some(1),
        ..Config::default()
    }
}

pub fn client_limits() -> ClientConfig {
    ClientConfig {
        max_connections_per_authority: Some(2),
        connect_timeout: Some(Duration::from_secs(5)),
        ..ClientConfig::default()
    }
}

pub async fn serve(request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    match request.uri().path() {
        "/sum" => {
            // Spawned on the request's scope, so it is cancelled with the request.
            let sum = cx
                .task()
                .class(TaskClass::Cpu)
                .spawn(async { (1..=1_000_u64).sum::<u64>().to_string() });
            match sum.await {
                Ok(sum) => Response::new(Body::from(sum)),
                Err(_) => status(StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
        _ => {
            // Asked before anything is done, so a refusal leaves nothing behind.
            if cx.reserve_stream().is_err() {
                return status(StatusCode::SERVICE_UNAVAILABLE);
            }
            let (sender, response) = EventStream::response(StreamConfig::default(), cx.shutdown());
            cx.spawn(async move { sender.closed().await });
            response
        }
    }
}

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}
