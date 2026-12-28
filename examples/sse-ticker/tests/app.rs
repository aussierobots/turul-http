use std::time::Duration;

use example_sse_ticker::ticker;
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::Runtime;
use turul_rt::prelude::*;
use turul_sse::EventReader;

type Error = Box<dyn std::error::Error>;

/// Runs a test on the backend `TURUL_BACKEND` names, and bounds its waits, so that a fault fails it instead of
/// hanging it.
fn run(test: impl Future<Output = Result<(), Error>>) -> Result<(), Error> {
    let runtime = Runtime::builder().build()?;
    let handle = runtime.handle();
    runtime.block_on(async move { handle.timeout(Duration::from_secs(60), test).await? })
}

async fn start() -> Result<(Server, Client<TcpConnector<Net>>), Error> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder()
        .listener(listener)
        .handler(ticker)
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    Ok((server, client))
}

#[test]
fn five_events_arrive_with_their_ids_and_names_and_the_stream_ends() -> Result<(), Error> {
    run(async {
        let (server, client) = start().await?;
        let request = Request::builder()
            .uri(format!("http://{}/events", server.local_addr()))
            .body(Body::empty())?;
        let response = client.send(request, SendOptions::default()).await?;
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let mut events = EventReader::new(response.into_body());
        for tick in 1..=5 {
            let event = events.next().await.expect("an event")?;
            assert_eq!(event.id, Some(tick.to_string()));
            assert_eq!(event.event.as_deref(), Some("tick"));
            assert_eq!(event.data, format!("tick {tick}"));
        }
        assert!(events.next().await.is_none());
        server.shutdown(Duration::from_secs(1)).await;
        Ok(())
    })
}
