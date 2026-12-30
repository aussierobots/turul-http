//! `serve WORKERS [COALESCE]` serves on a loopback port until its input has a line or ends. It prints a `settings` line
//! (the revisions it was built from and how it was set up), then `listening ADDR`; when it stops it prints the requests
//! it served, what it did (`done_*`) and, for a native candidate that counts them, the wake-ups it issued, and with the
//! `counters` feature what its scheduler did. With COALESCE, a stream's frames are
//! joined into writes of about that many bytes.
//!
//! `load ADDR WORKLOAD SECONDS ACTIVE [WORKERS [RATE]]` runs ACTIVE clients against a server in another process,
//! possibly on another backend; with RATE, that many operations a second arrive on a schedule, and latency counts from
//! each arrival. `direct WORKLOAD SECONDS ACTIVE [WORKERS]` runs the same clients against the dispatchers in this
//! process, on as many workers as a server has (4 by default). Each prints one tab-separated line and then fails if the
//! run does not verify. The first second is not measured. The workloads are `unary`, `concurrent`, `notify`, `batch`,
//! `stream`, `disconnect`, `cancel`, `mixed` and `ticks`; `direct` has no `disconnect`, `cancel` or `ticks`.
//!
//! `check ADDR PATH BODY` posts BODY once and fails unless the reply is the one correct answer to it; it prints the
//! reply's bytes and events. `probe ADDR SECONDS PATH BODY ...` asks each in turn, 20 times a second, and prints how many
//! replies of each kind passed and how many failed.
//!
//! `live ADDR SECONDS STREAMS` holds STREAMS live streams open for SECONDS and prints how long their events took to
//! arrive, after the first two seconds; it fails if a stream did not stay open and in order.
//!
//! A line's `cpu_us_per_op` is the CPU time of the serving process over the measured window divided by the operations it
//! finished in that window; dispatched directly, that process is also the load's. Times in microseconds that a workload
//! does not have are `-`.

use std::io::Write;
use std::time::Duration;

use turul_http_rpc::meter::Usage;
use turul_http_rpc::{
    Clients, Probed, Target, Workload, check, drive, follow, percentile, probe, served_by_thread,
    start, strict,
};
use turul_rt::{CancellationToken, Runtime};

type Failed = Box<dyn std::error::Error>;

const USAGE: &str = "usage: serve WORKERS|auto [COALESCE] | load ADDR WORKLOAD SECONDS ACTIVE [WORKERS [RATE]] | live ADDR SECONDS STREAMS WARM | check ADDR PATH BODY | probe ADDR SECONDS PATH BODY [PATH BODY ...] | strict ADDR COUNT CLIENTS PATH BODY [PATH BODY ...] | direct WORKLOAD SECONDS ACTIVE [WORKERS]";

/// Turns on the application-optimised Tokio arm, and refuses a server it would not apply to: one built without it,
/// one on another backend, or one whose computation goes to workers of its own.
fn block_in_place(backend: &str) -> Result<(), Failed> {
    let elsewhere = ["TURUL_RPC_COMPUTE_WORKERS", "TURUL_RPC_TASK_CLASSES"];
    if backend != "tokio"
        || elsewhere
            .iter()
            .any(|name| std::env::var_os(name).is_some())
    {
        return Err(
            "TURUL_RPC_BLOCK_IN_PLACE is for the Tokio backend with no workers for computation"
                .into(),
        );
    }
    #[cfg(feature = "tokio-block-in-place")]
    {
        turul_http_rpc::use_block_in_place();
        Ok(())
    }
    #[cfg(not(feature = "tokio-block-in-place"))]
    {
        Err("this build has no block_in_place: build with --features tokio-block-in-place".into())
    }
}

