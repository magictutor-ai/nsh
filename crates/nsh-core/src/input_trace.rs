//! An opt-in platform input stamp scoped to synchronous event delivery.
// MagicTutor fork: 供 macOS 端到端输入延迟追踪（input -> ydoc -> presentation）传递同步事件印记；退场条件：上游原生提供端到端输入追踪机制后可移除。

use std::cell::Cell;

/// Platform input identity and access to its monotonic clock.
#[derive(Clone, Copy)]
pub struct InputTrace {
    sequence: u64,
    family: &'static str,
    clock: fn() -> u64,
}

/// Opaque provenance for a projected piece of content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentStamp {
    /// Native input that produced the content.
    pub sequence: u64,
    /// Application revision read by the content projection.
    pub revision: u64,
}

impl InputTrace {
    /// Creates a stamp for one native event. The family contains no user data.
    pub fn new(sequence: u64, family: &'static str, clock: fn() -> u64) -> Self {
        Self {
            sequence,
            family,
            clock,
        }
    }

    /// Records a stage on this input's clock.
    pub fn record(self, stage: &'static str) {
        log::info!(target: "nsh::perf",
            "presentation_input phase={} sequence={} family={} host_ticks={}",
            stage, self.sequence, self.family, (self.clock)());
    }

    /// Records the confirmed store revision caused during this event's delivery.
    pub fn record_revision(self, revision: u64) {
        log::info!(target: "nsh::perf",
            "presentation_input phase=ydoc sequence={} family={} host_ticks={} revision={}",
            self.sequence, self.family, (self.clock)(), revision);
    }

    /// Associates a piece of projected content with this event and revision.
    pub fn content_stamp(self, revision: u64) -> ContentStamp {
        ContentStamp {
            sequence: self.sequence,
            revision,
        }
    }
}

crate::pooled_thread_local! {
    static CURRENT: Cell<Option<InputTrace>> = const { Cell::new(None) };
}

/// The input being delivered synchronously on this thread, if instrumented.
pub fn current() -> Option<InputTrace> {
    CURRENT.with(Cell::get)
}

/// Makes a platform stamp available to listeners for this event only.
pub fn with_input<R>(stamp: InputTrace, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<InputTrace>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|c| c.set(self.0));
        }
    }
    let prev = CURRENT.with(|c| c.replace(Some(stamp)));
    let _restore = Restore(prev);
    f()
}
