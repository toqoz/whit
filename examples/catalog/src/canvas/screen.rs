//! A screen-local handle. No catalog, network or database lock on the input path.
use super::{CanvasTriangle, prism};
use std::f64::consts::TAU;
use std::sync::{Arc, Mutex};
use whit_canvas::{CanvasFrame, CanvasLayer, Capture, Presenter, Scene, Viewport};

const STOPS: i32 = 12;
const SPIN_MS: i64 = 320;

#[derive(Debug, uniffi::Record)]
pub struct PrismFrame {
    pub canvas: CanvasFrame,
    pub front: bool,
    pub taps: i32,
    pub angle: i32,
    pub animating: bool,
    pub triangles: Vec<CanvasTriangle>,
}

// Only the visible pose, not the angle a turn will reach, anchors a new drag.
#[derive(Clone, Copy, PartialEq)]
struct Pose {
    front: bool,
    taps: i32,
    angle: i32,
    position: f64,
    animating: bool,
}

fn layers(v: Viewport, front: bool) -> Option<Scene> {
    let background = CanvasLayer::paint(v.rect(0., 0., 1., 1.)?, 0xff10_2638);
    let stripe = CanvasLayer::paint(v.rect(0., 0.30, 1., 0.40)?, 0xffff_cf65);
    let panel = CanvasLayer::slot("panel", v.rect(0.125, 0.1, 0.875, 0.9)?);
    let answer = CanvasLayer::slot("answer", v.rect(1. / 6., 0.65, 5. / 6., 0.9)?);
    let layers = if front {
        [background, panel, stripe, answer]
    } else {
        [background, stripe, panel, answer]
    };
    Some(Scene::new(layers, ["panel", "answer"]).expect("distinct prism slots"))
}

fn select(press: Capture<Pose>, x: f64) -> i32 {
    let start = press.key.position;
    let stop = start.floor() as i32;
    let step = press.rect.width / f64::from(STOPS);
    // Test the boundaries in stage coordinates. Ties go to the higher stop.
    let count = (-STOPS..=STOPS)
        .take_while(|&n| x >= press.x + (f64::from(stop + n) + 0.5 - start) * step)
        .count() as i32;
    (stop + (count - STOPS).min(STOPS)).rem_euclid(STOPS)
}

struct Spin {
    start: i64,
    from: f64,
    position: f64,
}

#[derive(Default)]
struct Session {
    presenter: Presenter<Pose>,
    behind: bool,
    taps: i32,
    angle: i32,
    preview: Option<i32>,
    spin: Option<Spin>,
}

impl Session {
    fn offer(&mut self) -> Option<PrismFrame> {
        let angle = self.preview.unwrap_or(self.angle);
        let key = Pose {
            front: !self.behind,
            taps: self.taps,
            angle,
            position: self
                .spin
                .as_ref()
                .map_or(f64::from(angle), |spin| spin.position),
            animating: self.spin.is_some(),
        };
        let canvas = self.presenter.offer(key, |v| layers(v, key.front))?;
        let panel = canvas
            .layers
            .iter()
            .find_map(|l| match l {
                CanvasLayer::Slot { id, rect } if id == "panel" => Some(rect),
                _ => None,
            })
            .expect("prism panel");
        let triangles = prism::project(
            key.position * TAU / f64::from(STOPS),
            panel.width / panel.height,
        );
        Some(PrismFrame {
            canvas,
            front: key.front,
            taps: key.taps,
            angle,
            animating: key.animating,
            triangles,
        })
    }

    fn stop(&mut self) {
        self.presenter.cancel();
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
pub struct PrismScreen(Mutex<Session>);

#[uniffi::export]
impl PrismScreen {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn resize(&self, width: f64, height: f64, pixels_per_unit: f64) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        let scope = s.presenter.scope();
        if s.presenter
            .configure(scope, Viewport::new(width, height, pixels_per_unit))
        {
            s.stop();
        }
        s.offer()
    }

    pub fn adopt(&self, revision: i64) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        if !s.presenter.adopt(revision) {
            return None;
        }
        s.offer()
    }

