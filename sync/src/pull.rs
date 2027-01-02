//! A stream's monotone position belongs to the same store as its data.
//! The adapter fetches and validates a complete range outside the writer.
use super::{Store, SyncTx, Tx, invalid};

pub struct Pull(&'static str);

impl Pull {
    pub const fn new(stream: &'static str) -> Self {
        Self(stream)
    }

    pub(crate) fn stream(&self) -> &'static str {
        self.0
    }

    pub fn position<S: Store>(&self, store: &S) -> Result<i64, S::Error> {
        store.read(|tx| Ok(tx.position(self.0)?.unwrap_or(0)))
    }

    /// Whether a pull of this stream has ever been committed. Position 0
    /// can also be a finished pull of an empty library.
    pub fn completed<S: Store>(&self, store: &S) -> Result<bool, S::Error> {
        store.read(|tx| Ok(tx.position(self.0)?.is_some()))
    }

    /// Late responses must never apply writes to a different starting point.
    pub fn commit<S: Store, T>(
        &self,
        store: &S,
        from: i64,
        to: i64,
        apply: impl FnOnce(&Tx<'_, S>) -> Result<T, S::Error>,
    ) -> Result<T, S::Error> {
        #[cfg(feature = "tracing")]
        let span = tracing::info_span!(target: "whit_sync", "sync.pull.commit",
            outcome = tracing::field::Empty, otel.status_code = tracing::field::Empty)
        .entered();
        let result = store.write(|tx| {
            if to < from || tx.position(self.0)?.unwrap_or(0) != from {
                return Err(invalid::<S::Backend, _>("stale pull range"));
            }
            let result = apply(tx)?;
            tx.set_position(self.0, to)?;
            Ok(result)
        });
        #[cfg(feature = "tracing")]
        if result.is_ok() {
            span.record("outcome", "committed");
        } else {
            span.record("outcome", "failed")
                .record("otel.status_code", "ERROR");
        }
        result
    }
}
