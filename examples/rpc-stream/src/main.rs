//! A streaming JSON-RPC server with no configuration, and one call to it, read event by event.

use example_rpc_stream::{serve, streams};
use turul_http::hyper::{Client, Config};
use turul_http::prelude::*;
use turul_rt::prelude::*;
use turul_sse::{EventReader, StreamConfig};

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = serve(
        listener,
        streams(),
        Config::default(),
        StreamConfig::default(),
    )?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;

    let request = Request::builder()
        .method(Method::POST)
        .uri(format!("http://{}/rpc", server.local_addr()))
        .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"count"}"#))?;
    let response = client.send(request, SendOptions::default()).await?;
    let mut events = EventReader::new(response.into_body());
    while let Some(event) = events.next().await {
        println!("{}", event?.data);
    }

    server.shutdown(std::time::Duration::from_secs(1)).await;
    Ok(())
}
