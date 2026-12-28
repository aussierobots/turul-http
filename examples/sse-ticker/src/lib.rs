//! Streams five events from a task on the request scope. With the default `StreamConfig` an idle stream also sends
//! keep-alive comments, and a stream ends when its client leaves or the server shuts down.

use std::time::Duration;

use turul_http::prelude::*;
use turul_rt::prelude::*;
use turul_sse::{Event, EventStream, StreamConfig};

pub async fn ticker(_request: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    let (sender, response) = EventStream::response(StreamConfig::default(), cx.shutdown());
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
    response
}
