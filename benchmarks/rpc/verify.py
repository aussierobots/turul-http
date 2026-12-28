"""What a measured row must agree on before it is evidence: the replies a load generator read, and the server's count of
what it did against the clients' count of what they saw."""


# The events of one stream.
FRAMES = 16


def replies(statuses, total_bytes, ok, length):
    """Why the replies a load generator read are not the checked one repeated, or None. `statuses` is its count of them
    by status and `total_bytes` the bytes of their bodies; `ok` and `length` are the checked reply's."""
    wrong = {status: count for status, count in statuses.items() if status != ok}
    if wrong:
        return f"statuses {wrong}"
    answered = statuses.get(ok, 0)
    if total_bytes != answered * length:
        return f"{total_bytes} bytes for {answered} replies of {length}"
    return None


def unplanned(aborted, allowed):
    """Why the requests a load generator gave up are not the planned cut at its deadline, or None. `allowed` is the
    connections of a load cut off there, and nothing for one that waits for its replies."""
    return f"{aborted} given up where {allowed} may be" if aborted > allowed else None


def within(samples, start, end):
    """The values, smallest first, of the samples, each the time it began and its value, that began in [start, end)."""
    return sorted(value for began, value in samples if start <= began < end)


def unnamed(settings, binary):
    """The settings of this project that `binary` never names, which a server would ignore."""
    return [key for key in settings if key.startswith("TURUL_") and key.encode() not in binary]


# What the runtime reports for each Tokio setting, given its value.
TOKIO = {"EVENT_INTERVAL": "event_interval={}", "GLOBAL_QUEUE_INTERVAL": "global_queue_interval={}",
         "BUSY_EVENTS": "busy_events={}", "EAGER_DRIVER_HANDOFF": "eager_driver_handoff=yes",
         "DISABLE_LIFO_SLOT": "lifo_slot=no"}


def ignored(settings, reported):
    """The Tokio settings given that `reported`, what the runtime says it runs with, does not show. A binary built
    without tuning names them and ignores them."""
    used = reported.split(";")
    prefix = "TURUL_RT_TOKIO_"
    return [key for key, value in settings.items() if key.startswith(prefix)
            and TOKIO.get(key.removeprefix(prefix), "unknown").format(value) not in used]


def agreed(done, seen):
    """Reasons the server's counts (`done`) and the clients' (`seen`) do not agree. `seen` counts the replies that passed
    (`unary`, `notifications`, `streams`), the `events` read from held streams, and the requests a load generator gave up
    on (`aborted`), which the server may or may not have finished."""
    reasons = [f"refused {done['refused']}"] if done["refused"] else []
    for name, kind in (("results", "unary"), ("notified", "notifications"), ("finals", "streams"), ("streams", "streams")):
        if not seen[kind] <= done[name] <= seen[kind] + seen["aborted"]:
            reasons.append(f"{name} {done[name]} for {seen[kind]} replies with {seen['aborted']} given up")
    if not FRAMES * done["finals"] <= done["frames"] <= FRAMES * done["streams"]:
        reasons.append(f"frames {done['frames']} for {done['finals']} results of {done['streams']} streams")
    if done["live_events"] < seen["events"]:
        reasons.append(f"live_events {done['live_events']} sent and {seen['events']} read")
    return reasons
