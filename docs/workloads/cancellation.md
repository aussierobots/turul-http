# Cancellation

## On the server

A request is cancelled when its client goes away, its deadline passes, or a shutdown runs out of grace. Then the handler's future is dropped and everything spawned on its scope is cancelled. Nothing needs writing for that.

| You want | Use |
| --- | --- |
| Work that ends with the request | `cx.spawn(work)` |
| To tell work outside the scope that the request has ended | give it a clone of `cx` and await `cx.cancelled()`; work on the scope is dropped instead |
| To end a long stream cleanly at shutdown | `cx.shutdown()`, which fires as soon as shutdown begins |
| Work that outlives the request | the runtime's own `spawn`, with a limit and an owner of your choosing |

Cancellation is cooperative. A task is stopped when it next yields to the runtime. An `.await` on a future that is already ready does not yield, so computation that never waits runs to its end however many `.await`s it passes. A computing task cancelled while it waits for a worker is dropped when a worker reaches it. Clean up in `Drop`, as `rpc-tools` and `rpc-stream` do to show a call being dropped.

## A body left unread

While part of a request body has not arrived and the handler leaves it unread, kept or dropped, the server does not see the client leave:

| The handler | The request ends |
| --- | --- |
| has not returned | at `request_timeout`; never by itself if that is `None` |
| returned a stream that writes, as an event stream's keep-alive does | at the next write |
| returned a stream that writes nothing | **not before shutdown**. A known gap |

Read or collect the body before a long wait and before returning a stream. Then none of this applies.

The transport knows nothing of operation identifiers. A cancel *request*, naming an earlier call, is an ordinary request: your application keeps a `CancellationToken` per operation and cancels it.

## On the client

`SendOptions { deadline, cancel }` covers connecting and the response head, and ends with `HttpError::Timeout` or `HttpError::Cancelled`. A deadline for the body belongs to whoever reads it: wrap the read in the runtime's `timeout`. Dropping a response body, or cancelling a send, closes that connection, which is how the server learns of it.

## Shutdown

`server.shutdown(grace)` stops accepting, lets requests in flight finish for up to `grace`, then cancels the rest.

The runtime's side: [cancellation does not stop a computation](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/cancellation.md#cancellation-does-not-stop-a-computation), [cancellation](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/cancellation.md).
