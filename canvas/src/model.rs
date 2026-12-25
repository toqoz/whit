//! The real Presenter under every order of application changes, host replies,
//! reconfiguration, reconnection and one captured pointer.
//!
//! The reference is what the host did, not what the Presenter stores: the
//! frames it was handed, the ones it adopted, and the configuration it
//! reported. Each expected result comes from the README.
use crate::{CanvasFrame, CanvasLayer, CanvasRect, Model, Presenter, Scene, Viewport};
use Action::*;
use Knob::*;

macro_rules! check {
    ($name:literal, $holds:expr, $path:expr) => {
        assert!($holds, "{} failed after {:?}", $name, $path)
    };
}

/// The one slot of the screen: at one of two places, or absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Knob {
    At(u8),
    Hidden,
}

impl Knob {
    fn rect(self) -> Option<CanvasRect> {
        let At(place) = self else { return None };
        let left = f64::from(place) * 20.;
        Some(CanvasRect {
            left,
            top: 0.,
            right: left + 10.,
            bottom: 10.,
        })
    }

    /// The slot as the frame must carry it.
    fn layers(self) -> Vec<CanvasLayer> {
        self.rect()
            .map(|rect| CanvasLayer::slot("knob", rect))
            .into_iter()
            .collect()
    }
}

#[derive(Clone)]
struct App {
    knob: Knob,
    /// Where the knob goes when its provisional change is abandoned.
    undo: Option<Knob>,
    cancelled: bool,
    stopped: bool,
}

impl App {
    fn revert(&mut self) {
        if let Some(knob) = self.undo.take() {
            self.knob = knob;
        }
    }
}

impl Model for App {
    type Key = Knob;
    type Frame = CanvasFrame;

    fn key(&self) -> Knob {
        self.knob
    }
    fn scene(key: Knob, _: Viewport) -> Option<Scene> {
        let order = key.rect().map(|_| "knob");
        Scene::new(key.layers(), order).ok()
    }
    fn frame(_: Knob, canvas: CanvasFrame) -> CanvasFrame {
        canvas
    }
    fn cancel(&mut self) {
        self.cancelled = true;
        self.revert();
    }
    fn stop(&mut self) {
        self.stopped = true;
        self.revert();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// The application changes the knob and offers.
    Move(Knob),
    Adopt,
    Discard,
    /// A second reply for a frame the host already decided or lost.
    Late {
        adopt: bool,
    },
    /// A new visit: the other scope.
    Reset,
    /// Another size, or the first one.
    Resize,
    /// The stage leaves the screen: no viewport.
    Detach,
    /// The host reports the scope and viewport it already reported.
    Repeat,
    Reconnect,
    Press {
        candidate: bool,
    },
    Release,
    /// The application abandons the pointer's operation, which moves the knob.
    Cancel(Knob),
    /// The application ends all transient work, which moves the knob.
    Stop(Knob),
    /// `end` and `cancel` with an operation that is not the held one.
    Foreign,
}

/// A frame in the host's hands. It stops being current when the scope or
/// the viewport changes before the host decides.
#[derive(Clone, Copy)]
struct Candidate {
    revision: i64,
    knob: Knob,
    current: bool,
}

#[derive(Clone, Copy)]
struct Held {
    operation: i64,
    revision: i64,
}

#[derive(Clone)]
struct Sim {
    presenter: Presenter<App>,
    knob: Knob,
    scope: i64,
    /// None without a viewport.
    wide: Option<bool>,
    candidate: Option<Candidate>,
    /// The frame the host adopted under the current scope and viewport.
    shown: Option<(i64, Knob)>,
    /// The last frame the host decided or lost.
    late: Option<i64>,
    /// The last adopted frame that another one replaced.
    replaced: Option<i64>,
    press: Option<Held>,
    newest: i64,
    path: Vec<Action>,
}

/// Revisions and operations only grow, so the key keeps their roles.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    knob: Knob,
    scope: i64,
    wide: Option<bool>,
    candidate: Option<(Knob, bool)>,
    shown: Option<Knob>,
    /// Whether a late reply is possible, and whether it names the shown frame.
    late: Option<bool>,
    replaced: bool,
    /// Whether the pointer went down on the candidate.
    press: Option<bool>,
}

impl Sim {
    fn new() -> Self {
        let app = App {
            knob: At(0),
            undo: None,
            cancelled: false,
            stopped: false,
        };
        Self {
            presenter: Presenter::new(app),
            knob: At(0),
            scope: 0,
            wide: None,
            candidate: None,
            shown: None,
            late: None,
            replaced: None,
            press: None,
            newest: 0,
            path: Vec::new(),
        }
    }

    fn key(&self) -> Key {
        Key {
            knob: self.knob,
            scope: self.scope,
            wide: self.wide,
            candidate: self.candidate.map(|c| (c.knob, c.current)),
            shown: self.shown.map(|s| s.1),
            late: self
                .late
                .map(|late| self.shown.is_some_and(|s| s.0 == late)),
            replaced: self.replaced.is_some(),
            press: self
                .press
                .map(|p| self.candidate.is_some_and(|c| c.revision == p.revision)),
        }
    }