/// `workers` unset leaves their number to the runtime.
fn serve(workers: Option<usize>, coalesce: Option<usize>) -> Result<(), Failed> {
    let mut builder = Runtime::builder();
    if let Some(workers) = workers {
        builder = builder.worker_threads(workers);
    }
    // Workers for the computing class, beside the ones that serve.
    if let Ok(count) = std::env::var("TURUL_RPC_CPU_WORKERS") {
        builder = builder.compute_workers(count.parse()?);
    }
    let runtime = builder.build()?;
    let net = runtime.net();
    let in_place = std::env::var_os("TURUL_RPC_BLOCK_IN_PLACE").is_some();
    if in_place {
        block_in_place(runtime.backend())?;
    }
    // A second runtime like the first, for computation, when its number of workers is given.
    let compute = match std::env::var("TURUL_RPC_COMPUTE_WORKERS") {
        Ok(count) => Some(Runtime::builder().worker_threads(count.parse()?).build()?),
        Err(_) => None,
    };
    runtime.block_on(async {
        let (server, meter) = start(
            &net,
            coalesce,
            std::env::var_os("TURUL_RPC_METER_SOCKETS").is_some(),
            std::env::var_os("TURUL_RPC_NO_TIMEOUTS").is_none(),
            compute.as_ref().map(Runtime::handle),
        )
        .await?;
        // What this program made of its settings, on a line of its own ahead of the address.
        let given = |name| std::env::var(name).unwrap_or_else(|_| "0".to_owned());
        // What the runtime says it runs with, after precedence: one field, since a line's fields end at a space.
        let used: Vec<String> = runtime
            .settings()
            .into_iter()
            .map(|(name, value)| format!("{name}={}", value.replace(char::is_whitespace, "_")))
            .collect();
        // How many it runs with, asked for or not.
        let workers = runtime
            .settings()
            .into_iter()
            .find_map(|(name, value)| (name == "workers").then(|| value.to_string()))
            .ok_or("the runtime reports no worker count")?;
        println!(
            "settings http_rev={} rt_rev={} backend={} workers={workers} cpu_workers={} compute_runtime={} task_classes={} control_class={} block_in_place={in_place} rt_settings={}",
            option_env!("TURUL_HTTP_REV").unwrap_or("unknown"),
            option_env!("TURUL_RT_REV").unwrap_or("unknown"),
            runtime.backend(),
            given("TURUL_RPC_CPU_WORKERS"),
            given("TURUL_RPC_COMPUTE_WORKERS"),
            std::env::var_os("TURUL_RPC_TASK_CLASSES").is_some(),
            std::env::var_os("TURUL_RPC_CONTROL_CLASS").is_some(),
            used.join(";"),
        );
        println!("listening {}", server.local_addr());
        std::io::stdout().flush()?;
        let stop = CancellationToken::new();
        let input = stop.clone();
        // A blocking read of standard input, which no runtime task can do.
        #[allow(clippy::disallowed_methods)]
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            input.cancel();
        });
        drop(reader);
        stop.cancelled().await;
        server.shutdown(Duration::from_secs(5)).await;
        let wake_ups = runtime.wake_ups();
        for (name, count) in runtime
            .counts()
            .into_iter()
            .filter(|(name, _)| *name != "wake_ups")
        {
            print!("{name}={count}\t");
        }
        let by_thread: Vec<String> = served_by_thread().iter().map(u64::to_string).collect();
        print!("per_worker={}\t", by_thread.join(","));
        // What the handlers did over the server's whole life, which the clients' counts must agree with.
        let done = meter.sample();
        for (name, count) in [
            ("results", done.results),
            ("refused", done.refused),
            ("notified", done.notified),
            ("streams", done.streams),
            ("frames", done.frames),
            ("finals", done.finals),
            ("live_events", done.live_events),
            ("in_place", done.in_place),
        ] {
            print!("done_{name}={count}\t");
        }
        println!(
            "served={}\twake_ups={}",
            done.served,
            wake_ups.map_or_else(|| "-".to_owned(), |wakes| wakes.to_string())
        );
        Ok::<_, Failed>(())
    })
}

/// The latency at `fraction` of `sorted`, or `-` if the workload has none.
fn at(sorted: &[u64], fraction: f64) -> String {
    if sorted.is_empty() {
        "-".to_owned()
    } else {
        percentile(sorted, fraction).to_string()
    }
}