    pub fn discard(&self, revision: i64) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        if !s.presenter.discard(revision) {
            return None;
        }
        if !s.presenter.captured() {
            s.preview = None;
        }
        s.offer()
    }

    pub fn reconnect(&self) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        s.stop();
        s.presenter.reconnect();
        s.offer()
    }

    pub fn toggle(&self) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        s.behind = !s.behind;
        s.offer()
    }

    pub fn reset(&self) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        s.stop();
        let scope = s.presenter.scope() + 1;
        let v = s.presenter.viewport();
        s.presenter.configure(scope, v);
        s.taps = 0;
        s.angle = 0;
        s.behind = false;
        s.offer()
    }

    pub fn begin(&self, revision: i64, x: f64, y: f64) -> i64 {
        self.0
            .lock()
            .unwrap()
            .presenter
            .begin(revision, "panel", x, y)
            .map_or(0, |c| c.operation)
    }

    pub fn drag(&self, operation: i64, x: f64) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        let press = s.presenter.capture(operation).filter(|_| x.is_finite())?;
        s.spin = None;
        s.preview = Some(select(press, x));
        s.offer()
    }

    pub fn end_drag(&self, operation: i64, x: f64) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        let press = s.presenter.end(operation)?;
        s.stop();
        if x.is_finite() {
            s.angle = select(press, x);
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
    ) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        s.presenter.end(operation)?;
        if s.preview.take().is_none() && s.presenter.hit(revision, x, y) == Some("panel") {
            s.rotate(now_ms, reduce_motion);
        }
        s.offer()
    }

    pub fn cancel(&self, operation: i64) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        s.presenter.end(operation)?;
        s.preview = None;
        s.offer()
    }

    pub fn activate(&self, scope: i64, now_ms: i64, reduce_motion: bool) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        if s.presenter.scope() != scope
            || s.presenter.captured()
            || s.presenter.viewport().is_none()
        {
            return None;
        }
        s.rotate(now_ms, reduce_motion);
        s.offer()
    }

    pub fn adjust(&self, scope: i64, delta: i32) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        if s.presenter.scope() != scope
            || s.presenter.captured()
            || s.presenter.viewport().is_none()
        {
            return None;
        }
        s.spin = None;
        s.angle = (s.angle + delta.signum()).rem_euclid(STOPS);
        s.offer()
    }

    pub fn tick(&self, now_ms: i64, reduce_motion: bool) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        // While a finger is down, keep the captured pose as the drag origin.
        if !s.presenter.captured() {
            s.sample(now_ms, reduce_motion);
        }
        s.offer()
    }

    pub fn stop(&self) -> Option<PrismFrame> {
        let mut s = self.0.lock().unwrap();
        s.stop();
        s.offer()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> (Arc<PrismScreen>, PrismFrame) {
        let screen = PrismScreen::new();
        let frame = screen.resize(360., 240., 2.).unwrap();
        assert!(screen.adopt(frame.canvas.revision).is_none());
        (screen, frame)
    }

    #[test]
    fn hit_uses_the_visible_layout_not_the_latest_model() {
        let (s, a) = ready();
        let b = s.toggle().unwrap();
        for _ in 0..100 {
            assert!(s.toggle().is_none());
        }
        assert_eq!(s.begin(a.canvas.revision, 180., 180.), 0); // native answer
        assert_eq!(s.begin(a.canvas.revision, 315., 70.), 0); // half-open right edge
        assert_eq!(s.begin(0, 180., 84.), 0);
        let press = s.begin(a.canvas.revision, 45., 84.);
        assert_ne!(press, 0);
        assert_eq!(s.begin(a.canvas.revision, 180., 84.), 0);
        assert!(s.adopt(a.canvas.revision).is_none());
        assert!(s.adopt(b.canvas.revision).is_none());
        let mut shown = b.canvas.revision;
        for _ in 0..120 {
            shown = s.toggle().unwrap().canvas.revision;
            assert!(s.adopt(shown).is_none());
        }
        let tap = s.finish_tap(press, shown, 180., 84., 100, true).unwrap();
        assert_eq!(tap.taps, 1);
        assert!(!tap.animating);
        assert!(s.finish_tap(press, shown, 180., 84., 101, true).is_none());
        assert!(s.adopt(tap.canvas.revision).is_none());
        assert_eq!(s.begin(a.canvas.revision, 180., 84.), 0);
        let missed = s.begin(tap.canvas.revision, 180., 84.);
        assert!(
            s.finish_tap(missed, tap.canvas.revision, 180., 180., 102, true)
                .is_none()
        );
    }

    #[test]
    fn scope_and_viewport_changes_invalidate_operations_immediately() {
        let (s, a) = ready();
        let op = s.begin(a.canvas.revision, 180., 84.);
        let preview = s.drag(op, 225.).unwrap();
        assert!(s.reset().is_none());
        assert_eq!(s.begin(a.canvas.revision, 180., 84.), 0);
        assert!(s.end_drag(op, 225.).is_none());
        let next = s.adopt(preview.canvas.revision).unwrap();
        assert_ne!(a.canvas.scope, next.canvas.scope);
        assert_eq!(next.angle, 0);
        assert!(s.adopt(next.canvas.revision).is_none());
        assert!(s.adjust(a.canvas.scope, 1).is_none());
        assert!(s.activate(a.canvas.scope, 0, false).is_none());
        let press = s.begin(next.canvas.revision, 180., 84.);
        assert!(s.resize(0., 0., 2.).is_none());
        let resumed = s.resize(360., 240., 2.).unwrap();
        assert!(s.adopt(resumed.canvas.revision).is_none());
        assert!(s.end_drag(press, 220.).is_none());
        let press = s.begin(resumed.canvas.revision, 180., 84.);
        let scaled = s.resize(360., 240., 3.).unwrap();
        assert_eq!(scaled.canvas.scope, next.canvas.scope);
        assert!(
            s.finish_tap(press, scaled.canvas.revision, 180., 84., 0, false)
                .is_none()
        );
        assert!(s.adopt(scaled.canvas.revision).is_none());
    }

    #[test]
    fn release_or_cancel_wins_over_every_pending_preview() {
        // Four moves and a release, each at either stop, with or without an
        // intervening UI commit. Exercise the real screen handle, including A-B-A.
        for mut bits in 0..1024 {
            let (s, a) = ready();
            let op = s.begin(a.canvas.revision, 180., 84.);
            let mut pending = None;
            let mut visible = 0;
            for step in 0..5 {
                if bits & 1 != 0
                    && let Some(id) = pending.take()
                    && let Some(frame) = s.adopt(id)
                {
                    visible = frame.angle;
                    pending = Some(frame.canvas.revision);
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
                    pending = Some(frame.canvas.revision);
                }
                if step == 4 {
                    while let Some(id) = pending.take() {
                        if let Some(frame) = s.adopt(id) {
                            visible = frame.angle;
                            pending = Some(frame.canvas.revision);
                        }
                    }
                    assert_eq!(visible, stop);
                    assert!(s.end_drag(op, 300.).is_none());
                    assert!(s.cancel(op).is_none());
                }
            }
        }
        let (s, a) = ready();
        let op = s.begin(a.canvas.revision, 180., 84.);
        let preview = s.drag(op, 225.).unwrap();
        assert!(s.cancel(op).is_none());
        assert_eq!(s.adopt(preview.canvas.revision).unwrap().angle, 0);
    }

    #[test]
    fn hold_and_drag_during_a_turn_uses_the_visible_pose() {
        for dx in [-9., 9.] {
            let (s, a) = ready();
            let turn = s.activate(a.canvas.scope, 0, false).unwrap();
            assert!(s.adopt(turn.canvas.revision).is_none());
            let shown = s.tick(40, false).unwrap();
            assert!(s.adopt(shown.canvas.revision).is_none());
            let op = s.begin(shown.canvas.revision, 180., 84.);
            assert_ne!(op, 0);
            assert!(s.tick(320, false).is_none());
            let drag = s.drag(op, 180. + dx).unwrap();
            assert_eq!(drag.angle, 0);
            assert!(!drag.animating);
            assert_eq!(drag.triangles, a.triangles);
            assert!(s.adopt(drag.canvas.revision).is_none());
            assert_eq!(s.cancel(op).unwrap().angle, 1);
        }
    }

    #[test]
    fn stop_boundaries_are_stable_and_accessible() {
        let (s, a) = ready();
        let op = s.begin(a.canvas.revision, 180., 84.);
        let boundary = 191.25_f64;
        assert!(s.drag(op, boundary.next_down()).is_none());
        let one = s.drag(op, boundary).unwrap();
        assert_eq!(one.angle, 1);
        assert!(s.adopt(one.canvas.revision).is_none());
        assert!(s.drag(op, boundary.next_up()).is_none());
        assert!(s.end_drag(op, boundary).is_none());
        for step in 2..=STOPS {
            let frame = s.adjust(a.canvas.scope, 1).unwrap();
            assert_eq!(frame.angle, step % STOPS);
            assert!(s.adopt(frame.canvas.revision).is_none());
        }
        assert_eq!(s.adjust(a.canvas.scope, -1).unwrap().angle, STOPS - 1);
    }

    #[test]
    fn retargeting_is_independent_of_skipped_display_ticks() {
        for at in [180, 319, 320, 400] {
            let sample = |skip: bool| {
                let (s, a) = ready();
                let first = s.activate(a.canvas.scope, 0, false).unwrap();
                assert!(s.adopt(first.canvas.revision).is_none());
                if !skip {
                    let updated = s.tick(at, false).unwrap();
                    assert!(s.adopt(updated.canvas.revision).is_none());
                }
                let retargeted = s.activate(a.canvas.scope, at, false).unwrap();
                assert!(s.adopt(retargeted.canvas.revision).is_none());
                s.tick(at + 80, false).unwrap().triangles
            };
            assert_eq!(sample(true), sample(false));
        }
    }

    #[test]
    fn animation_uses_external_time_and_stops_without_idle_frames() {
        let (s, a) = ready();
        let start = s.activate(a.canvas.scope, 10, false).unwrap();
        assert!(start.animating && s.adopt(start.canvas.revision).is_none());
        let mid = s.tick(170, false).unwrap();
        assert_ne!(mid.triangles, start.triangles);
        assert!(s.adopt(mid.canvas.revision).is_none());
        assert!(s.tick(100, false).is_none());
        let overlap = s.activate(a.canvas.scope, 170, false).unwrap();
        assert_eq!(overlap.triangles, mid.triangles);
        assert!(s.adopt(overlap.canvas.revision).is_none());
        let last = s.tick(170 + SPIN_MS, false).unwrap();
        assert!(!last.animating);
        assert_eq!((last.angle, last.taps), (2, 2));
        assert!(s.adopt(last.canvas.revision).is_none());
        assert!(s.tick(1000, false).is_none());
        let start = s.activate(a.canvas.scope, 1100, false).unwrap();
        assert!(s.tick(1110, true).is_none());
        let reduced = s.adopt(start.canvas.revision).unwrap();
        assert!(!reduced.animating);
        assert!(s.adopt(reduced.canvas.revision).is_none());
        let next = s.activate(a.canvas.scope, 1150, false).unwrap();
        assert!(s.stop().is_none());
        assert!(!s.adopt(next.canvas.revision).unwrap().animating);
    }
}
