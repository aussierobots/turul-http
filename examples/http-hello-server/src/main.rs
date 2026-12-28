//! Serves an async function. Given an address it serves there until stopped; without one it calls itself and exits:
//!
//! ```text
//! cargo run -p example-http-hello-server -- 127.0.0.1:8080
//! curl http://127.0.0.1:8080/hello
//! ```

use example_http_hello_server::hello;
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let asked = std::env::args().nth(1);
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
    let request = Request::builder()
        .uri(format!("http://{}/hello", server.local_addr()))
        .body(Body::empty())?;
    let response = client.send(request, SendOptions::default()).await?;
    let body = response.into_body().collect(1024).await?;
    println!("{}", String::from_utf8_lossy(&body));
    server.shutdown(std::time::Duration::from_secs(1)).await;
    Ok(())
}
