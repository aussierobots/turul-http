//! `serve WORKERS` serves on a loopback port until its input has a line or ends, and prints `listening ADDR`.
//!
//! `load ADDR WORKLOAD SECONDS ACTIVE [WORKERS]` runs ACTIVE clients against a server in another process, possibly on
//! another backend, and prints one tab-separated line. The first second is not measured. The workloads are `unary`,
//! `concurrent`, `notify`, `batch`, `stream`, `disconnect`, `cancel` and `mixed`.

use std::io::Write;
use std::time::Duration;

use turul_http_rpc::{BACKEND, Runtime, Workload, drive, percentile, start};
use turul_rt::CancellationToken;

type Failed = Box<dyn std::error::Error>;

fn serve(workers: usize) -> Result<(), Failed> {
    let runtime = Runtime::multi_thread(workers)?;
    let handle = runtime.handle();
    runtime.block_on(async {
        let server = start(&handle).await?;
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
        Ok::<_, Failed>(())
    })
}

fn load(args: &[String]) -> Result<(), Failed> {
    let [addr, name, seconds, active, rest @ ..] = args else {
        return Err("usage: load ADDR WORKLOAD SECONDS ACTIVE [WORKERS]".into());
    };
    let workload = Workload::parse(name).ok_or("an unknown workload")?;
    let (seconds, active): (u64, usize) = (seconds.parse()?, active.parse()?);
    let workers = rest.first().map_or(Ok(8), |workers| workers.parse())?;
    let runtime = Runtime::multi_thread(workers)?;
    let handle = runtime.handle();
    let addr = addr.parse()?;
    let report = runtime.block_on(drive(
        handle,
        addr,
        workload,
        active,
        Duration::from_secs(1),
        Duration::from_secs(seconds),
    ));
    println!(
        "client={BACKEND}\tworkload={name}\tactive={}\toperations={}\tper_s={}\tframes_per_s={}\tp50_us={}\tp95_us={}\tp99_us={}\tfailures={}\tlive_after={}",
        workload.clients(active),
        report.operations,
        report.per_second,
        report.frames_per_second,
        percentile(&report.micros, 0.5),
        percentile(&report.micros, 0.95),
        percentile(&report.micros, 0.99),
        report.failures,
        report
            .live_after
            .map_or_else(|| "unknown".to_owned(), |live| live.to_string()),
    );
    if let Some(failure) = report.first_failure {
        eprintln!("first failure: {failure}");
    }
    Ok(())
}

fn main() -> Result<(), Failed> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.split_first() {
        Some((mode, rest)) if mode == "serve" => {
            serve(rest.first().map_or(Ok(4), |workers| workers.parse())?)
        }
        Some((mode, rest)) if mode == "load" => load(rest),
        _ => Err("usage: serve WORKERS | load ADDR WORKLOAD SECONDS ACTIVE [WORKERS]".into()),
    }
}
