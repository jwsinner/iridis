//! Build coordination with background work (T5): Expert's priority while user jobs run.
//!
//! The queue does not know Expert. Background work registers a [`Background`] (ide-lsp's
//! `Session::priority_handle()` implements it; any closure does too), and the queue tells
//! it which [`Priority`] to run at. The policy decides when (ADR 0171):
//!
//! - [`PriorityPolicy::Dynamic`]: lowered when the first user compile/test starts, restored
//!   after the last one ends. Used where the OS lets the IDE undo the change (macOS,
//!   Windows; Linux with `CAP_SYS_NICE` or a sufficient `RLIMIT_NICE`).
//! - [`PriorityPolicy::Fixed`]: background work runs lowered from the moment it registers
//!   and is never raised. Used on Linux without privilege, where a lowered nice value cannot
//!   be raised back. Priority only matters while something competes for the CPU, so an
//!   always-lowered Expert loses nothing while the user's jobs are idle, and yields to them
//!   (and to the IDE's own threads) when they are not.
//! - [`PriorityPolicy::Off`]: never touched (measurement baseline).

use std::sync::{Arc, Mutex};

use ide_proc::Priority;

/// Background work whose priority the job queue controls (Expert's process tree).
///
/// Invariant for implementers: `set_priority` must not block (it is called with the queue's
/// coordination lock held): post a message to the owner's thread and return.
pub trait Background: Send + Sync {
    /// Run at `priority` from now on. [`Priority::Normal`] means "restore what it had".
    fn set_priority(&self, priority: Priority);
}

impl<F: Fn(Priority) + Send + Sync> Background for F {
    fn set_priority(&self, priority: Priority) {
        self(priority)
    }
}

/// When background work is lowered. See the module docs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriorityPolicy {
    /// Lowered to `during` while at least one user compile or test runs; restored after.
    Dynamic {
        /// Priority while user work runs.
        during: Priority,
    },
    /// Set to `level` when registered; never raised.
    Fixed {
        /// The background level.
        level: Priority,
    },
    /// Never changed.
    Off,
}

impl PriorityPolicy {
    /// `Dynamic { during: Low }` where restoring is possible
    /// ([`ide_proc::priority_restorable`]), otherwise `Fixed { level: Low }` (ADR 0171).
    pub fn auto() -> Self {
        if ide_proc::priority_restorable() {
            PriorityPolicy::Dynamic {
                during: Priority::Low,
            }
        } else {
            PriorityPolicy::Fixed {
                level: Priority::Low,
            }
        }
    }
}

/// Identifies a registered [`Background`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BackgroundId(u64);

pub(crate) struct Coordinator {
    state: Mutex<CoordState>,
}

struct CoordState {
    policy: PriorityPolicy,
    /// User jobs that compile or test, running now.
    active: u32,
    next: u64,
    backgrounds: Vec<(BackgroundId, Arc<dyn Background>)>,
}

impl Coordinator {
    pub(crate) fn new(policy: PriorityPolicy) -> Self {
        Self {
            state: Mutex::new(CoordState {
                policy,
                active: 0,
                next: 1,
                backgrounds: Vec::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CoordState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn policy(&self) -> PriorityPolicy {
        self.lock().policy
    }

    pub(crate) fn active(&self) -> u32 {
        self.lock().active
    }

    pub(crate) fn register(&self, b: Arc<dyn Background>) -> BackgroundId {
        let mut s = self.lock();
        let id = BackgroundId(s.next);
        s.next += 1;
        match s.policy {
            PriorityPolicy::Fixed { level } => b.set_priority(level),
            PriorityPolicy::Dynamic { during } if s.active > 0 => b.set_priority(during),
            _ => {}
        }
        s.backgrounds.push((id, b));
        id
    }

    pub(crate) fn unregister(&self, id: BackgroundId) {
        self.lock().backgrounds.retain(|(b, _)| *b != id);
    }

    /// A user compile/test started.
    pub(crate) fn enter(&self) {
        let mut s = self.lock();
        s.active += 1;
        if s.active == 1
            && let PriorityPolicy::Dynamic { during } = s.policy
        {
            for (_, b) in &s.backgrounds {
                b.set_priority(during);
            }
        }
    }

    /// A user compile/test ended.
    pub(crate) fn leave(&self) {
        let mut s = self.lock();
        s.active = s.active.saturating_sub(1);
        if s.active == 0 && matches!(s.policy, PriorityPolicy::Dynamic { .. }) {
            for (_, b) in &s.backgrounds {
                b.set_priority(Priority::Normal);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorder() -> (Arc<dyn Background>, Arc<Mutex<Vec<Priority>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        (Arc::new(move |p: Priority| s.lock().unwrap().push(p)), seen)
    }

    #[test]
    fn dynamic_lowers_once_and_restores_after_the_last_job() {
        let c = Coordinator::new(PriorityPolicy::Dynamic {
            during: Priority::Low,
        });
        let (b, seen) = recorder();
        c.register(b);
        c.enter();
        c.enter();
        c.leave();
        assert_eq!(*seen.lock().unwrap(), [Priority::Low]);
        c.leave();
        assert_eq!(*seen.lock().unwrap(), [Priority::Low, Priority::Normal]);
        // Registered while a job runs: lowered at once.
        c.enter();
        let (b2, seen2) = recorder();
        let id = c.register(b2);
        assert_eq!(*seen2.lock().unwrap(), [Priority::Low]);
        c.unregister(id);
        c.leave();
        assert_eq!(*seen2.lock().unwrap(), [Priority::Low]);
    }

    #[test]
    fn fixed_lowers_at_registration_and_never_raises() {
        let c = Coordinator::new(PriorityPolicy::Fixed {
            level: Priority::Low,
        });
        let (b, seen) = recorder();
        c.register(b);
        c.enter();
        c.leave();
        assert_eq!(*seen.lock().unwrap(), [Priority::Low]);
    }

    #[test]
    fn off_never_touches() {
        let c = Coordinator::new(PriorityPolicy::Off);
        let (b, seen) = recorder();
        c.register(b);
        c.enter();
        c.leave();
        assert!(seen.lock().unwrap().is_empty());
    }
}