/// Runs `WORKLOAD SECONDS ACTIVE [WORKERS [RATE]]` against `target`, prints the line and verifies it.
fn load(target: Target, args: &[String], default_workers: usize) -> Result<(), Failed> {
    let [name, seconds, active, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    let workload = Workload::parse(name).ok_or("an unknown workload")?;
    let transport = match target {
        Target::Http(_) => "http",
        Target::Direct if workload.paced() => {
            return Err("there is no client to leave without a transport".into());
        }
        Target::Direct => "direct",
    };
    let (seconds, active): (u64, usize) = (seconds.parse()?, active.parse()?);
    let workers = rest
        .first()
        .map_or(Ok(default_workers), |workers| workers.parse())?;
    let offered: Option<u64> = rest.get(1).map(|rate| rate.parse()).transpose()?;
    if offered.is_some_and(|rate| rate == 0 || workload.closes()) {
        return Err(
            "a rate is offered above zero, to a workload whose clients do not leave".into(),
        );
    }
    let connect_ms: u64 = std::env::var("TURUL_RPC_CONNECT_MS")
        .ok()
        .map_or(Ok(0), |ms| ms.parse())?;
    let runtime = Runtime::builder().worker_threads(workers).build()?;
    let report = runtime.block_on(drive(
        runtime.net(),
        target,
        workload,
        Clients {
            count: active,
            connect_over: Duration::from_millis(connect_ms),
        },
        offered,
        Duration::from_secs(1),
        Duration::from_secs(seconds),
    ));
    if let Ok(path) = std::env::var("TURUL_RPC_SAMPLES") {
        let lines: String = report
            .samples
            .iter()
            .map(|sample| format!("{} {} {}\n", sample.kind, sample.at_ns, sample.micros))
            .collect();
        std::fs::write(path, lines)?;
    }
    let server = |count: fn(turul_http_rpc::Stats) -> u64| {
        report
            .server
            .map_or_else(|| "unknown".to_owned(), |stats| count(stats).to_string())
    };
    let usage = report.usage.unwrap_or(Usage::default());
    let seconds = |micros: u64| micros as f64 / 1e6;
    let per_op = if usage.served == 0 {
        "-".to_owned()
    } else {
        format!("{:.2}", usage.cpu_us as f64 / usage.served as f64)
    };
    print!(
        "client={}\ttransport={transport}\tworkload={name}\tload={}\toffered_per_s={}\tactive={}\toperations={}\tper_s={}\tframes_per_s={}\tp50_us={}\tp95_us={}\tp99_us={}\tp999_us={}\tfailures={}\tlive_after={}\tentered={}\treleased={}\tnotified={}",
        runtime.backend(),
        match offered {
            Some(_) => "offered",
            None if workload.paced() => "paced",
            None => "closed",
        },
        offered.unwrap_or(0),
        workload.clients(active),
        report.operations,
        report.per_second,
        report.frames_per_second,
        percentile(&report.micros, 0.5),
        percentile(&report.micros, 0.95),
        percentile(&report.micros, 0.99),
        percentile(&report.micros, 0.999),
        report.failures,
        server(|stats| stats.live),
        server(|stats| stats.entered),
        server(|stats| stats.released),
        server(|stats| stats.notified),
    );
    print!(
        "\twindow_s={:.3}\twindow_ops={}\twindow_cpu_s={:.3}\tcpu_us_per_op={per_op}\twrites={}\twritten={}\treads={}\tpending={}\tconnection_moves={}\tproducer_moves={}",
        seconds(usage.at_us),
        usage.served,
        seconds(usage.cpu_us),
        usage.writes,
        usage.written,
        usage.reads,
        usage.pending,
        usage.connection_moves,
        usage.producer_moves,
    );
    let classes: Vec<String> = report
        .classes
        .iter()
        .map(|(class, count)| format!("{class}:{count}"))
        .collect();
    print!(
        "\tservice_p50_us={}\tservice_p99_us={}\tconnect_ms={connect_ms}\tunstarted={}\tfailure_classes={}",
        at(&report.service_micros, 0.5),
        at(&report.service_micros, 0.99),
        report.unstarted,
        if classes.is_empty() {
            "-".to_owned()
        } else {
            classes.join(",")
        }
    );
    println!(
        "\tfirst_p50_us={}\tfirst_p99_us={}\tgap_p50_us={}\tgap_p99_us={}\tdelivery_p50_us={}\tdelivery_p99_us={}\trelease_p50_us={}\trelease_p99_us={}",
        at(&report.first_micros, 0.5),
        at(&report.first_micros, 0.99),
        at(&report.gap_micros, 0.5),
        at(&report.gap_micros, 0.99),
        at(&report.delivery_micros, 0.5),
        at(&report.delivery_micros, 0.99),
        at(&report.release_micros, 0.5),
        at(&report.release_micros, 0.99),
    );
    std::io::stdout().flush()?;
    Ok(report.verify(workload)?)
}

/// Runs `ADDR SECONDS STREAMS WARM`, counting the events due after `WARM` seconds and before `SECONDS`, prints the line and fails if a stream did.
fn live(args: &[String]) -> Result<(), Failed> {
    let [addr, seconds, streams, warm] = args else {
        return Err(USAGE.into());
    };
    let (addr, streams) = (addr.parse()?, streams.parse()?);
    let run_for = Duration::try_from_secs_f64(seconds.parse()?)?;
    let warm_up = Duration::try_from_secs_f64(warm.parse()?)?;
    if run_for <= warm_up {
        return Err("SECONDS must be longer than WARM".into());
    }
    let runtime = Runtime::builder().worker_threads(4).build()?;
    let followed = runtime.block_on(follow(
        runtime.net(),
        addr,
        streams,
        Duration::from_secs(1),
        warm_up,
        run_for,
    ));
    println!(
        "events={}\tper_s={}\tdelivery_p50_us={}\tdelivery_p99_us={}\tlate_p50_us={}\tlate_p99_us={}\tdue_p50_us={}\tdue_p99_us={}\toutstanding={}\tunfinished={}\tfailures={}",
        followed.events,
        (followed.events as f64 / (run_for - warm_up).as_secs_f64()).round(),
        at(&followed.delivery_micros, 0.5),
        at(&followed.delivery_micros, 0.99),
        at(&followed.late_micros, 0.5),
        at(&followed.late_micros, 0.99),
        at(&followed.due_micros, 0.5),
        at(&followed.due_micros, 0.99),
        followed.outstanding,
        followed.unfinished,
        followed.failures,
    );
    std::io::stdout().flush()?;
    match followed.first_failure {
        Some(failure) => Err(failure.into()),
        None if followed.unfinished > 0 => Err("events due in the window never arrived".into()),
        None => Ok(()),
    }
}

fn check_reply(addr: &str, path: &str, body: &str) -> Result<(), Failed> {
    let addr = addr.parse()?;
    let runtime = Runtime::builder().worker_threads(1).build()?;
    let checked = runtime.block_on(check(&runtime.net(), addr, path, body))?;
    println!("bytes={}\tevents={}", checked.bytes, checked.events);
    Ok(())
}

/// The loads named by pairs of a path and a body.
fn pairs(named: &[String]) -> Result<Vec<(String, String)>, &'static str> {
    named
        .chunks(2)
        .map(|pair| match pair {
            [path, body] => Ok((path.clone(), body.clone())),
            _ => Err("a path without its body"),
        })
        .collect()
}

