//! A request body nobody is taking, under a response that is streaming: the clock that bounds it, and the body a
//! handler dropped, which the connection's task reads away.
//!
//! What the two sides share is under one lock: the reader of the body, on whatever task the handler gives it, and the
//! connection's task.

use std::pin::Pin;
use std::sync::{Arc, PoisonError};
use std::task::{Context, Poll, Wake, Waker};

use crate::sync::{Mutex, MutexGuard};

/// The state of one request's body, of type `B` once dropped.
pub(crate) struct Unread<B> {
    state: Mutex<State<B>>,
}

struct State<B> {
    /// The body has been read to its end, or nothing more is to be done about it.
    done: bool,
    /// The response head is ready.
    answered: bool,
    /// The response is streaming.
    streaming: bool,
    /// The client waits to be asked for its body, which polling it does.
    expects_continue: bool,
    /// A dropped body has been handed to the connection's task.
    draining: bool,
    /// Changes whenever the reader takes a frame or is woken, which starts the clock again.
    stirred: usize,
    /// A reader waits for more of the body, so the socket is being read and a client that leaves is seen.
    waiting: bool,
    reader: Option<Waker>,
    /// A body its reader dropped before its end.
    dropped: Option<B>,
    /// The connection's task, woken when a body is dropped.
    connection: Option<Waker>,
}

/// What the connection's task is to do about the body.
pub(crate) enum Duty<B> {
    /// Nothing until it is woken.
    Rest,
    /// Nothing ever again for this body.
    Over,
    /// Read the dropped body on.
    Drain(B),
    /// Nobody is taking the body: run the clock, from the start if the count has changed.
    Time(usize),
}

impl<B> Unread<B> {
    pub(crate) fn new(expects_continue: bool) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                done: false,
                answered: false,
                streaming: false,
                expects_continue,
                draining: false,
                stirred: 0,
                waiting: false,
                reader: None,
                dropped: None,
                connection: None,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State<B>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The reader is about to ask for a frame. It counts as waiting until it is answered or woken.
    pub(crate) fn asking(&self, waker: &Waker) {
        let mut state = self.lock();
        state.waiting = true;
        match &mut state.reader {
            Some(reader) => reader.clone_from(waker),
            reader => *reader = Some(waker.clone()),
        }
    }

    /// The reader got what it asked for; `ended` says the body is over.
    pub(crate) fn took(&self, ended: bool) {
        let mut state = self.lock();
        state.waiting = false;
        state.stirred = state.stirred.wrapping_add(1);
        state.done |= ended;
    }

    /// The reader is gone and left `body` unfinished.
    pub(crate) fn dropped(&self, body: B) {
        let connection = {
            let mut state = self.lock();
            state.waiting = false;
            if state.done {
                return;
            }
            state.dropped = Some(body);
            state.connection.take()
        };
        if let Some(connection) = connection {
            connection.wake();
        }
    }

    /// The response head is ready. Nothing is watched under a response whose size is known: a client that stops
    /// reading it is the write timeout's, and what is left of a dropped body is hyper's. True when hyper, which has
    /// not been told of the drop, has to be told that the connection will not be used again.
    pub(crate) fn answered(&self, streaming: bool) -> bool {
        let (close, dropped) = {
            let mut state = self.lock();
            state.answered = true;
            state.streaming = streaming;
            if streaming {
                (false, None)
            } else {
                let unfinished =
                    state.draining || (state.dropped.is_some() && state.expects_continue);
                let close = !state.done && unfinished;
                state.done = true;
                (close, state.dropped.take())
            }
        };
        drop(dropped);
        close
    }

    /// The response body has ended or been dropped.
    pub(crate) fn over(&self) {
        let dropped = {
            let mut state = self.lock();
            state.done = true;
            state.dropped.take()
        };
        drop(dropped);
    }

    /// Asked by the connection's task after each poll of the connection. It registers that task for a later drop.
    pub(crate) fn duty(&self, connection: &Waker) -> Duty<B> {
        let mut state = self.lock();
        match &mut state.connection {
            Some(waker) => waker.clone_from(connection),
            waker => *waker = Some(connection.clone()),
        }
        if state.done {
            return Duty::Over;
        }
        // Before the head a dropped body is read too, so that a client that leaves part way through it is seen,
        // unless asking for it would call for a body the client is still holding back.
        if (state.streaming || (!state.answered && !state.expects_continue))
            && let Some(body) = state.dropped.take()
        {
            state.draining = true;
            return Duty::Drain(body);
        }
        if !state.streaming || state.waiting {
            return Duty::Rest;
        }
        Duty::Time(state.stirred)
    }
}

/// hyper's wake of a waiting reader, passed on and noted: what it asked for has come.
impl<B: Send + 'static> Wake for Unread<B> {
    fn wake(self: std::sync::Arc<Self>) {
        let reader = {
            let mut state = self.lock();
            state.waiting = false;
            state.stirred = state.stirred.wrapping_add(1);
            state.reader.clone()
        };
        if let Some(reader) = reader {
            reader.wake();
        }
    }
}

/// What polling a body gives.
type Polled<B> = Poll<
    Option<Result<http_body::Frame<<B as http_body::Body>::Data>, <B as http_body::Body>::Error>>,
>;

/// Polls `body` for its reader, keeping `unread` told.
pub(crate) fn poll_read<B>(body: &mut B, unread: &Arc<Unread<B>>, cx: &mut Context<'_>) -> Polled<B>
where
    B: http_body::Body + Unpin + Send + 'static,
{
    unread.asking(cx.waker());
    let waker = Waker::from(Arc::clone(unread));
    let polled = Pin::new(&mut *body).poll_frame(&mut Context::from_waker(&waker));
    if let Poll::Ready(frame) = &polled {
        unread.took(!matches!(frame, Some(Ok(_))) || body.is_end_stream());
    }
    polled
}

#[cfg(all(loom, test))]
mod model {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Wake, Waker};

    use loom::thread;

    use super::{Duty, Unread};

    #[derive(Default)]
    struct Woken(AtomicBool);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_body_dropped_while_the_connection_looks_is_seen_or_wakes_it() {
        loom::model(|| {
            let unread = Unread::<()>::new(false);
            unread.answered(true);
            let reader = Arc::clone(&unread);
            let dropping = thread::spawn(move || reader.dropped(()));
            let woken = Arc::new(Woken::default());
            let duty = unread.duty(&Waker::from(Arc::clone(&woken)));
            dropping.join().unwrap();
            assert!(matches!(duty, Duty::Drain(())) || woken.0.load(Ordering::SeqCst));
        });
    }
}
