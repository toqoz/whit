//! Drive the same presentation and input methods the native hosts use.
use whit_catalog::canvas::PrismScreen;

const X: f64 = 180.;
const Y: f64 = 84.;
const STEP: f64 = 22.5; // A 270-point panel with twelve stops.

#[test]
fn final_input_wins_under_every_delivery_schedule() {
    // Five decisions (wait, adopt or discard), four binary moves and three
    // endings. Keep the trace in the assertion so a failure can be replayed.
    for schedule in 0..3_u32.pow(5) {
        let decisions = std::array::from_fn(|i| schedule / 3_u32.pow(i as u32) % 3);
        for moves in 0..16 {
            for release in [Some(0), Some(1), None] {
                replay(decisions, moves, release);
            }
        }
    }
}

fn replay(decisions: [u32; 5], moves: u8, release: Option<i32>) {
    let trace = (decisions, moves, release);
    let screen = PrismScreen::new();
    let mut shown = screen.resize(360., 240., 2.).unwrap();
    assert!(screen.adopt(shown.canvas.revision).is_none());
    let mut pending = screen.toggle();
    assert!(pending.is_some(), "{trace:?}");
    // A pending reorder must not evict the panel that is still on screen.
    let op = screen.begin(shown.canvas.revision, X, Y);
    assert_ne!(op, 0, "{trace:?}");

    for (i, decision) in decisions.into_iter().enumerate() {
        if decision != 0
            && let Some(candidate) = pending.take()
        {
            let id = candidate.canvas.revision;
            pending = if decision == 1 {
                shown = candidate;
                screen.adopt(id)
            } else {
                screen.discard(id)
            };
            assert!(screen.adopt(id).is_none(), "{trace:?}");
            assert!(screen.discard(id).is_none(), "{trace:?}");
        }
        let id = shown.canvas.revision;
        let next = if i < 4 {
            screen.drag(op, id, X + STEP * f64::from((moves >> i) & 1))
        } else if let Some(stop) = release {
            screen.end_drag(op, id, X + STEP * f64::from(stop))
        } else {
            screen.cancel(op)
        };
        if let Some(frame) = next {
            assert!(pending.replace(frame).is_none(), "{trace:?}");
        }
    }
    // After lift, at most the in-flight candidate and a correction remain.
    for _ in 0..2 {
        let Some(frame) = pending.take() else { break };
        shown = frame;
        pending = screen.adopt(shown.canvas.revision);
    }
    assert!(pending.is_none(), "{trace:?}");
    let expected = release.unwrap_or(0);
    assert_eq!((shown.angle, shown.front), (expected, false), "{trace:?}");
    assert!(
        screen
            .end_drag(op, shown.canvas.revision, X + 2. * STEP)
            .is_none(),
        "{trace:?}"
    );
    assert!(screen.cancel(op).is_none(), "{trace:?}");
    // Rebuilding from committed state catches a preview left on screen.
    assert_eq!(screen.reconnect().unwrap().angle, expected, "{trace:?}");
}

#[test]
fn invalidated_input_cannot_end_the_next_gesture() {
    for reset in [false, true] {
        let s = PrismScreen::new();
        let first = s.resize(360., 240., 2.).unwrap().canvas;
        assert!(s.adopt(first.revision).is_none());
        let turn = s.activate(first.scope, 0, false).unwrap();
        assert!(s.tick(400, false).is_none()); // Skip the whole turn while awaiting adoption.
        let settled = s.adopt(turn.canvas.revision).unwrap();
        assert!(!settled.animating);
        assert!(s.adopt(settled.canvas.revision).is_none());
        let old = s.begin(settled.canvas.revision, X, Y);
        let preview = s
            .drag(old, settled.canvas.revision, X + STEP)
            .unwrap()
            .canvas;
        let fresh = if reset {
            assert!(s.reset().is_none());
            s.discard(preview.revision).unwrap()
        } else {
            s.reconnect().unwrap()
        };
        let id = fresh.canvas.revision;
        assert_eq!(fresh.angle, if reset { 0 } else { 1 });
        assert_eq!(first.scope != fresh.canvas.scope, reset);
        assert!(s.adopt(preview.revision).is_none());
        assert!(s.adopt(id).is_none());
        let current = s.begin(id, X, Y);
        assert_ne!(current, 0);
        assert!(s.end_drag(old, id, X + 2. * STEP).is_none());
        assert!(s.cancel(old).is_none());
        assert_eq!(
            s.end_drag(current, id, X + STEP).unwrap().angle,
            fresh.angle + 1
        );
    }
}

#[test]
fn a_turn_mounted_after_touch_down_becomes_the_drag_origin() {
    // If the move was coalesced, the lift must establish the same origin.
    for move_first in [false, true] {
        let s = PrismScreen::new();
        let first = s.resize(360., 240., 2.).unwrap().canvas;
        assert!(s.adopt(first.revision).is_none());
        let turn = s.activate(first.scope, 0, false).unwrap();
        assert!(s.adopt(turn.canvas.revision).is_none());
        let shown = s.tick(40, false).unwrap();
        assert!(s.adopt(shown.canvas.revision).is_none());
        let last = s.tick(320, false).unwrap();
        let op = s.begin(shown.canvas.revision, X, Y);
        assert_ne!(op, 0);
        let revision = last.canvas.revision;
        assert!(s.adopt(revision).is_none());
        if move_first {
            assert!(s.drag(op, revision, X + 9.).is_none());
        }
        assert!(s.end_drag(op, revision, X + 9.).is_none());
        let committed = s.reconnect().unwrap();
        assert_eq!(committed.angle, 1);
        assert_eq!(committed.triangles, last.triangles);
    }
}
