//! A `tracing` subscriber that records every event, for tests that assert on
//! what a library logs.

use std::sync::{Arc, Mutex, Once};

/// One event: its level and fields (name and debug text).
pub(crate) type Logged = (tracing::Level, Vec<(String, String)>);

/// Records every event. Clones share one list.
///
/// Install it on one thread with `tracing::subscriber::with_default`. Creating one also
/// installs [`Bystander`] as the global default, once per test binary.
#[derive(Clone)]
pub(crate) struct Capture(Arc<Mutex<Vec<Logged>>>);

impl Default for Capture {
    fn default() -> Self {
        static BYSTANDER: Once = Once::new();
        BYSTANDER.call_once(|| {
            // An error means a global default is already set, so no thread falls back to
            // the no-op one either.
            let _ = tracing::subscriber::set_global_default(Bystander);
        });
        Self(Arc::default())
    }
}

impl Capture {
    /// The events recorded so far.
    pub(crate) fn events(&self) -> Vec<Logged> {
        self.0.lock().unwrap().clone()
    }
}

struct Fields(Vec<(String, String)>);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push((field.name().to_owned(), format!("{value:?}")));
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        self.0.push((field.name().to_owned(), value.to_owned()));
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(Vec::new());
        event.record(&mut fields);
        self.0
            .lock()
            .unwrap()
            .push((*event.metadata().level(), fields.0));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// The global default for the threads that run no [`Capture`]: it records nothing, but it
/// keeps every callsite's cached interest at "sometimes".
///
/// Without a global default, those threads use the no-op dispatcher. While exactly one
/// scoped dispatcher is alive, `tracing-core` (0.1.36, `callsite.rs` `Dispatchers`)
/// computes a callsite's interest on its first hit from the hitting thread's default
/// alone. A test thread without a capture that reaches a `warn!` first caches
/// "never" for it, and the capturing test then records no event.
struct Bystander;

impl tracing::Subscriber for Bystander {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        false
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
