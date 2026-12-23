//! Value transitions for a single host. No app calls, clocks or builders.
//! Moving ownership keeps state transitions independent of slot count.
use crate::{CanvasRect, Viewport};

#[cfg_attr(test, derive(Clone))]
pub(crate) struct Snapshot<K> {
    pub revision: i64,
    pub key: K,
    pub slots: Vec<(String, CanvasRect)>,
}

impl<K> Snapshot<K> {
    pub fn hit(&self, x: f64, y: f64) -> Option<(&str, CanvasRect)> {
        self.slots
            .iter()
            .rev()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(id, rect)| (id.as_str(), *rect))
    }
}

// A revision already handed to the UI cannot be overwritten. A change of
// scope or coordinate system invalidates its geometry immediately, but the
// host still owes us a decision unless it reconnects.
#[cfg_attr(test, derive(Clone))]
enum Pending<K> {
    Ready(Snapshot<K>),
    Invalidated(i64),
}

impl<K> Pending<K> {
    fn revision(&self) -> i64 {
        match self {
            Self::Ready(s) => s.revision,
            Self::Invalidated(r) => *r,
        }
    }
}

pub(crate) enum Event {
    Configure(i64, Option<Viewport>),
    Adopt(i64),
    Discard(i64),
    Reconnect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Effect {
    Ignore,
    Stop,
    Adopted,
    Discarded(i64),
}

#[cfg_attr(test, derive(Clone))]
pub(crate) struct Delivery<K> {
    pub scope: i64,
    pub viewport: Option<Viewport>,
    pub shown: Option<Snapshot<K>>,
    pending: Option<Pending<K>>,
}

impl<K> Default for Delivery<K> {
    fn default() -> Self {
        Self {
            scope: 0,
            viewport: None,
            shown: None,
            pending: None,
        }
    }
}

impl<K: Eq> Delivery<K> {
    pub fn snapshot(&self, revision: i64) -> Option<&Snapshot<K>> {
        if let Some(Pending::Ready(s)) = &self.pending
            && s.revision == revision
        {
            return Some(s);
        }
        self.shown.as_ref().filter(|s| s.revision == revision)
    }

    pub fn request(&self, key: &K) -> Option<Viewport> {
        if self.pending.is_some() || self.shown.as_ref().is_some_and(|s| s.key == *key) {
            return None;
        }
        self.viewport
    }

    pub fn issued(mut self, frame: Snapshot<K>) -> Self {
        debug_assert!(self.request(&frame.key).is_some());
        self.pending = Some(Pending::Ready(frame));
        self
    }

    pub fn transition(mut self, event: Event) -> (Self, Effect) {
        let effect = match event {
            Event::Configure(scope, viewport) => {
                if self.scope == scope && self.viewport == viewport {
                    return (self, Effect::Ignore);
                }
                self.scope = scope;
                self.viewport = viewport;
                self.shown = None;
                self.pending = self.pending.map(|s| Pending::Invalidated(s.revision()));
                Effect::Stop
            }
            Event::Reconnect => {
                self.shown = None;
                self.pending = None;
                Effect::Stop
            }
            Event::Adopt(revision) | Event::Discard(revision) => {
                if self
                    .pending
                    .as_ref()
                    .is_none_or(|s| s.revision() != revision)
                {
                    return (self, Effect::Ignore);
                }
                let candidate = self.pending.take();
                if matches!(event, Event::Adopt(_)) {
                    if let Some(Pending::Ready(s)) = candidate {
                        self.shown = Some(s);
                    }
                    Effect::Adopted
                } else {
                    Effect::Discarded(revision)
                }
            }
        };
        (self, effect)
    }
}
