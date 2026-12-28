# Cancellation

## On the server

A request is cancelled when its client goes away, its deadline passes, or a shutdown runs out of grace. Then the handler's future is dropped and everything spawned on its scope is cancelled. Nothing needs writing for that.

| You want | Use |
| --- | --- |
| Work that ends with the request | `cx.spawn(work)` |
| Work that blocks its thread | `cx.spawn_blocking(job)` |
| To tell work outside the scope that the request has ended | give it a clone of `cx` and await `cx.cancelled()`; work on the scope is dropped instead |
| To end a long stream cleanly at shutdown | `cx.shutdown()`, which fires as soon as shutdown begins |
| Work that outlives the request | the runtime's own `spawn`, with a limit and an owner of your choosing |

Cancellation is cooperative. A task is stopped when it next yields to the runtime. An `.await` on a future that is already ready does not yield, so computation that never waits runs to its end however many `.await`s it passes. A computing task cancelled while it waits for a worker is dropped when a worker reaches it. Clean up in `Drop`, as the tests of `rpc-tools` and `rpc-stream` do to see a call being dropped.

A blocking job is the runtime's to run, on threads apart from its workers and within its limits, and `spawn_blocking` returns its refusal. One still waiting for a thread is dropped when its request ends. **One that has started runs to its end**, whoever has left: a long one has to look at a `CancellationToken` and stop itself.

## A body left unread

The server sees a client leave while it reads or writes the connection. A request body that the handler holds and does not read, unless it is very small, stops it reading:

| The handler | The request ends |
| --- | --- |
| has not returned | at `request_timeout`; never by itself if that is `None` |
| returned a stream and still holds the body | at `unread_body_timeout`, 30 s by default, or sooner when a write fails |
| returned a stream and dropped the body | when the client leaves, as usual: the server reads the body away |

`unread_body_timeout` runs only while nobody is taking the body and the socket is taking the response: a handler held back by a slow client is `write_timeout`'s. A stream whose request body has been read, or is being waited for, may be silent for as long as it likes. It does not know whether the client is still there, so **a handler that keeps a body to read later, under a response it has already returned, must take from it within that time**, or raise the limit. `None` turns it off, and a silent stream is then held until shutdown after its client has gone.

The transport knows nothing of operation identifiers. A cancel *request*, naming an earlier call, is an ordinary request: your application keeps a `CancellationToken` per operation and cancels it.

## On the client

`SendOptions { deadline, cancel }` covers connecting and the response head, and ends with `HttpError::Timeout` or `HttpError::Cancelled`. A deadline for the body belongs to whoever reads it: wrap the read in the runtime's `timeout`. Dropping a response body, or cancelling a send, closes that connection, which is how the server learns of it.

## Shutdown

`server.shutdown(grace)` stops accepting, lets requests in flight finish for up to `grace`, then cancels the rest.

The runtime's side: [cancellation does not stop a computation](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/cancellation.md#cancellation-does-not-stop-a-computation), [cancellation](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/cancellation.md).
