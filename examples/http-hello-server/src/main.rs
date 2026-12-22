//! Serves requests with a closure handler, then calls the server with the client and shuts it down.

use std::time::Duration;

use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::net::TcpListener;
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

#[turul_rt::main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(listener)
        .handler(hello)
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;

    for path in ["/hello", "/elsewhere"] {
        let uri: turul_http::Uri = format!("http://{}{path}", server.local_addr()).parse()?;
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
