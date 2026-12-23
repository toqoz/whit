use crate::delivery::{Delivery, Effect, Event, Snapshot};
use crate::{CanvasFrame, CanvasLayer, CanvasRect, Scene, Viewport};
use std::mem;

/// The key identifies every visible or interactive change. Use a small value
/// such as a pose or a revision.
pub trait Model {
    /// An unchanged key must compare equal to itself. Adoption compares the
    /// displayed key to the current key to decide if another frame is due.
    type Key: Copy + Eq;
    type Frame;

    fn key(&self) -> Self::Key;
    fn scene(key: Self::Key, viewport: Viewport) -> Option<Scene>;
    fn frame(key: Self::Key, canvas: CanvasFrame) -> Self::Frame;

    /// Abandon a provisional operation. No commit or persistence here.
    fn cancel(&mut self) {}
    /// Cancel transient work including animations on detach or reconfiguration.
    fn stop(&mut self) {
        self.cancel();
    }
}

/// The point and rect always come from touch-down. The visual key can be
/// latched once at drag recognition if an animation advanced in between.
#[derive(Clone, Copy, Debug)]
pub struct Capture<K> {
    pub operation: i64,
    pub key: K,
    pub rect: CanvasRect,
    pub x: f64,
    pub y: f64,
}

#[cfg_attr(test, derive(Clone))]
struct Pointer<K> {
    slot: String,
    down: i64,
    drag: Option<i64>,
    capture: Capture<K>,
}

/// One mounted host with one outstanding frame and one pointer.
#[cfg_attr(test, derive(Clone))]
pub struct Presenter<M: Model> {
    pub model: M,
    delivery: Delivery<M::Key>,
    pointer: Option<Pointer<M::Key>>,
    sequence: i64,
}

impl<M: Model + Default> Default for Presenter<M> {
    fn default() -> Self {
        Self::new(M::default())
    }
}

impl<M: Model> Presenter<M> {
    pub fn new(model: M) -> Self {
        Self {
            model,
            delivery: Delivery::default(),
            pointer: None,
            sequence: 0,
        }
    }
    pub fn scope(&self) -> i64 {
        self.delivery.scope
    }
    pub fn viewport(&self) -> Option<Viewport> {
        self.delivery.viewport
    }

    /// Call once after an application change. A decision on the pending
    /// frame automatically checks the model again, even after A -> B -> A.
    #[must_use]
    pub fn offer(&mut self) -> Option<M::Frame> {
        let key = self.model.key();
        let viewport = self.delivery.request(&key)?;
        let scene = M::scene(key, viewport)?;
        let slots = scene
            .layers
            .iter()
            .filter_map(|layer| match layer {
                CanvasLayer::Slot { id, rect } => Some((id.clone(), *rect)),
                _ => None,
            })
            .collect();
        self.sequence += 1;
        let revision = self.sequence;
        self.delivery = mem::take(&mut self.delivery).issued(Snapshot {
            revision,
            key,
            slots,
        });
        Some(M::frame(key, scene.frame(self.scope(), revision)))
    }

    fn resolve(&mut self, event: Event) -> Option<M::Frame> {
        let (next, effect) = mem::take(&mut self.delivery).transition(event);
        self.delivery = next;
        let lost = match effect {
            Effect::Ignore => return None,
            Effect::Stop => return self.stop(),
            Effect::Discarded(rev) => self
                .pointer
                .as_ref()
                .is_some_and(|p| p.down == rev || p.drag == Some(rev)),
            Effect::Adopted => self.pointer.as_ref().is_some_and(|p| {
                !self
                    .delivery
                    .shown
                    .as_ref()
                    .is_some_and(|s| s.slots.iter().any(|(id, _)| *id == p.slot))
            }),
        };
        if lost {
            self.pointer = None;
            self.model.cancel();
        }
        self.offer()
    }

    pub fn configure(&mut self, scope: i64, viewport: Option<Viewport>) -> Option<M::Frame> {
        self.resolve(Event::Configure(scope, viewport))
    }
    pub fn adopt(&mut self, revision: i64) -> Option<M::Frame> {
        self.resolve(Event::Adopt(revision))
    }
    pub fn discard(&mut self, revision: i64) -> Option<M::Frame> {
        self.resolve(Event::Discard(revision))
    }
    pub fn reconnect(&mut self) -> Option<M::Frame> {
        self.resolve(Event::Reconnect)
    }

    pub fn stop(&mut self) -> Option<M::Frame> {
        self.pointer = None;
        self.model.stop();
        self.offer()
    }

    fn target(&self, revision: i64, x: f64, y: f64) -> Option<(&str, CanvasRect)> {
        if !self.viewport()?.rect(0., 0., 1., 1.)?.contains(x, y) {
            return None;
        }
        self.delivery.snapshot(revision)?.hit(x, y)
    }
    pub fn hit(&self, revision: i64, x: f64, y: f64) -> Option<&str> {
        self.target(revision, x, y).map(|(id, _)| id)
    }
    pub fn begin(&mut self, revision: i64, slot: &str, x: f64, y: f64) -> Option<Capture<M::Key>> {
        if self.pointer.is_some() {
            return None;
        }
        let (target, rect) = self.target(revision, x, y)?;
        if target != slot {
            return None;
        }
        let key = self.delivery.snapshot(revision)?.key;
        self.sequence += 1;
        let capture = Capture {
            operation: self.sequence,
            key,
            rect,
            x,
            y,
        };
        self.pointer = Some(Pointer {
            slot: slot.to_owned(),
            down: revision,
            drag: None,
            capture,
        });
        Some(capture)
    }

    pub fn captured(&self) -> bool {
        self.pointer.is_some()
    }

    /// Only the *first* recognized movement updates the visual origin. Never
    /// use subsequent preview frames as the basis of the next movement.
    pub fn drag(&mut self, operation: i64, revision: i64) -> Option<Capture<M::Key>> {
        let p = self
            .pointer
            .as_mut()
            .filter(|p| p.capture.operation == operation)?;
        if p.drag.is_none() {
            let layout = self.delivery.snapshot(revision)?;
            if revision < p.down || !layout.slots.iter().any(|(id, _)| *id == p.slot) {
                return None;
            }
            p.capture.key = layout.key;
            p.drag = Some(revision);
        }
        Some(p.capture)
    }

    pub fn end(&mut self, operation: i64) -> Option<Capture<M::Key>> {
        if self.pointer.as_ref()?.capture.operation != operation {
            return None;
        }
        self.pointer.take().map(|p| p.capture)
    }

    pub fn cancel(&mut self, operation: i64) -> Option<M::Frame> {
        self.end(operation)?;
        self.model.cancel();
        self.offer()
    }
}
