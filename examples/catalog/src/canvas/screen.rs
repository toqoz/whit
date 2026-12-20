//! A screen-local handle. No catalog, network or database lock on the input path.
use super::{CanvasFrame, CanvasSlot, Layout, prism};
use std::f64::consts::TAU;
use std::sync::{Arc, Mutex};

const STOPS: i32 = 12;
const SPIN_MS: i64 = 320;

// The angle shown to assistive technology is the chosen stop. Only the facets
// interpolate between stops. A second tap starts at the current visual pose.
#[derive(Clone, Copy, PartialEq)]
struct Scene {
    layout: Layout,
    scope: i64,
    front: bool,
    taps: i32,
    angle: i32,
    pose: f64,
    animating: bool,
}

impl Scene {
    fn frame(self, revision: i64) -> CanvasFrame {
        let panel = self.layout.panel;
        CanvasFrame {
            revision,
            scope: self.scope,
            front: self.front,
            taps: self.taps,
            angle: self.angle,
            animating: self.animating,
            triangles: prism::project(
                self.pose * TAU / f64::from(STOPS),
                panel.width / panel.height,
            ),
            layers: self.layout.layers(self.front),
            reading_order: vec![CanvasSlot::Panel, CanvasSlot::Answer],
        }
    }
}

#[derive(Clone, Copy)]
struct Press {
    id: i64,
    origin: f64,
    width: f64,
    start: i32,
}

impl Press {
    // Compare against the actual stop boundaries in stage coordinates.
    // A point exactly on a boundary selects the higher stop.
    fn select(self, x: f64) -> i32 {
        let steps = (-STOPS..STOPS)
            .take_while(|&i| {
                x >= self.origin + (f64::from(i) + 0.5) * self.width / f64::from(STOPS)
            })
            .count() as i32
            - STOPS;
        (self.start + steps).rem_euclid(STOPS)
    }
}

struct Spin {
    start: i64,
    from: f64,
    position: f64,
}

#[derive(Default)]
struct Session {
    layout: Option<Layout>,
    scope: i64,
    behind: bool,
    taps: i32,
    angle: i32,
    preview: Option<i32>,
    press: Option<Press>,
    spin: Option<Spin>,
    sequence: i64,
    shown: Option<(i64, Scene)>,
    pending: Option<(i64, Scene)>,
}

impl Session {
    // Never overwrite a frame that was handed to the UI. While it is in
    // flight we keep editing the model. Adoption always rechecks the latest
    // state, even when it went A -> B -> A before B was displayed.
    fn offer(&mut self) -> Option<CanvasFrame> {
        if self.pending.is_some() {
            return None;
        }
        let angle = self.preview.unwrap_or(self.angle);
        let scene = Scene {
            layout: self.layout?,
            scope: self.scope,
            front: !self.behind,
            taps: self.taps,
            angle,
            animating: self.spin.is_some(),
            pose: self
                .spin
                .as_ref()
                .map_or(f64::from(angle), |spin| spin.position),
        };
        if self.shown.is_some_and(|(_, old)| old == scene) {
            return None;
        }
        self.sequence += 1;
        self.pending = Some((self.sequence, scene));
        Some(scene.frame(self.sequence))
    }

    fn hit(&self, revision: i64, x: f64, y: f64) -> Option<Scene> {
        [self.shown, self.pending]
            .into_iter()
            .flatten()
            .find(|(id, s)| {
                *id == revision
                    && s.scope == self.scope
                    && Some(s.layout) == self.layout
                    && s.layout.hits_panel(x, y)
            })
            .map(|(_, s)| s)
    }

    fn stop(&mut self) {
        self.press = None;
        self.preview = None;
        self.spin = None;
    }

