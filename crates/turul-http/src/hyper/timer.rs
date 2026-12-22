//! A connection's timeouts, over one timer of the runtime.
//!
//! hyper asks for a sleep for every request head, and a request may have a deadline besides. A timer of the runtime for
//! each one costs a place in its timer queue, taken and given up per request, and on some backends a wake of its
//! reactor. A connection awaits one head or one response at a time and its deadlines move forward, so one timer of the
//! runtime serves them all: armed for a deadline asked for, left armed for any later one, and armed again when it fires
//! before the one awaited.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use turul_rt_core::RuntimeHandle;

/// The timer of one connection, on the runtime's clock, so a test that moves the clock moves the timeouts too. Its
/// sleeps are awaited by the connection's own task.
#[derive(Clone)]
pub(crate) struct ConnectionTimer(Arc<Shared>);

struct Shared {
    runtime: RuntimeHandle,
    armed: Mutex<Option<Armed>>,
}

struct Armed {
    at: Instant,
    timer: turul_rt_core::Sleep,
}

impl ConnectionTimer {
    pub(crate) fn new(runtime: RuntimeHandle) -> Self {
        Self(Arc::new(Shared {
            runtime,
            armed: Mutex::new(None),
        }))
    }

    /// Completes at `deadline`.
    pub(crate) fn until(&self, deadline: Instant) -> Sleep {
        Sleep {
            deadline,
            connection: self.clone(),
        }
    }

    fn poll_until(&self, deadline: Instant, cx: &mut Context<'_>) -> Poll<()> {
        let mut armed = self.0.armed.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match armed.as_mut() {
                // Armed for no later than this deadline, so it wakes the task in time.
                Some(current) if current.at <= deadline => {
                    if Pin::new(&mut current.timer).poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                    *armed = None;
                }
                _ => {
                    if self.0.runtime.now() >= deadline {
                        return Poll::Ready(());
                    }
                    *armed = Some(Armed {
                        at: deadline,
                        timer: self.0.runtime.sleep_until(deadline),
                    });
                }
            }
        }
    }
}

pub(crate) struct Sleep {
    deadline: Instant,
    connection: ConnectionTimer,
}

impl Future for Sleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.connection.poll_until(self.deadline, cx)
    }
}

impl hyper::rt::Sleep for Sleep {}

impl hyper::rt::Timer for ConnectionTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn hyper::rt::Sleep>> {
        self.sleep_until(self.0.runtime.now() + duration)
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(self.until(deadline))
    }

    fn now(&self) -> Instant {
        self.0.runtime.now()
    }

    fn reset(&self, sleep: &mut Pin<Box<dyn hyper::rt::Sleep>>, deadline: Instant) {
        match sleep.as_mut().downcast_mut_pin::<Sleep>() {
            Some(sleep) => sleep.get_mut().deadline = deadline,
            None => *sleep = self.sleep_until(deadline),
        }
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use crate::hyper::race::{Either, race};
    use turul_rt::Runtime;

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
}
