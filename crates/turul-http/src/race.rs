use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

/// `future`'s output, or `None` once `stop` completes first.
pub(crate) async fn unless<F: Future>(stop: impl Future, future: F) -> Option<F::Output> {
    let (mut stop, mut future) = (pin!(stop), pin!(future));
    poll_fn(|cx| {
        if let Poll::Ready(output) = future.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        stop.as_mut().poll(cx).map(|_| None)
    })
    .await
}