fn strict_replies(args: &[String]) -> Result<(), Failed> {
    let [addr, count, clients, loads @ ..] = args else {
        return Err(USAGE.into());
    };
    let (addr, count, clients) = (addr.parse()?, count.parse()?, clients.parse()?);
    let loads = pairs(loads)?;
    let runtime = Runtime::builder().worker_threads(2).build()?;
    let seen = runtime.block_on(strict(&runtime.net(), addr, &loads, count, clients))?;
    report(&seen)?;
    match seen.first_failure {
        Some(failure) => Err(failure.into()),
        None => Ok(()),
    }
}

/// What the replies of a probe or a strict check came to, on one line.
fn report(seen: &Probed) -> std::io::Result<()> {
    println!(
        "unary={}\tnotifications={}\tstreams={}\tfailures={}",
        seen.unary, seen.notifications, seen.streams, seen.failures
    );
    std::io::stdout().flush()
}

fn probe_replies(args: &[String]) -> Result<(), Failed> {
    let [addr, seconds, loads @ ..] = args else {
        return Err(USAGE.into());
    };
    let loads = pairs(loads)?;
    let (addr, run_for) = (addr.parse()?, Duration::from_secs(seconds.parse()?));
    let runtime = Runtime::builder().worker_threads(1).build()?;
    let seen = runtime.block_on(probe(&runtime.net(), addr, &loads, run_for))?;
    if let Some(failure) = &seen.first_failure {
        eprintln!("first failure: {failure}");
    }
    report(&seen)?;
    Ok(())
}

fn main() -> Result<(), Failed> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((mode, rest)) if mode == "serve" => serve(
            match rest.first().map(String::as_str) {
                None => Some(4),
                Some("auto") => None,
                Some(workers) => Some(workers.parse()?),
            },
            rest.get(1).map(|bytes| bytes.parse()).transpose()?,
        ),
        Some((mode, rest)) if mode == "load" => {
            let (addr, rest) = rest.split_first().ok_or(USAGE)?;
            load(Target::Http(addr.parse()?), rest, 8)
        }
        Some((mode, rest)) if mode == "live" => live(rest),
        Some((mode, [addr, path, body])) if mode == "check" => check_reply(addr, path, body),
        Some((mode, rest)) if mode == "probe" => probe_replies(rest),
        Some((mode, rest)) if mode == "strict" => strict_replies(rest),
        Some((mode, rest)) if mode == "direct" => load(Target::Direct, rest, 4),
        _ => Err(USAGE.into()),
    }
}
