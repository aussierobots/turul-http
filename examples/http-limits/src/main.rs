//! A server and a client with limits of their own, beside the defaults that need no setting: a stream asks for its place
//! before it does anything, and work that computes says so where it is dispatched.

use std::sync::Arc;
use std::time::Duration;

use turul_http::hyper::{Client, ClientConfig, Config, Server};
use turul_http::prelude::*;
use turul_rt::TaskClass;
use turul_rt::prelude::*;
use turul_sse::{EventStream, StreamConfig};

async fn serve(request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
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
            let (sender, body) = EventStream::channel(StreamConfig::default(), cx.shutdown());
            cx.spawn(async move { sender.closed().await });
            Response::new(body)
        }
    }
}

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Bounds every wait in `run`, so that a fault fails the run instead of hanging it.
    RuntimeHandle::current()
        .timeout(Duration::from_secs(60), run())
        .await?
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(listener)
        .handler(serve)
        .config(Config {
            max_streams: Some(1),
            ..Config::default()
        })
        .build()?;
    let client = Arc::new(
        Client::builder()
            .connector(TcpConnector::new(Net::current()?))
            .config(ClientConfig {
                max_connections_per_authority: Some(2),
                connect_timeout: Some(Duration::from_secs(5)),
                ..ClientConfig::default()
            })
            .build()?,
    );
    let addr = server.local_addr();
    let get = async |path: &str| -> Result<Response<Body>, Box<dyn std::error::Error>> {
        let request = Request::builder()
            .uri(format!("http://{addr}{path}"))
            .body(Body::empty())?;
        Ok(client.send(request, SendOptions::default()).await?)
    };

    let sum = get("/sum").await?.into_body().collect(64).await?;
    println!("computed: {}", String::from_utf8_lossy(&sum));
    assert_eq!(&sum[..], b"500500");

    let stream = get("/events").await?;
    assert_eq!(stream.status(), StatusCode::OK);
    let refused = get("/events").await?;
    println!("a second stream is answered {}", refused.status());
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    refused.into_body().collect(64).await?;

    drop(stream);
    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}