    fn viewport(&self) -> Option<Viewport> {
        Viewport::new(if self.wide? { 321. } else { 320. }, 240., 3.)
    }

    /// What input sees of one revision: the slot under each of the two places.
    fn hits(&self, revision: i64) -> [bool; 2] {
        [0, 1].map(|place| {
            let x = f64::from(place) * 20. + 1.;
            self.presenter.hit(revision, x, 1.) == Some("knob")
        })
    }

    /// Everything a host can observe without changing anything.
    fn observed(&self) -> (Vec<[bool; 2]>, [bool; 3]) {
        let revisions = [
            self.candidate.map(|c| c.revision),
            self.shown.map(|s| s.0),
            self.late,
            self.replaced,
        ];
        let hits = revisions.into_iter().flatten().map(|r| self.hits(r));
        let app = &self.presenter.model;
        let input = [self.presenter.captured(), app.cancelled, app.stopped];
        (hits.collect(), input)
    }

    /// The scope or the viewport changed: nothing mounted is valid any more.
    fn invalidate(&mut self) {
        if let Some((revision, _)) = self.shown.take() {
            self.late = Some(revision);
        }
        if let Some(candidate) = &mut self.candidate {
            candidate.current = false;
        }
        self.press = None;
    }

    fn apply(&self, action: Action) -> Self {
        let mut s = self.clone();
        s.path.push(action);
        s.presenter.model.cancelled = false;
        s.presenter.model.stopped = false;
        let before = s.observed();
        let pressed = s.press.is_some();
        let mut stops = false;
        let reply = match action {
            Move(knob) => {
                s.knob = knob;
                s.presenter.model.knob = knob;
                s.presenter.offer()
            }
            Adopt | Discard => {
                let candidate = s.candidate.take().unwrap();
                s.late = Some(candidate.revision);
                if action == Adopt {
                    if candidate.current {
                        s.replaced = s.shown.map(|shown| shown.0).or(s.replaced);
                        s.shown = Some((candidate.revision, candidate.knob));
                        if candidate.knob == Hidden {
                            s.press = None;
                        }
                    }
                    s.presenter.adopt(candidate.revision)
                } else {
                    s.press = s.press.filter(|p| p.revision != candidate.revision);
                    s.presenter.discard(candidate.revision)
                }
            }
            Late { adopt: true } => s.presenter.adopt(s.late.unwrap()),
            Late { adopt: false } => s.presenter.discard(s.late.unwrap()),
            Reset | Resize | Detach => {
                match action {
                    Reset => s.scope = 1 - s.scope,
                    Resize => s.wide = Some(!s.wide.unwrap_or(true)),
                    _ => s.wide = None,
                }
                s.invalidate();
                stops = true;
                s.presenter.configure(s.scope, s.viewport())
            }
            Repeat => s.presenter.configure(s.scope, s.viewport()),
            Reconnect => {
                s.invalidate();
                if let Some(candidate) = s.candidate.take() {
                    s.late = Some(candidate.revision);
                }
                stops = true;
                s.presenter.reconnect()
            }
            Press { candidate } => {
                let (revision, knob) = if candidate {
                    let c = s.candidate.unwrap();
                    (c.revision, c.knob)
                } else {
                    s.shown.unwrap()
                };
                let x = knob.rect().unwrap().left + 1.;
                let capture = s.presenter.begin(revision, "knob", x, 1.);
                check!("CaptureLifetime", capture.is_some(), s.path);
                let operation = capture.unwrap().operation;
                check!(
                    "CaptureLifetime",
                    s.presenter.begin(revision, "knob", x, 1.).is_none(),
                    s.path
                );
                s.press = Some(Held {
                    operation,
                    revision,
                });
                return s;
            }
            Release => {
                let press = s.press.take().unwrap();
                let ended = s.presenter.end(press.operation).is_some();
                check!("CaptureLifetime", ended, s.path);
                check!("CaptureLifetime", !s.presenter.captured(), s.path);
                return s;
            }
            Cancel(knob) => {
                s.knob = knob;
                s.presenter.model.undo = Some(knob);
                s.presenter.cancel(s.press.take().unwrap().operation)
            }
            Stop(knob) => {
                s.knob = knob;
                s.presenter.model.undo = Some(knob);
                s.press = None;
                stops = true;
                s.presenter.stop()
            }
            Foreign => {
                // Revisions and operations share one sequence, so a revision
                // never names an operation.
                let other = s.press.map_or(0, |p| p.revision);
                let ended = s.presenter.end(other).is_some();
                let reply = s.presenter.cancel(other);
                check!(
                    "CaptureLifetime",
                    !ended && reply.is_none() && s.observed() == before,
                    s.path
                );
                return s;
            }
        };

        // "A change of scope or viewport stops input", so the same ones
        // again change nothing.
        if action == Repeat {
            check!(
                "SameConfigIgnored",
                reply.is_none() && s.observed() == before,
                s.path
            );
            return s;
        }

        // "The delivery state machine ignores late replies."
        if matches!(action, Late { .. }) {
            check!(
                "LateIgnored",
                reply.is_none() && s.observed() == before,
                s.path
            );
            return s;
        }

        // "An unchanged key or an outstanding candidate skips scene
        // construction." A decision returns "any required correction
        // immediately", and so does a new scope, viewport or connection.
        let changed = s.shown.map(|shown| shown.1) != Some(s.knob);
        if let Some(frame) = &reply {
            check!("OneCandidate", s.candidate.is_none(), s.path);
            check!("UnchangedSkips", changed && s.wide.is_some(), s.path);
            check!(
                "FrameIsCurrent",
                frame.scope == s.scope
                    && frame.revision > s.newest
                    && frame.layers == s.knob.layers(),
                s.path
            );
            s.newest = frame.revision;
            s.candidate = Some(Candidate {
                revision: frame.revision,
                knob: s.knob,
                current: true,
            });
        } else {
            let due = changed && s.wide.is_some() && s.candidate.is_none();
            check!("CorrectionImmediate", !due, s.path);
        }

        // Input uses the layout of the frame the host adopted, and of a
        // candidate it still holds, until the scope or the viewport changes.
        // Without a viewport nothing is hit, whatever layout remains, and the
        // next viewport drops it again. So these checks tell something only
        // with one.
        let mounted = |knob: Knob| [knob == At(0), knob == At(1)];
        if let Some((revision, knob)) = s.shown {
            check!("AdoptedIsHit", s.hits(revision) == mounted(knob), s.path);
        }
        match s.candidate {
            Some(c) if c.current => {
                check!(
                    "AdoptedIsHit",
                    s.hits(c.revision) == mounted(c.knob),
                    s.path
                );
            }
            Some(c) => check!("StaleNotHit", s.hits(c.revision) == [false; 2], s.path),
            None => {}
        }
        if let Some(late) = s.late.filter(|late| s.shown.is_none_or(|s| s.0 != *late)) {
            check!("StaleNotHit", s.hits(late) == [false; 2], s.path);
        }
        if let Some(replaced) = s.replaced {
            check!("StaleNotHit", s.hits(replaced) == [false; 2], s.path);
        }

        // "A change of scope or viewport stops input. Adopting a scene
        // without the captured slot cancels its operation." Discarding the
        // frame a pointer went down on cancels it as well, and so does the
        // application itself.
        let app = &s.presenter.model;
        let lost = pressed && s.press.is_none();
        check!(
            "CaptureLifetime",
            s.presenter.captured() == s.press.is_some()
                && app.stopped == stops
                && (stops || app.cancelled == lost),
            s.path
        );

        s
    }

