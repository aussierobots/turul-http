use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
#[cfg(feature = "hyper")]
use std::sync::{Arc, OnceLock};

#[cfg(feature = "hyper")]
use turul_rt_core::TaskScope;

use crate::error::StreamsFull;
#[cfg(feature = "hyper")]
use crate::places::{Held, Places};
use turul_rt_core::{
    CancellationToken, CancelledFuture, Instant, JoinHandle, MaybeSend, ScopeHandle,
    SpawnBlockingError, TaskBuilder,
};

use bytes::Bytes;

use crate::ConnectionInfo;
#[cfg(feature = "hyper")]
use crate::lazy::Lazy;

/// Identifies a request within a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(pub u64);

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What a host tells a handler about one request.
///
/// The host owns the request's task scope and lends it: tasks spawned through [`RequestContext::spawn`] are
/// cancelled when the request ends or the client goes away, and a handler that returns while such tasks feed a
/// streaming body does not cancel them.
#[derive(Clone)]
#[non_exhaustive]
pub struct RequestContext {
    pub request_id: RequestId,
    /// Bounds the time until the response head is produced; a streaming body is not subject to it.
    pub deadline: Option<Instant>,
    pub remote_addr: Option<SocketAddr>,
    connection: ConnectionInfo,
    owner: Owner,
}

/// Where the request's scope and shutdown token come from.
#[derive(Clone)]
enum Owner {
    /// The host made them and lends them.
    Lent {
        scope: ScopeHandle,
        shutdown: CancellationToken,
    },
    /// The hyper server's: made when a handler first asks for them, since most never do, and making each takes a
    /// lock that every request of the server would share.
    #[cfg(feature = "hyper")]
    Served(Arc<Served>),
}

/// The server's own scope and shutdown token, of which each request's are children.
#[cfg(feature = "hyper")]
pub(crate) struct ServerScopes {
    pub(crate) scope: ScopeHandle,
    pub(crate) shutdown: CancellationToken,
    /// The places for streaming responses, when they are limited.
    pub(crate) streams: Option<Arc<Places>>,
}

#[cfg(feature = "hyper")]
struct Served {
    stream: Held,
    server: Arc<ServerScopes>,
    scope: Lazy<TaskScope>,
    held: OnceLock<Arc<TaskScope>>,
    shutdown: OnceLock<CancellationToken>,
}

#[cfg(feature = "hyper")]
impl Served {
    /// The request's scope, cancelled already if the request is over.
    fn scope(&self) -> Arc<TaskScope> {
        let (scope, over) = self.scope.get(|| self.server.scope.child());
        if over {
            scope.cancel();
        }
        scope
    }
}

/// Held for as long as a served request lasts. Dropping it cancels the request's scope, with what was spawned on it.
#[cfg(feature = "hyper")]
pub(crate) struct RequestEnd(Arc<Served>);

#[cfg(feature = "hyper")]
impl RequestEnd {
    /// Whether the request has, or now gets, a place to stream its response.
    pub(crate) fn streaming(&self) -> bool {
        self.0
            .server
            .streams
            .as_ref()
            .is_none_or(|places| self.0.stream.take(places))
    }

    /// Gives back a place asked for by a request that answers with a whole body.
    pub(crate) fn not_streaming(&self) {
        if self.0.server.streams.is_some() {
            self.0.stream.give_back();
        }
    }

    pub(crate) fn spawn<F>(&self, future: F)
    where
        F: Future<Output = ()> + MaybeSend + 'static,
    {
        self.0.scope().spawn(future);
    }
}

#[cfg(feature = "hyper")]
impl Drop for RequestEnd {
    fn drop(&mut self) {
        if self.0.server.streams.is_some() {
            self.0.stream.end();
        }
        let made = crate::lazy::end_held(
            &mut self.0,
            |served| &served.scope,
            |served| &mut served.scope,
        );
        if let Some(scope) = made {
            scope.cancel();
        }
    }
}

impl RequestContext {
    /// Hosts build contexts; handlers receive them.
    pub fn new(
        request_id: RequestId,
        scope: ScopeHandle,
        shutdown: CancellationToken,
        deadline: Option<Instant>,
        remote_addr: Option<SocketAddr>,
    ) -> Self {
        Self {
            request_id,
            deadline,
            remote_addr,
            connection: ConnectionInfo::default(),
            owner: Owner::Lent { scope, shutdown },
        }
    }

    /// The certificates the client proved it holds, in DER, its own first; empty where the connection asked for none or
    /// the host does not say. What they permit is the application's to decide.
    pub fn peer_certificates(&self) -> &[Bytes] {
        self.connection.peer_certificates()
    }

