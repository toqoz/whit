use whit_canvas::{
    CanvasFrame, CanvasLayer as Layer, CanvasRect, Model, Presenter, Scene, SceneError, Viewport,
};

fn rect(x: f64) -> CanvasRect {
    CanvasRect {
        left: x,
        top: 0.,
        right: x + 10.,
        bottom: 10.,
    }
}

#[test]
fn paint_runs_preserve_order_and_never_cross_a_slot() {
    for len in 0..=12 {
        for mask in 0..1 << len {
            let layers: Vec<_> = (0..len)
                .map(|i| {
                    if mask & (1 << i) == 0 {
                        Layer::paint(rect(f64::from(i)), i)
                    } else {
                        Layer::slot(i.to_string(), rect(f64::from(i)))
                    }
                })
                .collect();
            let order = (0..len)
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| i.to_string());
            let frame = Scene::new(layers.clone(), order).unwrap().frame(0, 1);
            assert!(
                !frame
                    .layers
                    .windows(2)
                    .any(|p| matches!(p, [Layer::Draw { .. }, Layer::Draw { .. }]))
            );
            let mut expected = layers.into_iter();
            for layer in frame.layers {
                match layer {
                    Layer::Draw { commands } => {
                        assert!(!commands.is_empty());
                        for paint in commands {
                            assert_eq!(expected.next(), Some(Layer::paint(paint.rect, paint.argb)));
                        }
                    }
                    Layer::Slot { .. } => assert_eq!(expected.next(), Some(layer)),
                }
            }
            assert_eq!(expected.next(), None);
        }
    }
}

#[test]
fn validate_geometry_and_require_one_reading_position_per_slot() {
    let a = Layer::slot("a", rect(0.));
    let b = Layer::slot("b", rect(1.));
    assert_eq!(
        Scene::new([a.clone(), a.clone()], ["a"]).unwrap_err(),
        SceneError::InvalidSlotId
    );
    assert_eq!(
        Scene::new([Layer::slot("", rect(1.))], [""]).unwrap_err(),
        SceneError::InvalidSlotId
    );
    for bad in [vec!["a", "a"], vec!["a"], vec!["a", "c"]] {
        assert_eq!(
            Scene::new([a.clone(), b.clone()], bad).unwrap_err(),
            SceneError::InvalidReadingOrder
        );
    }
    for n in [f64::NAN, f64::INFINITY, 0., -1.] {
        assert!(Viewport::new(n, 100., 1.).is_none());
        assert!(Viewport::new(100., 100., n).is_none());
        assert_eq!(
            Scene::new(
                [Layer::slot(
                    "a",
                    CanvasRect {
                        right: n,
                        ..rect(1.)
                    }
                )],
                ["a"]
            )
            .unwrap_err(),
            SceneError::InvalidRect
        );
    }
    for scale in [1., 2., 3.] {
        let v = Viewport::new(361., 240., scale).unwrap();
        let left = v.rect(0., 0., 0.375, 1.).unwrap();
        let right = v.rect(0.375, 0., 1., 1.).unwrap();
        assert_eq!(left.right, right.left);
        assert!(!left.contains(right.left, 0.));
        assert!(right.contains(right.left, 0.));
        assert_eq!((right.left * scale).fract(), 0.);
    }
}

