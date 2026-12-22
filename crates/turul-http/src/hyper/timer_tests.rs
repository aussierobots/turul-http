//! The connection timer's deadlines, on both backends. Apart from the timer, whose source the benchmarks compile alone.

use std::future::Future;
use std::time::{Duration, Instant};

use turul_rt::Runtime;
use turul_rt_core::RuntimeHandle;

use super::race::{Either, race};
use super::timer::ConnectionTimer;

fn run<F: Future>(check: impl Fn(RuntimeHandle) -> F) {
    for backend in ["native", "tokio"] {
        let runtime = Runtime::builder()
            .backend(backend)
            .worker_threads(1)
            .build()
            .expect("runtime builds");
        let handle = runtime.handle();
        runtime.block_on(check(handle));
    }
}

const SHORT: Duration = Duration::from_millis(100);
const LONG: Duration = Duration::from_secs(20);

/// Polled once, so that the timer is armed for its deadline, then given up.
async fn arm(timer: &ConnectionTimer, deadline: Instant) {
    let now = std::future::ready(());
    assert!(matches!(
        race(timer.until(deadline), now).await,
        Either::Second(())
    ));
}

#[test]
fn a_later_deadline_than_the_one_armed_is_not_brought_forward() {
    run(|runtime| async move {
        let timer = ConnectionTimer::new(runtime.clone());
        let began = runtime.now();
        arm(&timer, began + SHORT).await;
        timer.until(began + 3 * SHORT).await;
        assert!(runtime.now() >= began + 3 * SHORT);
    });
}

#[test]
fn an_earlier_deadline_than_the_one_armed_is_kept() {
    run(|runtime| async move {
        let timer = ConnectionTimer::new(runtime.clone());
        let began = runtime.now();
        arm(&timer, began + LONG).await;
        timer.until(began + SHORT).await;
        assert!(runtime.now() >= began + SHORT && runtime.now() < began + LONG / 2);
    });
}
