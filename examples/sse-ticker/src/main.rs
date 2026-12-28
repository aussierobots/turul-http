//! Streams five events from a task on the request scope and reads them back with the decoder. With the default
//! `StreamConfig` an idle stream also sends keep-alive comments, and a stream ends when its client leaves or the server
//! shuts down.

use std::future::poll_fn;
use std::pin::Pin;
use std::time::Duration;

use http_body::Body as _;
use turul_http::http::header::{CONTENT_TYPE, HeaderValue};
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;
use turul_sse::{Decoder, Event, EventStream, Item, StreamConfig};

async fn ticker(_request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    let (sender, body) = EventStream::channel(StreamConfig::default(), cx.shutdown());
    cx.spawn(async move {
        let runtime = RuntimeHandle::current();
        for tick in 1..=5 {
            runtime
                .sleep_until(runtime.now() + Duration::from_millis(20))
                .await;
            let event = Event {
                id: Some(tick.to_string()),
                event: Some("tick".into()),
                data: format!("tick {tick}"),
                retry: None,
            };
            if sender.send(&event).await.is_err() {
                return;
            }
        }
        // Dropping the sender ends the stream.
    });
    let mut response = Response::new(body);
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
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
        .handler(ticker)
        .build()?;
    let client = Client::builder()
        .connector(TcpConnector::new(Net::current()?))
        .build()?;
    let uri: Uri = format!("http://{}/events", server.local_addr()).parse()?;
    let response = client
        .send(
            Request::builder().uri(uri).body(Body::empty())?,
            SendOptions::default(),
        )
        .await?;

    let mut body = response.into_body();
    let mut decoder = Decoder::new();
    let mut received = Vec::new();
    while let Some(frame) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {
        if let Ok(data) = frame?.into_data() {
            for item in decoder.push(data)? {
                if let Item::Event(event) = item {
                    println!(
                        "{} {}: {}",
                        event.id.as_deref().unwrap_or("-"),
                        event.event.as_deref().unwrap_or("-"),
                        event.data
                    );
                    received.push(event.data);
                }
            }
        }
    }
    assert_eq!(received, ["tick 1", "tick 2", "tick 3", "tick 4", "tick 5"]);
    server.shutdown(Duration::from_secs(1)).await;
    Ok(())
}
