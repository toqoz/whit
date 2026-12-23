//! Tell the screens showing an application-owned state that it changed.
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

type Listener<S> = Arc<dyn Fn(S) -> bool + Send + Sync>;

struct Slots<S> {
    next: u64,
    entries: Vec<(u64, Listener<S>)>,
}

/// The screens watching one live model source. Keep it in a field named
/// `listeners` for `#[whit_query_uniffi::live_model]`.
///
/// Callbacks can call back in, so notify after releasing your own locks.
/// Notifications from several threads can then arrive out of order: number
/// each state while holding the lock that protects it, and the generated
/// models keep the newest.
pub struct Listeners<S>(Mutex<Slots<S>>);

impl<S> Default for Listeners<S> {
    fn default() -> Self {
        Self(Mutex::new(Slots {
            next: 0,
            entries: Vec::new(),
        }))
    }
}

impl<S: Clone> Listeners<S> {
    fn lock(&self) -> MutexGuard<'_, Slots<S>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Call `listener` with each state until it returns false or is removed.
    pub fn add(&self, listener: impl Fn(S) -> bool + Send + Sync + 'static) -> u64 {
        let mut slots = self.lock();
        let id = slots.next;
        slots.next += 1;
        slots.entries.push((id, Arc::new(listener)));
        id
    }

    /// False if it was already removed. A call already running can still finish.
    pub fn remove(&self, id: u64) -> bool {
        let mut slots = self.lock();
        let found = slots.entries.iter().position(|(other, _)| *other == id);
        let old = found.map(|index| slots.entries.remove(index));
        // Dropping a native callback can call back in.
        drop(slots);
        old.is_some()
    }

    /// Show `state` on every screen. A listener that fails is removed and
    /// the others still receive it.
    pub fn notify(&self, state: &S) {
        let entries = self.lock().entries.clone();
        for (id, listener) in entries {
            if !listener(state.clone()) {
                crate::__private::callback_failed(self.remove(id));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Weak;

    #[test]
    fn a_failing_listener_is_removed_and_the_others_continue() {
        let listeners = Listeners::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = |name: &'static str, last: u32| {
            let seen = seen.clone();
            move |state: u32| {
                seen.lock().unwrap().push((name, state));
                state < last
            }
        };
        listeners.add(log("fails", 1));
        let stays = listeners.add(log("stays", u32::MAX));
        listeners.notify(&1);
        listeners.notify(&2);
        assert!(listeners.remove(stays) && !listeners.remove(stays));
        listeners.notify(&3);
        assert_eq!(
            *seen.lock().unwrap(),
            [("fails", 1), ("stays", 1), ("stays", 2)]
        );
    }

    #[test]
    fn a_listener_can_call_back_in_even_while_it_is_dropped() {
        struct OnDrop(Weak<Listeners<u32>>);
        impl Drop for OnDrop {
            fn drop(&mut self) {
                if let Some(listeners) = self.0.upgrade() {
                    listeners.add(|_| true);
                }
            }
        }
        let listeners = Arc::new(Listeners::default());
        let guard = OnDrop(Arc::downgrade(&listeners));
        let id = listeners.add(move |state| {
            let listeners = guard.0.upgrade().unwrap();
            assert!(listeners.remove(0));
            if state == 0 {
                listeners.notify(&1);
            }
            true
        });
        assert_eq!(id, 0);
        listeners.notify(&0);
        assert!(listeners.remove(1));
    }
}