#[test]
fn adjacent_nonzero_edges_are_half_open_in_both_axes() {
    // All 33,957 combinations per scale from the original reproduction.
    // Test both neighbours of each exact boundary, not an epsilon window.
    for scale in [1., 2., 3.] {
        for width in [320., 360., 375., 390., 393., 414., 430.] {
            let v = Viewport::new(width, width, scale).unwrap();
            for start in 1..99 {
                for end in start + 1..100 {
                    let a = f64::from(start) / 100.;
                    let b = f64::from(end) / 100.;
                    let first = v.rect(a, a, b, b).unwrap();
                    let second = v.rect(b, b, 1., 1.).unwrap();
                    assert_eq!(first.right, second.left);
                    assert_eq!(first.bottom, second.top);
                    let x = second.left;
                    for (pos, before) in [(x.next_down(), true), (x, false), (x.next_up(), false)] {
                        assert_eq!(first.contains(pos, first.top), before);
                        assert_eq!(second.contains(pos, second.top), !before);
                        assert_eq!(first.contains(first.left, pos), before);
                        assert_eq!(second.contains(second.left, pos), !before);
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Knob(i32),
    Hidden,
    Overlap,
    Adjacent,
}
impl Model for Layout {
    type Key = Self;
    type Frame = CanvasFrame;
    fn key(&self) -> Self {
        *self
    }
    fn scene(key: Self, v: Viewport) -> Option<Scene> {
        match key {
            Self::Knob(x) => Scene::new([Layer::slot("knob", rect(f64::from(x)))], ["knob"]),
            Self::Hidden => Scene::new([], Vec::<String>::new()),
            Self::Overlap => Scene::new(
                [
                    Layer::slot("a", rect(0.)),
                    Layer::slot("b", rect(5.)),
                    Layer::paint(rect(5.), 0xff),
                ],
                ["b", "a"],
            ),
            // Declare the left slot last. An overlap would steal the edge.
            Self::Adjacent => Scene::new(
                [
                    Layer::slot("right", v.rect(0.19, 0., 1., 1.)?),
                    Layer::slot("left", v.rect(0.08, 0., 0.19, 1.)?),
                ],
                ["left", "right"],
            ),
        }
        .ok()
    }
    fn frame(_: Self, canvas: CanvasFrame) -> CanvasFrame {
        canvas
    }
}

fn ready(model: Layout) -> (Presenter<Layout>, i64) {
    let mut p = Presenter::new(model);
    let a = p.configure(7, Viewport::new(320., 240., 3.)).unwrap();
    assert!(p.adopt(a.revision).is_none());
    (p, a.revision)
}

#[test]
fn capture_survives_motion_and_discard_but_not_removal() {
    let (mut p, first) = ready(Layout::Knob(-1));
    assert_eq!(p.hit(first, -0.5, 2.), None);
    let press = p.begin(first, "knob", 3., 2.).unwrap();
    p.model = Layout::Knob(11);
    let moved = p.offer().unwrap();
    assert_eq!(p.hit(first, 3., 2.), Some("knob"));
    assert_eq!(p.hit(moved.revision, 3., 2.), None);
    assert!(p.adopt(moved.revision).is_none());
    let origin = p.drag(press.operation, moved.revision).unwrap();
    assert_eq!(origin.rect.left, -1.);
    assert!(origin.key == Layout::Knob(11));
    p.model = Layout::Hidden;
    let hidden = p.offer().unwrap();
    let gone = p.discard(hidden.revision).unwrap();
    assert!(p.captured());
    assert!(p.adopt(hidden.revision).is_none());
    assert!(p.adopt(gone.revision).is_none());
    assert!(p.end(press.operation).is_none());
    p.model = Layout::Knob(11);
    assert!(p.offer().is_some());
    assert!(!p.captured());
}

#[test]
fn hit_uses_exact_boundaries_and_the_topmost_slot() {
    let (mut p, first) = ready(Layout::Adjacent);
    let edge = 182.0_f64 / 3.;
    assert_eq!(p.hit(first, edge.next_down(), 1.), Some("left"));
    assert_eq!(p.hit(first, edge, 1.), Some("right"));
    p.model = Layout::Overlap;
    let frame = p.offer().unwrap();
    assert_eq!(p.hit(frame.revision, 5., 1.), Some("b"));
    assert_eq!(p.hit(frame.revision, 4., 1.), Some("a"));
    assert!(p.adopt(frame.revision).is_none());
    assert!(p.offer().is_none());
    let fresh = p.reconnect().unwrap();
    assert_ne!(fresh.revision, frame.revision);
    assert_eq!(p.hit(frame.revision, 5., 1.), None);
    assert!(p.adopt(frame.revision).is_none());
}

#[test]
fn discard_cancels_only_input_based_on_that_candidate() {
    let (mut p, first) = ready(Layout::Knob(0));
    p.model = Layout::Knob(1);
    let b = p.offer().unwrap();
    let stale = p.begin(b.revision, "knob", 4., 3.).unwrap();
    let c = p.discard(b.revision).unwrap();
    assert!(p.end(stale.operation).is_none());
    let current = p.begin(first, "knob", 4., 3.).unwrap();
    let d = p.discard(c.revision).unwrap();
    assert!(p.end(current.operation).is_some());
    assert!(p.end(current.operation).is_none());
    let current = p.begin(first, "knob", 4., 3.).unwrap();
    assert!(p.drag(current.operation, d.revision).is_some());
    assert!(p.discard(d.revision).is_some());
    assert!(p.end(current.operation).is_none());
}

#[test]
fn abandoned_resolution_never_resurrects_the_old_scope() {
    let (mut p, first) = ready(Layout::Knob(0));
    p.model = Layout::Knob(1);
    let pending = p.offer().unwrap();
    assert!(p.configure(8, p.viewport()).is_none());
    for rev in [first, pending.revision] {
        assert_eq!(p.hit(rev, 5., 1.), None);
    }
    let fresh = p.adopt(pending.revision).unwrap();
    assert_eq!(fresh.scope, 8);
    assert_eq!(p.hit(pending.revision, 5., 1.), None);
    assert_eq!(p.hit(fresh.revision, 5., 1.), Some("knob"));
}

#[test]
fn explore_resolution_and_reattachment_with_a_visible_slot() {
    // Host-side oracle: only frames the host actually installed count as
    // displayed. Observe hit testing through the public API after every step.
    #[derive(Clone, Copy, Debug)]
    enum Action {
        Move,
        Adopt,
        Discard,
        Late,
        Reset,
        Resize,
        Reconnect,
    }
    use Action::*;
    let actions = [Move, Adopt, Discard, Late, Reset, Resize, Reconnect];
    for mut path in 0..actions.len().pow(5) {
        let trace: [Action; 5] = std::array::from_fn(|_| {
            let action = actions[path % actions.len()];
            path /= actions.len();
            action
        });
        let (mut p, first) = ready(Layout::Knob(0));
        let mut shown = Some((first, 0));
        let mut position = 12;
        let mut generation = 0;
        let mut late = 0;
        let mut scope = p.scope();
        let mut width = 320.;
        p.model = Layout::Knob(position);
        let mut pending = Some((p.offer().unwrap().revision, position, generation));
        for event in trace {
            let reply = match event {
                Move => {
                    position = 12 - position;
                    p.model = Layout::Knob(position);
                    p.offer()
                }
                Adopt | Discard => {
                    let Some((id, x, epoch)) = pending.take() else {
                        continue;
                    };
                    late = id;
                    if matches!(event, Adopt) {
                        shown = (epoch == generation).then_some((id, x));
                        p.adopt(id)
                    } else {
                        p.discard(id)
                    }
                }
                Late => {
                    assert!(p.adopt(late).is_none(), "{trace:?}");
                    assert!(p.discard(late).is_none(), "{trace:?}");
                    None
                }
                Reset | Resize | Reconnect => {
                    generation += 1;
                    if let Some((id, _)) = shown.take() {
                        late = id;
                    }
                    if matches!(event, Reconnect) {
                        if let Some((id, _, _)) = pending.take() {
                            late = id;
                        }
                        p.reconnect()
                    } else {
                        if matches!(event, Reset) {
                            scope += 1;
                        } else {
                            width += 1.;
                        }
                        p.configure(scope, Viewport::new(width, 240., 3.))
                    }
                }
            };
            if let Some(frame) = reply {
                assert_eq!(frame.scope, scope, "{trace:?}");
                assert!(
                    pending
                        .replace((frame.revision, position, generation))
                        .is_none(),
                    "{trace:?}"
                );
            }
            if let Some((id, x)) = shown {
                assert_eq!(p.hit(id, f64::from(x) + 1., 1.), Some("knob"), "{trace:?}");
                assert_eq!(p.hit(id, f64::from(12 - x) + 1., 1.), None, "{trace:?}");
            }
            if let Some((id, _, epoch)) = pending
                && epoch != generation
            {
                assert_eq!(p.hit(id, 1., 1.), None, "{trace:?}");
                assert_eq!(p.hit(id, 13., 1.), None, "{trace:?}");
            }
        }
        // Drain the offer and at most one correction. Do not call offer() to
        // help it along. The last acknowledgement must drive convergence.
        let mut revision = shown.map(|s| s.0);
        let mut next = pending.map(|s| s.0);
        for _ in 0..2 {
            let Some(id) = next else { break };
            revision = Some(id);
            next = p.adopt(id).map(|f| f.revision);
        }
        assert!(next.is_none(), "{trace:?}");
        assert_eq!(
            p.hit(revision.unwrap(), f64::from(position) + 1., 1.),
            Some("knob"),
            "{trace:?}"
        );
    }
}
