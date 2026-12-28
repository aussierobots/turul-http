//! `EventReader` over bodies made here, and `EventStream::response` as a server sends it.

use std::time::Duration;

use bytes::Bytes;
use turul_http::{Body, BodyError};
use turul_rt::Runtime;
use turul_sse::{Decoder, Event, EventReader, EventStream, ReadError, StreamConfig};

fn run<F: Future>(future: F) -> F::Output {
    // The backend comes from `TURUL_BACKEND`, and both are built in.
    let runtime = Runtime::builder().build().expect("a runtime");
    let handle = runtime.handle();
    runtime.block_on(async {
        handle
            .clone()
            .timeout(Duration::from_secs(30), future)
            .await
            .expect("finished within its limit")
    })
}

/// A body that yields `chunks` one frame each, then ends.
fn chunked(chunks: &[&'static str]) -> Body {
    let (sender, body) = Body::channel(chunks.len().max(1), 1024);
    for chunk in chunks {
        // There is room for every chunk, so no send waits.
        let sent = std::pin::pin!(sender.send(Bytes::from_static(chunk.as_bytes())))
            .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
        assert!(matches!(sent, std::task::Poll::Ready(Ok(()))));
    }
    body
}

async fn data(events: &mut EventReader) -> Option<String> {
    events
        .next()
        .await
        .map(|event| event.expect("an event").data)
}

#[test]
fn events_split_anywhere_arrive_in_order_with_their_ids_and_retry() {
    run(async {
        let mut events = EventReader::new(chunked(&[
            ": keep-alive\n\nid: 1\nda",
            "ta: a\n\nretry: 250\nid: 2\nevent: tick\ndata: b\n\ndata: c\n",
            "\nid: 9\n\ndata: unfinished",
        ]));
        assert_eq!(events.last_event_id(), None);
        let first = events.next().await.unwrap().unwrap();
        assert_eq!((first.id.as_deref(), first.data.as_str()), (Some("1"), "a"));
        assert_eq!(events.last_event_id(), Some("1"));
        let second = events.next().await.unwrap().unwrap();
        assert_eq!(second.event.as_deref(), Some("tick"));
        assert_eq!(events.last_event_id(), Some("2"));
        assert_eq!(events.retry(), Some(250));
        assert_eq!(data(&mut events).await.as_deref(), Some("c"));
        // The unfinished event is not delivered, and the `id` sent with no data still counts.
        assert_eq!(data(&mut events).await, None);
        assert_eq!(events.last_event_id(), Some("9"));
        assert_eq!(data(&mut events).await, None);
    });
}

#[test]
fn an_id_is_not_reported_before_its_event_is_delivered() {
    run(async {
        let mut events = EventReader::new(chunked(&["id: 1\ndata: a\n\nid: 2\ndata: b\n\n"]));
        data(&mut events).await;
        assert_eq!(events.last_event_id(), Some("1"));
        data(&mut events).await;
        assert_eq!(events.last_event_id(), Some("2"));
    });
}

#[test]
fn a_failed_body_is_an_error_and_not_an_end() {
    run(async {
        let (sender, body) = Body::channel(4, 1024);
        sender
            .send(Bytes::from_static(b"data: a\n\n"))
            .await
            .unwrap();
        let mut events = EventReader::new(body);
        assert_eq!(data(&mut events).await.as_deref(), Some("a"));
        sender.fail(BodyError::Disconnected);
        assert!(matches!(events.next().await, Some(Err(ReadError::Body(_)))));
        assert!(events.next().await.is_none());
    });
}

#[test]
fn an_event_over_the_limit_is_an_error_and_ends_the_reader() {
    run(async {
        let body = chunked(&["data: 123456789\n\n", "data: a\n\n"]);
        let mut events = EventReader::with_decoder(body, Decoder::with_limit(8));
        assert!(
            matches!(events.next().await, Some(Err(ReadError::Decode(error))) if error.limit == 8)
        );
        assert!(events.next().await.is_none());
    });
}

#[test]
fn a_wait_for_the_next_event_can_be_given_up_without_losing_it() {
    run(async {
        let (sender, body) = Body::channel(4, 1024);
        let mut events = EventReader::new(body);
        sender.send(Bytes::from_static(b"data: hal")).await.unwrap();
        let handle = turul_rt::RuntimeHandle::current();
        let waited = handle
            .timeout(Duration::from_millis(20), events.next())
            .await;
        assert!(waited.is_err(), "half an event is no event");
        sender.send(Bytes::from_static(b"f\n\n")).await.unwrap();
        assert_eq!(data(&mut events).await.as_deref(), Some("half"));
    });
}

#[test]
fn the_body_is_read_only_as_events_are_asked_for() {
    run(async {
        let (sender, body) = Body::channel(1, 1024);
        let mut events = EventReader::new(body);
        sender
            .send(Bytes::from_static(b"data: a\n\n"))
            .await
            .unwrap();
        let handle = turul_rt::RuntimeHandle::current();
        let second = sender.send(Bytes::from_static(b"data: b\n\n"));
        let mut second = std::pin::pin!(second);
        let held = handle
            .timeout(Duration::from_millis(20), second.as_mut())
            .await;
        assert!(
            held.is_err(),
            "the producer waits while nothing is asked for"
        );
        assert_eq!(data(&mut events).await.as_deref(), Some("a"));
        second.await.unwrap();
        assert_eq!(data(&mut events).await.as_deref(), Some("b"));
        drop(events);
        sender.closed().await;
    });
}

#[test]
fn a_stream_response_says_what_it_is_and_carries_what_is_sent() {
    run(async {
        let shutdown = turul_rt::CancellationToken::new();
        let (sender, response) = EventStream::response(StreamConfig::default(), &shutdown);
        assert_eq!(response.status(), turul_http::StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        assert_eq!(response.headers()["cache-control"], "no-cache");
        let event = Event {
            id: Some("7".into()),
            data: "hello".into(),
            ..Event::default()
        };
        sender.send(&event).await.unwrap();
        drop(sender);
        let mut events = EventReader::new(response.into_body());
        assert_eq!(events.next().await.unwrap().unwrap(), event);
        assert!(events.next().await.is_none());
    });
}

#[test]
fn the_resume_id_never_passes_an_event_that_was_not_delivered() {
    run(async {
        // Cut inside the second event, by a failure and by a clean end.
        for fail in [true, false] {
            let (sender, body) = Body::channel(4, 1024);
            let mut events = EventReader::new(body);
            let chunk = Bytes::from_static(b"id: 1\ndata: a\n\nid: 2\ndata: ha");
            sender.send(chunk).await.unwrap();
            assert_eq!(data(&mut events).await.as_deref(), Some("a"));
            if fail {
                sender.fail(BodyError::Disconnected);
                assert!(matches!(events.next().await, Some(Err(ReadError::Body(_)))));
            } else {
                drop(sender);
                assert!(events.next().await.is_none());
            }
            assert_eq!(events.last_event_id(), Some("1"));
        }
        // A chunk over the limit loses the events it had completed, and their ids with them.
        let body = chunked(&[
            "id: 1\ndata: a\n\n",
            "id: 2\ndata: b\n\ndata: 123456789\n\n",
        ]);
        let mut events = EventReader::with_decoder(body, Decoder::with_limit(8));
        data(&mut events).await;
        assert!(matches!(
            events.next().await,
            Some(Err(ReadError::Decode(_)))
        ));
        assert!(events.next().await.is_none());
        assert_eq!(events.last_event_id(), Some("1"));
    });
}
