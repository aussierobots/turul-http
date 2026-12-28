# turul-sse

Server-sent events encoder and io-free decoder. With the `stream` feature, on [turul-http](https://github.com/aussierobots/turul-http):

- a handler answers with `let (events, response) = EventStream::response(StreamConfig::default(), cx.shutdown());` and sends with `events.send(&event).await`;
- a client reads with `let mut events = EventReader::new(response.into_body());` and `while let Some(event) = events.next().await`.

Part of [turul-http](https://github.com/aussierobots/turul-http). Design: [ADR-001](https://github.com/aussierobots/turul-http/blob/main/docs/adr/ADR-001-http-streaming-contract.md), [ADR-002](https://github.com/aussierobots/turul-http/blob/main/docs/adr/ADR-002-public-surface-and-backend-selection.md). Pre-release; see the crate documentation; not published.
