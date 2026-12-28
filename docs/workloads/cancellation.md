# Cancellation

## On the server

A request is cancelled when its client goes away, its deadline passes, or a shutdown runs out of grace. Then the handler's future is dropped and everything spawned on its scope is cancelled. Nothing needs writing for that.

One case is slower. While a handler runs with part of the request body still unread, the server is not watching the socket, so a client that leaves is noticed only at the deadline or a failed write. Read the body before a long wait.

| You want | Use |
| --- | --- |
| Work that ends with the request | `cx.spawn(work)` |
| To tell work outside the scope that the request has ended | give it a clone of `cx` and await `cx.cancelled()`; work on the scope is dropped instead |
| To end a long stream cleanly at shutdown | `cx.shutdown()`, which fires as soon as shutdown begins |
| Work that outlives the request | the runtime's own `spawn`, with a limit and an owner of your choosing |

Cancellation is cooperative. A task stops at its next `.await`, so computation that never yields runs to its end, and a computing task cancelled while it waits for a worker is dropped when a worker reaches it. Clean up in `Drop`, as `rpc-tools` and `rpc-stream` do to show a call being dropped.

The transport knows nothing of operation identifiers. A cancel *request*, naming an earlier call, is an ordinary request: your application keeps a `CancellationToken` per operation and cancels it.

## On the client

`SendOptions { deadline, cancel }` covers connecting and the response head, and ends with `HttpError::Timeout` or `HttpError::Cancelled`. A deadline for the body belongs to whoever reads it: wrap the read in the runtime's `timeout`. Dropping a response body, or cancelling a send, closes that connection, which is how the server learns of it.

## Shutdown

`server.shutdown(grace)` stops accepting, lets requests in flight finish for up to `grace`, then cancels the rest.

The runtime's side: [cancellation does not stop a computation](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/cancellation.md#cancellation-does-not-stop-a-computation), [cancellation](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/cancellation.md).
