# Many connections, little computing

Agents that hold streams open, poll for status and cancel: the cost is in connections and wake-ups. [`rpc-stream`](../../examples/rpc-stream) streams JSON-RPC results with `turul-rpc`.

```bash
TURUL_RT_NATIVE_PROFILE=io-responsive cargo run -p example-rpc-stream
```

## Connections

HTTP/1.1 carries one request at a time, so **an open stream occupies a connection**. A client that holds a stream and also polls uses two.

| Setting | Default | What to think about |
| --- | --- | --- |
| `Config::max_connections` | 1,024 | open streams count; raise it with the process's descriptor limit |
| `Config::max_streams` | none | keeps connections free for calls that are not streams |
| `ClientConfig::max_idle_per_authority` | 8 | a client with more callers than this makes and closes connections |
| `Config::header_read_timeout` | 30 s | also how long an idle connection is kept waiting for its next request |

Each connection holds up to 64 KiB of scratch buffer besides hyper's buffers. A stream's own buffering is on the [streaming](streaming.md) page.

The profile **did not qualify** on the load it was chosen for, and costs more CPU than the default on very small requests. Measure the default on your load first.

The runtime's side: [io-responsive](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/io-responsive.md). Measurements: [performance](../plans/performance.md). Many connections arriving at once: [connection bursts](../plans/connection-burst-investigation.md).
