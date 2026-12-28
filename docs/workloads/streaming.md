# Streaming

A stream is a response whose body is produced while it is sent. `turul-sse` frames server-sent events over it.

## A server-sent event stream

```rust,ignore
if cx.reserve_stream().is_err() { /* answer 503, having done nothing */ }
let (events, body) = EventStream::channel(StreamConfig::default(), cx.shutdown());
cx.spawn(async move {
    while let Some(event) = next().await {
        if events.send(&event).await.is_err() {
            return; // the client left, or was too slow
        }
    }
    // Dropping `events` ends the stream.
});
```

1. The handler returns the head and the body at once, so `request_timeout` does not bound the stream.
2. The producer runs on the request's scope, and is cancelled when the client goes away.
3. An idle stream sends a keep-alive comment.
4. The stream ends when its sender is dropped, when the client leaves, or cleanly when the server shuts down.

Set `Content-Type: text/event-stream` yourself. A client reads frames from the body and feeds them to `turul_sse::Decoder`. Reconnecting, and resuming from `Last-Event-ID`, are the application's: the transport replays nothing. [`rpc-stream`](../../examples/rpc-stream) runs the reservation, the client leaving and shutdown; [`sse-ticker`](../../examples/sse-ticker) reads events with their fields.

## Backpressure

A body is read only when the connection can take more, so a slow client makes `send` wait; nothing grows without bound.

| `StreamConfig` | Default | Effect |
| --- | --- | --- |
| `capacity` | 16 events | how far a producer runs ahead before `send` waits |
| `send_grace` | 10 s | a client that keeps `send` waiting this long is cut off, and sees a failed response, not a finished one |
| `keep_alive` | 15 s | a comment after this long with no event |
| `limits.max_sse_event_bytes` | 64 KiB | a larger event is refused |

`Config::write_timeout` (30 s) drops a client whose socket takes nothing while bytes wait for it. For bodies that are not events, `Body::channel(capacity, max_frame_bytes)` makes its sender wait too, but has no grace period: only `write_timeout` drops a client that stops reading.

Frames that are ready together already go out in one write. `Body::coalesce` helps only a producer that yields between frames it could have had ready. It is off by default, because it lengthens the longest gaps between events ([measured](../plans/performance.md)).
