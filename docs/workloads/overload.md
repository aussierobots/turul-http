# Overload

What is refused when there is more load than room, and what a client sees.

| Full | The client sees | Set by |
| --- | --- | --- |
| Server connections | the connection closed, no status | `Config::max_connections` (1,024) |
| Running handlers | `503`, handler not called | `Config::max_handlers` (none) |
| Streaming responses | `503`; before anything ran, if the handler asked with `reserve_stream` | `Config::max_streams` (none) |
| Client connections to one authority | `HttpError::Saturated` at once | `ClientConfig::max_connections_per_authority` (none) |
| Client connections in all | the one idle longest is closed to make room; `HttpError::Saturated` with none idle | `ClientConfig::max_connections` (none) |
| A stream's buffer | the producer waits, then the client is cut off | `StreamConfig::capacity`, `send_grace` |
| Runtime reservations | what your handler answers when `try_reserve` fails | the runtime's `max_reserved_tasks` (none) |

Nothing queues requests for later: a limit refuses at once, so a client should back off and retry. `spawn` is never refused, so an accepted request can always be cleaned up.

**Control requests are not exempt.** `max_handlers` refuses by arrival, before the body is read, so HTTP cannot know that a call is a cancel. A quota in your application cannot undo that refusal. The limit is off by default: leave it off, and reserve capacity for control operations where the method is known, or serve them on a second listener.

**Past capacity, latency rises before anything is refused**, unless you have set a limit. A connection used again within a few milliseconds can wait behind the whole run queue. That was traced on one native setting; Tokio shows the wait too, at a lower cost, and its cause there was not traced ([performance](../plans/performance.md)). Limiting the work admitted keeps the queue short.

The runtime's side: [refuse before accepting](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/overload.md#refuse-before-accepting), [overload](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/overload.md). The design: [ADR-005](../adr/ADR-005-admission-limits.md) (Proposed).
