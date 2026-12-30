# Balanced

Requests and responses with no particular shape. This is what you get by writing nothing.

```bash
cargo run -p example-http-hello-server
```

A handler is an async function. It needs no runtime setting, no task class and no limit. The server is bounded anyway: 1,024 connections, 8 MiB request bodies and 30-second timeouts ([all of them](../configuration.md#limits-and-timeouts)).

Change something when you can name what is going wrong:

| What you see | Page |
| --- | --- |
| Short calls wait while others compute | [mixed-compute](mixed-compute.md) |
| Connections are closed on arrival, or streams are slow to deliver | [io-responsive](io-responsive.md) |
| Load is over what the server can do | [overload](overload.md) |

The runtime's side: [balanced](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/balanced.md).
