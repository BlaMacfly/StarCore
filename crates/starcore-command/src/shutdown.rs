//! Delayed server shutdown (NexusForever's `ShutdownManager`, without the announcements to players yet).

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Stops the server now or after a delay, by cancelling its stop token.
#[derive(Debug, Clone)]
pub struct Shutdown {
    stop: CancellationToken,
    pending: Arc<Mutex<Option<CancellationToken>>>,
}

impl Shutdown {
    /// `stop` is the token every server watches.
    pub fn new(stop: CancellationToken) -> Self {
        Self { stop, pending: Arc::default() }
    }

    pub fn stop_token(&self) -> &CancellationToken {
        &self.stop
    }

    fn pending(&self) -> MutexGuard<'_, Option<CancellationToken>> {
        self.pending.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Whether a delayed shutdown is pending.
    pub fn is_pending(&self) -> bool {
        self.pending().is_some()
    }

    /// Stops the server after `delay`, unless a shutdown is already pending (`false`). Needs a Tokio runtime.
    pub fn schedule(&self, delay: Duration) -> bool {
        let mut pending = self.pending();
        if pending.is_some() {
            return false;
        }
        let cancel = CancellationToken::new();
        *pending = Some(cancel.clone());
        let stop = self.stop.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(delay) => {
                    tracing::info!("stopping: the scheduled shutdown is due");
                    stop.cancel();
                }
                () = cancel.cancelled() => {}
                () = stop.cancelled() => {}
            }
        });
        true
    }

    /// Cancels the pending shutdown; `false` if there was none.
    pub fn cancel(&self) -> bool {
        match self.pending().take() {
            Some(cancel) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }
}
