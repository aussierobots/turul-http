//! What the examples and harnesses import, so that none of them chooses a backend: turul-rt's example prelude, and the
//! connector and sockets that go with its runtime. That runtime is Turul Native. `--features turul-http-example-prelude/tokio` runs the same
//! code on Tokio.

/// `use turul_http_example_prelude::prelude::*;`
pub mod prelude {
    pub use example_prelude::prelude::*;

    #[cfg(not(feature = "tokio"))]
    pub use turul_http::NativeConnector as Connector;
    #[cfg(feature = "tokio")]
    pub use turul_http::TokioConnector as Connector;
    #[cfg(not(feature = "tokio"))]
    pub use turul_rt_native::net::{TcpListener, TcpStream};
    #[cfg(feature = "tokio")]
    pub use turul_rt_tokio::net::{TcpListener, TcpStream};

    /// The backend's name, for reports.
    pub const BACKEND: &str = if cfg!(feature = "tokio") {
        "tokio"
    } else {
        "native"
    };

    /// The wake-ups the runtime's own scheduler has issued, when it has one that counts them.
    #[must_use]
    pub fn wake_ups(runtime: &Runtime) -> Option<usize> {
        #[cfg(all(not(feature = "tokio"), feature = "candidates"))]
        return runtime.wake_ups();
        #[cfg(any(feature = "tokio", not(feature = "candidates")))]
        {
            let _ = runtime;
            None
        }
    }

    /// What the runtime's scheduler has done, as names and totals; empty when it keeps none.
    #[cfg(feature = "counters")]
    #[must_use]
    pub fn scheduler_counts(runtime: &Runtime) -> Vec<(&'static str, u64)> {
        #[cfg(not(feature = "tokio"))]
        return runtime.counts();
        #[cfg(feature = "tokio")]
        {
            let _ = runtime;
            Vec::new()
        }
    }
}