    fn sample(&mut self, now: i64, reduced: bool) {
        let Some(spin) = &mut self.spin else { return };
        let elapsed = now.saturating_sub(spin.start);
        if reduced || elapsed >= SPIN_MS {
            self.spin = None;
        } else {
            let t = elapsed.max(0) as f64 / SPIN_MS as f64;
            let next = spin.from + (f64::from(self.angle) - spin.from) * t * t * (3. - 2. * t);
            spin.position = spin.position.max(next);
        }
    }

    fn rotate(&mut self, now: i64, reduced: bool) {
        // Retarget at the event time even if intervening display ticks were skipped.
        self.sample(now, reduced);
        let from = self
            .spin
            .as_ref()
            .map_or(f64::from(self.angle), |s| s.position);
        self.taps = self.taps.saturating_add(1);
        self.angle = (self.angle + 1) % STOPS;
        let target = f64::from(self.angle);
        let distance = (target - from).rem_euclid(f64::from(STOPS));
        let from = target - distance;
        self.spin = (!reduced && distance > 0.).then_some(Spin {
            start: now,
            from,
            position: from,
        });
    }
}

#[derive(Default, uniffi::Object)]
pub struct CanvasScreen(Mutex<Session>);

#[uniffi::export]
impl CanvasScreen {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn resize(&self, width: f64, height: f64, pixels_per_unit: f64) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        let layout = Layout::new(width, height, pixels_per_unit);
        if s.layout != layout {
            s.stop();
            s.layout = layout;
        }
        s.offer()
    }

    pub fn adopt(&self, revision: i64) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        if s.pending?.0 != revision {
            return None;
        }
        s.shown = s.pending.take();
        s.offer()
    }

    pub fn toggle(&self) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        s.behind = !s.behind;
        s.offer()
    }

    pub fn reset(&self) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        s.stop();
        s.scope += 1;
        s.taps = 0;
        s.angle = 0;
        s.behind = false;
        s.offer()
    }

    /// Zero denotes rejection. The host tracks one pointer until up or cancel.
    pub fn begin(&self, revision: i64, x: f64, y: f64) -> i64 {
        let mut s = self.0.lock().unwrap();
        let Some(scene) = s.hit(revision, x, y) else {
            return 0;
        };
        if s.press.is_some() {
            return 0;
        }
        s.sequence += 1;
        s.press = Some(Press {
            id: s.sequence,
            origin: x,
            width: scene.layout.panel.width,
            start: scene.angle,
        });
        s.sequence
    }

    pub fn drag(&self, operation: i64, x: f64) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        let press = s.press.filter(|p| p.id == operation && x.is_finite())?;
        s.spin = None;
        s.preview = Some(press.select(x));
        s.offer()
    }

    pub fn end_drag(&self, operation: i64, x: f64) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        let press = s.press.filter(|p| p.id == operation)?;
        s.stop();
        if x.is_finite() {
            s.angle = press.select(x);
        }
        s.offer()
    }

    pub fn finish_tap(
        &self,
        operation: i64,
        revision: i64,
        x: f64,
        y: f64,
        now_ms: i64,
        reduce_motion: bool,
    ) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        if s.press?.id != operation {
            return None;
        }
        s.press = None;
        if s.preview.take().is_none() && s.hit(revision, x, y).is_some() {
            s.rotate(now_ms, reduce_motion);
        }
        s.offer()
    }

    pub fn cancel(&self, operation: i64) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        if s.press?.id != operation {
            return None;
        }
        s.press = None;
        s.preview = None;
        s.offer()
    }

    pub fn activate(&self, scope: i64, now_ms: i64, reduce_motion: bool) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        if s.scope != scope || s.press.is_some() || s.layout.is_none() {
            return None;
        }
        s.rotate(now_ms, reduce_motion);
        s.offer()
    }

    pub fn adjust(&self, scope: i64, delta: i32) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        if s.scope != scope || s.press.is_some() || s.layout.is_none() {
            return None;
        }
        s.spin = None;
        s.angle = (s.angle + delta.signum()).rem_euclid(STOPS);
        s.offer()
    }

    pub fn tick(&self, now_ms: i64, reduce_motion: bool) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        s.sample(now_ms, reduce_motion);
        s.offer()
    }

    pub fn stop(&self) -> Option<CanvasFrame> {
        let mut s = self.0.lock().unwrap();
        s.stop();
        s.offer()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> (Arc<CanvasScreen>, CanvasFrame) {
        let screen = CanvasScreen::new();
        let frame = screen.resize(360., 240., 2.).unwrap();
        assert!(screen.adopt(frame.revision).is_none());
        (screen, frame)
    }

    #[test]
    fn hit_uses_the_visible_layout_not_the_latest_model() {
        let (s, a) = ready();
        let b = s.toggle().unwrap();
        for _ in 0..100 {
            assert!(s.toggle().is_none());
        }
        assert_eq!(s.begin(a.revision, 180., 180.), 0); // native answer
        assert_eq!(s.begin(a.revision, 315., 70.), 0); // half-open right edge
        assert_eq!(s.begin(0, 180., 84.), 0);
        let press = s.begin(a.revision, 45., 84.);
        assert_ne!(press, 0);
        assert_eq!(s.begin(a.revision, 180., 84.), 0);
        assert!(s.adopt(a.revision).is_none());
        assert!(s.adopt(b.revision).is_none());
        let mut shown = b.revision;
        for _ in 0..120 {
            shown = s.toggle().unwrap().revision;
            assert!(s.adopt(shown).is_none());
        }
        let tap = s.finish_tap(press, shown, 180., 84., 100, true).unwrap();
        assert_eq!(tap.taps, 1);
        assert!(!tap.animating);
        assert!(s.finish_tap(press, shown, 180., 84., 101, true).is_none());
        assert!(s.adopt(tap.revision).is_none());
        assert_eq!(s.begin(a.revision, 180., 84.), 0);
        let missed = s.begin(tap.revision, 180., 84.);
        assert!(
            s.finish_tap(missed, tap.revision, 180., 180., 102, true)
                .is_none()
        );
    }

    #[test]
    fn scope_and_viewport_changes_invalidate_operations_immediately() {
        let (s, a) = ready();
        let op = s.begin(a.revision, 180., 84.);
        let preview = s.drag(op, 225.).unwrap();
        assert!(s.reset().is_none());
        assert_eq!(s.begin(a.revision, 180., 84.), 0);
        assert!(s.end_drag(op, 225.).is_none());
        let next = s.adopt(preview.revision).unwrap();
        assert_ne!(a.scope, next.scope);
        assert_eq!(next.angle, 0);
        assert!(s.adopt(next.revision).is_none());
        assert!(s.adjust(a.scope, 1).is_none());
        assert!(s.activate(a.scope, 0, false).is_none());
        let press = s.begin(next.revision, 180., 84.);
        assert!(s.resize(0., 0., 2.).is_none());
        assert!(s.resize(360., 240., 2.).is_none());
        assert!(s.end_drag(press, 220.).is_none());
        let press = s.begin(next.revision, 180., 84.);
        let scaled = s.resize(360., 240., 3.).unwrap();
        assert_eq!(scaled.scope, next.scope);
        assert!(
            s.finish_tap(press, scaled.revision, 180., 84., 0, false)
                .is_none()
        );
        assert!(s.adopt(scaled.revision).is_none());
    }

    #[test]
    fn release_or_cancel_wins_over_every_pending_preview() {
        // Four moves and a release, each at either stop, with or without an
        // intervening UI commit. Exercise the real screen handle, including A-B-A.
        for mut bits in 0..1024 {
            let (s, a) = ready();
            let op = s.begin(a.revision, 180., 84.);
            let mut pending = None;
            let mut visible = 0;
            for step in 0..5 {
                if bits & 1 != 0
                    && let Some(id) = pending.take()
                    && let Some(frame) = s.adopt(id)
                {
                    visible = frame.angle;
                    pending = Some(frame.revision);
                }
                let stop = (bits >> 1) & 1;
                let x = 180. + f64::from(stop) * 22.5;
                bits >>= 2;
                let result = if step == 4 {
                    s.end_drag(op, x)
                } else {
                    s.drag(op, x)
                };
                if let Some(frame) = result {
                    assert!(pending.is_none());
                    visible = frame.angle;
                    pending = Some(frame.revision);
                }
                if step == 4 {
                    while let Some(id) = pending.take() {
                        if let Some(frame) = s.adopt(id) {
                            visible = frame.angle;
                            pending = Some(frame.revision);
                        }
                    }
                    assert_eq!(visible, stop);
                    assert!(s.end_drag(op, 300.).is_none());
                    assert!(s.cancel(op).is_none());
                }
            }
        }
        let (s, a) = ready();
        let op = s.begin(a.revision, 180., 84.);
        let preview = s.drag(op, 225.).unwrap();
        assert!(s.cancel(op).is_none());
        assert_eq!(s.adopt(preview.revision).unwrap().angle, 0);
    }

    #[test]
    fn stop_boundaries_are_stable_and_accessible() {
        let (s, a) = ready();
        let op = s.begin(a.revision, 180., 84.);
        let boundary = 191.25_f64;
        assert!(s.drag(op, boundary.next_down()).is_none());
        let one = s.drag(op, boundary).unwrap();
        assert_eq!(one.angle, 1);
        assert!(s.adopt(one.revision).is_none());
        assert!(s.drag(op, boundary.next_up()).is_none());
        assert!(s.end_drag(op, boundary).is_none());
        for step in 2..=STOPS {
            let frame = s.adjust(a.scope, 1).unwrap();
            assert_eq!(frame.angle, step % STOPS);
            assert!(s.adopt(frame.revision).is_none());
        }
        assert_eq!(s.adjust(a.scope, -1).unwrap().angle, STOPS - 1);
    }

    #[test]
    fn retargeting_is_independent_of_skipped_display_ticks() {
        for at in [180, 319, 320, 400] {
            let sample = |skip: bool| {
                let (s, a) = ready();
                let first = s.activate(a.scope, 0, false).unwrap();
                assert!(s.adopt(first.revision).is_none());
                if !skip {
                    let updated = s.tick(at, false).unwrap();
                    assert!(s.adopt(updated.revision).is_none());
                }
                let retargeted = s.activate(a.scope, at, false).unwrap();
                assert!(s.adopt(retargeted.revision).is_none());
                s.tick(at + 80, false).unwrap().triangles
            };
            assert_eq!(sample(true), sample(false));
        }
    }

    #[test]
    fn animation_uses_external_time_and_stops_without_idle_frames() {
        let (s, a) = ready();
        let start = s.activate(a.scope, 10, false).unwrap();
        assert!(start.animating && s.adopt(start.revision).is_none());
        let mid = s.tick(170, false).unwrap();
        assert_ne!(mid.triangles, start.triangles);
        assert!(s.adopt(mid.revision).is_none());
        assert!(s.tick(100, false).is_none());
        let overlap = s.activate(a.scope, 170, false).unwrap();
        assert_eq!(overlap.triangles, mid.triangles);
        assert!(s.adopt(overlap.revision).is_none());
        let last = s.tick(170 + SPIN_MS, false).unwrap();
        assert!(!last.animating);
        assert_eq!((last.angle, last.taps), (2, 2));
        assert!(s.adopt(last.revision).is_none());
        assert!(s.tick(1000, false).is_none());
        let start = s.activate(a.scope, 1100, false).unwrap();
        assert!(s.tick(1110, true).is_none());
        let reduced = s.adopt(start.revision).unwrap();
        assert!(!reduced.animating);
        assert!(s.adopt(reduced.revision).is_none());
        let next = s.activate(a.scope, 1150, false).unwrap();
        assert!(s.stop().is_none());
        assert!(!s.adopt(next.revision).unwrap().animating);
    }
}
