//! Serves the ticker and reads its events.

use example_sse_ticker::ticker;
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;
use turul_sse::EventReader;

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(listener)
        .handler(ticker)
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    let request = Request::builder()
        .uri(format!("http://{}/events", server.local_addr()))
        .body(Body::empty())?;
    let response = client.send(request, SendOptions::default()).await?;
    let mut events = EventReader::new(response.into_body());
    while let Some(event) = events.next().await {
        println!("{}", event?.data);
    }
    server.shutdown(std::time::Duration::from_secs(1)).await;
    Ok(())
}