    fn steps(&self) -> Vec<(Action, Self)> {
        let mut actions = vec![Reset, Resize, Repeat, Reconnect, Foreign];
        actions.extend([At(0), At(1), Hidden].map(Stop));
        actions.extend(
            [At(0), At(1), Hidden]
                .into_iter()
                .filter(|k| *k != self.knob)
                .map(Move),
        );
        if self.candidate.is_some() {
            actions.extend([Adopt, Discard]);
        }
        if self.late.is_some() {
            actions.extend([Late { adopt: true }, Late { adopt: false }]);
        }
        if self.wide.is_some() {
            actions.push(Detach);
        }
        if self.press.is_some() {
            actions.push(Release);
            actions.extend([At(0), At(1), Hidden].map(Cancel));
        } else {
            if self.shown.is_some_and(|s| s.1 != Hidden) {
                actions.push(Press { candidate: false });
            }
            if self
                .candidate
                .is_some_and(|c| c.current && c.knob != Hidden)
            {
                actions.push(Press { candidate: true });
            }
        }
        actions.into_iter().map(|a| (a, self.apply(a))).collect()
    }
}

#[test]
fn delivery_and_capture() {
    let graph = whit_machine::explore(Sim::new(), 1 << 14, Sim::key, Sim::steps);
    // Every kind of step was taken, so no check above was skipped.
    for action in [
        Move(Hidden),
        Adopt,
        Discard,
        Late { adopt: true },
        Late { adopt: false },
        Reset,
        Resize,
        Detach,
        Repeat,
        Reconnect,
        Press { candidate: false },
        Press { candidate: true },
        Release,
        Cancel(Hidden),
        Stop(Hidden),
        Foreign,
    ] {
        assert!(graph.edges().any(|(_, a, _)| a == action), "{action:?}");
    }
    // A pointer was held through each way of losing it.
    let held = |a| {
        graph
            .edges()
            .any(|(from, b, _)| from.press.is_some() && a == b)
    };
    let ways = [
        Adopt, Discard, Reset, Resize, Detach, Repeat, Reconnect, Foreign,
    ];
    assert!(ways.into_iter().all(held));
    // Frames of each stale kind were probed while a viewport let input through.
    let probed = |stale: fn(&Key) -> bool| {
        graph
            .edges()
            .any(|(_, _, to)| to.wide.is_some() && stale(to))
    };
    assert!(probed(|k| k.candidate.is_some_and(|c| !c.1)));
    assert!(probed(|k| k.late == Some(false)));
    assert!(probed(|k| k.replaced && k.shown.is_some()));
    println!("{} states", graph.len());
}