    /// The context of a request the hyper server is serving, and what ends it.
    #[cfg(feature = "hyper")]
    pub(crate) fn served(
        request_id: RequestId,
        server: &Arc<ServerScopes>,
        deadline: Option<Instant>,
        remote_addr: Option<SocketAddr>,
        connection: ConnectionInfo,
    ) -> (Self, RequestEnd) {
        let served = Arc::new(Served {
            stream: Held::new(),
            server: Arc::clone(server),
            scope: Lazy::new(),
            held: OnceLock::new(),
            shutdown: OnceLock::new(),
        });
        let context = Self {
            connection,
            request_id,
            deadline,
            remote_addr,
            owner: Owner::Served(Arc::clone(&served)),
        };
        (context, RequestEnd(served))
    }

    /// Asks for the place a streaming response needs under the server's limit, before doing anything that a refusal
    /// would leave done. The server holds it until the response ends; asking again takes no second place. It succeeds
    /// where there is no limit, and on a host that keeps none. A request that is over gets no place under a limit.
    pub fn reserve_stream(&self) -> Result<(), StreamsFull> {
        match &self.owner {
            Owner::Lent { .. } => Ok(()),
            #[cfg(feature = "hyper")]
            Owner::Served(served) => match &served.server.streams {
                Some(places) if !served.stream.take(places) => Err(StreamsFull),
                _ => Ok(()),
            },
        }
    }

    /// Spawns a task owned by the request.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + MaybeSend + 'static,
        F::Output: MaybeSend + 'static,
    {
        match &self.owner {
            Owner::Lent { scope, .. } => scope.spawn(future),
            #[cfg(feature = "hyper")]
            Owner::Served(served) => served.scope().spawn(future),
        }
    }

    /// Runs `job`, which blocks its thread, on the runtime's threads for blocking work, owned by the request's scope.
    /// A job still waiting for a thread is dropped when the request ends. One that has started runs to its end, so a
    /// long one looks at [`RequestContext::cancelled`], or a token of its own, and stops itself. The threads, their
    /// limits and the refusals are the runtime's.
    pub fn spawn_blocking<F, R>(&self, job: F) -> Result<JoinHandle<R>, SpawnBlockingError>
    where
        F: FnOnce() -> R + MaybeSend + 'static,
        R: MaybeSend + 'static,
    {
        match &self.owner {
            Owner::Lent { scope, .. } => scope.spawn_blocking(job),
            #[cfg(feature = "hyper")]
            Owner::Served(served) => served.scope().spawn_blocking(job),
        }
    }

    /// A task to spawn on the request's scope with what is said about it, such as its
    /// [`TaskClass`](turul_rt_core::TaskClass): `cx.task().class(TaskClass::Cpu).spawn(work)`. It ends with the request
    /// as [`RequestContext::spawn`]'s tasks do. What a class gets is the runtime's: one that keeps no workers for it
    /// runs the task with the rest. A computing task cancelled while it waits for a worker is dropped when a worker
    /// reaches it.
    pub fn task(&self) -> TaskBuilder<'_> {
        match &self.owner {
            Owner::Lent { scope, .. } => scope.task(),
            #[cfg(feature = "hyper")]
            // The builder borrows the scope, so the request keeps a hold on it.
            Owner::Served(served) => served.held.get_or_init(|| served.scope()).task(),
        }
    }

    /// Completes when the request is cancelled: the client went away, the deadline passed, or shutdown ran out of
    /// grace.
    pub fn cancelled(&self) -> CancelledFuture {
        match &self.owner {
            Owner::Lent { scope, .. } => scope.cancelled(),
            #[cfg(feature = "hyper")]
            Owner::Served(served) => served.scope().handle().cancelled(),
        }
    }

    /// Cancelled when the host begins shutting down. A long-lived stream watches it and ends cleanly.
    pub fn shutdown(&self) -> &CancellationToken {
        match &self.owner {
            Owner::Lent { shutdown, .. } => shutdown,
            // A child: a handler may cancel what it is given, and that must not stop the server.
            #[cfg(feature = "hyper")]
            Owner::Served(served) => served
                .shutdown
                .get_or_init(|| served.server.shutdown.child_token()),
        }
    }
}

impl fmt::Debug for RequestContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestContext")
            .field("request_id", &self.request_id)
            .field("deadline", &self.deadline)
            .field("remote_addr", &self.remote_addr)
            .finish_non_exhaustive()
    }
}
