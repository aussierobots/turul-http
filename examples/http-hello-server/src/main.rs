//! Serves requests with an async function, then calls the server with the client and shuts it down. Given an address,
//! it serves there until stopped instead:
//!
//! ```text
//! cargo run -p example-http-hello-server -- 127.0.0.1:8080
//! curl http://127.0.0.1:8080/hello
//! ```

use std::time::Duration;

use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;

async fn hello(request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    match request.uri().path() {
        "/hello" => Response::new(Body::from(format!("hello from request {}", cx.request_id))),
        _ => {
            let mut missing = Response::new(Body::from("no such page"));
            *missing.status_mut() = StatusCode::NOT_FOUND;
            missing
        }
    }
}

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A server asked for by address runs until it fails. The run that calls itself is bounded, so that a fault fails it
    // instead of hanging it.
    match std::env::args().nth(1) {
        Some(address) => run(Some(address)).await,
        None => {
            RuntimeHandle::current()
                .timeout(Duration::from_secs(60), run(None))
                .await?
        }
    }
}

async fn run(asked: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    let address = asked.as_deref().unwrap_or("127.0.0.1:0").parse()?;
    let listener = TcpListener::bind(address).await?;
    let mut server = Server::builder()
        .listener(listener)
        .handler(hello)
        .build()?;
    if asked.is_some() {
        println!("listening on http://{}", server.local_addr());
        return Err(server.failed().await.into());
    }
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;

    for path in ["/hello", "/elsewhere"] {
        let uri: Uri = format!("http://{}{path}", server.local_addr()).parse()?;
        let request = Request::builder().uri(uri).body(Body::empty())?;
        let response = client.send(request, SendOptions::default()).await?;
        let status = response.status();
        let body = response.into_body().collect(1024).await?;
        println!("{path}: {status} {}", String::from_utf8_lossy(&body));
        assert_eq!(status == StatusCode::OK, path == "/hello");
    }
    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}
