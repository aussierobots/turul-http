//! Serves the JSON endpoint and posts to it once.

use example_http_json_echo::echo;
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder().listener(listener).handler(echo).build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("http://{}/", server.local_addr()))
        .body(Body::from(r#"{"name":"turul","tags":[1,2]}"#))?;
    let response = client.send(request, SendOptions::default()).await?;
    let reply = response.into_body().collect(4096).await?;
    println!("{}", String::from_utf8_lossy(&reply));
    server.shutdown(std::time::Duration::from_secs(1)).await;
    Ok(())
}
