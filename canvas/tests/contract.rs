use whit_canvas::{CanvasLayer as Layer, CanvasRect, Presenter, Scene, SceneError, Viewport};

fn rect(x: f64) -> CanvasRect {
    CanvasRect {
        left: x,
        top: 0.,
        width: 10.,
        height: 10.,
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
                        width: n,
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
        assert_eq!(left.width, right.left);
        assert!(!left.contains(right.left, 0.));
        assert!(right.contains(right.left, 0.));
        assert_eq!((right.left * scale).fract(), 0.);
    }
}

#[test]
fn capture_survives_motion_and_discard_but_not_removal() {
    let mut p = Presenter::default();
    p.configure(7, Viewport::new(30., 30., 1.));
    let build = |x| move |_| Scene::new([Layer::slot("knob", rect(x))], ["knob"]).ok();
    let empty = |_| Scene::new([], Vec::<String>::new()).ok();
    let a = p.offer(0, build(-1.)).unwrap();
    assert!(p.adopt(a.revision));
    assert_eq!(p.hit(a.revision, -0.5, 2.), None); // clipped
    let press = p.begin(a.revision, "knob", 3., 2.).unwrap();
    let b = p.offer(1, build(11.)).unwrap();
    assert_eq!(p.hit(a.revision, 3., 2.), Some("knob"));
    assert_eq!(p.hit(b.revision, 3., 2.), None);
    assert!(p.adopt(b.revision));
    assert_eq!(p.capture(press.operation).unwrap().rect.left, -1.);
    let hidden = p.offer(2, empty).unwrap();
    assert!(p.discard(hidden.revision));
    assert!(p.captured());
    let gone = p.offer(2, empty).unwrap();
    assert!(!p.adopt(hidden.revision));
    assert!(p.adopt(gone.revision));
    assert!(p.end(press.operation).is_none());
    assert!(p.offer(3, build(11.)).is_some());
    assert!(!p.captured());
}

#[test]
fn hit_follows_frontmost_slot_independently_of_reading_and_paint() {
    let mut p = Presenter::default();
    p.configure(1, Viewport::new(100., 100., 1.));
    let a = p
        .offer(1, |_| {
            Scene::new(
                [
                    Layer::slot("a", rect(0.)),
                    Layer::slot("b", rect(5.)),
                    Layer::paint(rect(5.), 0xff),
                ],
                ["b", "a"],
            )
            .ok()
        })
        .unwrap();
    assert_eq!(p.hit(a.revision, 5., 1.), Some("b"));
    assert_eq!(p.hit(a.revision, 4., 1.), Some("a"));
    assert!(p.adopt(a.revision));
    assert!(p.offer(1, |_| panic!("unchanged model")).is_none());
    p.reconnect();
    assert_eq!(p.hit(a.revision, 5., 1.), None);
    assert!(!p.adopt(a.revision));
}

#[test]
fn discard_cancels_only_input_started_on_that_candidate() {
    let mut p = Presenter::default();
    p.configure(1, Viewport::new(100., 100., 1.));
    let build = |_| Scene::new([Layer::slot("a", rect(0.))], ["a"]).ok();
    let a = p.offer(0, build).unwrap();
    assert!(p.adopt(a.revision));
    let b = p.offer(1, build).unwrap();
    let stale = p.begin(b.revision, "a", 4., 3.).unwrap();
    assert!(p.discard(b.revision));
    assert!(p.end(stale.operation).is_none());
    let current = p.begin(a.revision, "a", 4., 3.).unwrap();
    let c = p.offer(1, build).unwrap();
    assert!(p.discard(c.revision));
    assert!(p.end(current.operation).is_some());
    assert!(p.end(current.operation).is_none());
}
