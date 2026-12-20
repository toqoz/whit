use crate::{CanvasFrame, CanvasLayer, CanvasRect, Scene, Viewport};

/// Only hit regions and a small application-defined key survive delivery.
/// The key must identify every change to visual or interaction state.
struct Snapshot<K> {
    revision: i64,
    key: K,
    current: bool,
    slots: Vec<(String, CanvasRect)>,
}

impl<K> Snapshot<K> {
    fn hit(&self, x: f64, y: f64) -> Option<(&str, CanvasRect)> {
        self.slots
            .iter()
            .rev()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, r)| (id.as_str(), *r))
    }
}

/// The operation survives new revisions. Its original rect and touch location
/// remain fixed even if the slot moves under the finger.
#[derive(Debug, Clone, Copy)]
pub struct Capture<K> {
    pub operation: i64,
    pub revision: i64,
    pub key: K,
    pub rect: CanvasRect,
    pub x: f64,
    pub y: f64,
}

/// One host and one pointer per presenter. The host must resolve each offered
/// frame exactly once with adopt or discard, or reconnect after losing it.
pub struct Presenter<K> {
    sequence: i64,
    scope: i64,
    viewport: Option<Viewport>,
    shown: Option<Snapshot<K>>,
    pending: Option<Snapshot<K>>,
    capture: Option<(String, Capture<K>)>,
}

impl<K> Default for Presenter<K> {
    fn default() -> Self {
        Self {
            sequence: 0,
            scope: 0,
            viewport: None,
            shown: None,
            pending: None,
            capture: None,
        }
    }
}

impl<K: Copy + PartialEq> Presenter<K> {
    pub fn scope(&self) -> i64 {
        self.scope
    }
    pub fn viewport(&self) -> Option<Viewport> {
        self.viewport
    }

    /// Change of coordinate system or scope invalidates input immediately.
    /// Keep the pending frame until the host resolves it, even across reset.
    pub fn configure(&mut self, scope: i64, viewport: Option<Viewport>) -> bool {
        if self.scope == scope && self.viewport == viewport {
            return false;
        }
        self.scope = scope;
        self.viewport = viewport;
        self.capture = None;
        self.shown = None;
        if let Some(pending) = &mut self.pending {
            pending.current = false;
        }
        true
    }

    pub fn reconnect(&mut self) {
        self.capture = None;
        self.shown = None;
        self.pending = None;
    }

    /// Do not call the builder if the host is still deciding on a frame, or
    /// if the model already matches the displayed snapshot.
    pub fn offer(
        &mut self,
        key: K,
        build: impl FnOnce(Viewport) -> Option<Scene>,
    ) -> Option<CanvasFrame> {
        let viewport = self.viewport?;
        if self.pending.is_some() || self.shown.as_ref().is_some_and(|s| s.key == key) {
            return None;
        }
        let scene = build(viewport)?;
        let slots = scene
            .layers
            .iter()
            .filter_map(|layer| match layer {
                CanvasLayer::Slot { id, rect } => Some((id.clone(), *rect)),
                _ => None,
            })
            .collect();
        self.sequence += 1;
        self.pending = Some(Snapshot {
            revision: self.sequence,
            key,
            slots,
            current: true,
        });
        Some(scene.frame(self.scope, self.sequence))
    }

    /// Returns true only for the outstanding revision. Re-offer the latest
    /// model after either resolution, including a change back to the old value.
    pub fn adopt(&mut self, revision: i64) -> bool {
        if !self.pending_matches(revision) {
            return false;
        }
        self.shown = self.pending.take().filter(|s| s.current);
        // A discarded frame cannot end the lifetime of a native slot.
        if let Some((target, _)) = &self.capture
            && !self
                .shown
                .as_ref()
                .is_some_and(|frame| frame.slots.iter().any(|(id, _)| id == target))
        {
            self.cancel();
        }
        true
    }

    pub fn discard(&mut self, revision: i64) -> bool {
        if !self.pending_matches(revision) {
            return false;
        }
        self.pending = None;
        if self
            .capture
            .as_ref()
            .is_some_and(|(_, c)| c.revision == revision)
        {
            self.cancel();
        }
        true
    }

    fn pending_matches(&self, revision: i64) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|s| s.revision == revision)
    }

    fn snapshot(&self, revision: i64) -> Option<&Snapshot<K>> {
        [self.shown.as_ref(), self.pending.as_ref()]
            .into_iter()
            .flatten()
            .find(|s| s.current && s.revision == revision)
    }

    fn target(&self, revision: i64, x: f64, y: f64) -> Option<(&str, CanvasRect)> {
        self.viewport?
            .rect(0., 0., 1., 1.)?
            .contains(x, y)
            .then_some(())?;
        self.snapshot(revision)?.hit(x, y)
    }

    pub fn hit(&self, revision: i64, x: f64, y: f64) -> Option<&str> {
        self.target(revision, x, y).map(|(id, _)| id)
    }

    pub fn begin(&mut self, revision: i64, slot: &str, x: f64, y: f64) -> Option<Capture<K>> {
        if self.capture.is_some() {
            return None;
        }
        let snapshot = self.snapshot(revision)?;
        let (target, rect) = self.target(revision, x, y)?;
        if target != slot {
            return None;
        }
        let key = snapshot.key;
        self.sequence += 1;
        let capture = Capture {
            operation: self.sequence,
            revision,
            key,
            rect,
            x,
            y,
        };
        self.capture = Some((slot.to_owned(), capture));
        Some(capture)
    }

    pub fn captured(&self) -> bool {
        self.capture.is_some()
    }
    pub fn capture(&self, operation: i64) -> Option<Capture<K>> {
        self.capture
            .as_ref()
            .map(|(_, c)| *c)
            .filter(|c| c.operation == operation)
    }
    pub fn end(&mut self, operation: i64) -> Option<Capture<K>> {
        self.capture(operation)?;
        self.capture.take().map(|(_, c)| c)
    }
    pub fn cancel(&mut self) {
        self.capture = None;
    }
}
