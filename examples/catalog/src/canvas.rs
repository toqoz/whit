//! The mobile layer-order experiment. Coordinates are local to the stage, in
//! the units the host measured (points on iOS, pixels on Android).

mod prism;
mod screen;

pub use prism::CanvasTriangle;
pub use screen::CanvasScreen;

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct CanvasRect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct CanvasPaint {
    pub rect: CanvasRect,
    pub argb: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CanvasSlot {
    Panel,
    Answer,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum CanvasLayer {
    Draw { commands: Vec<CanvasPaint> },
    Slot { id: CanvasSlot, rect: CanvasRect },
}

#[derive(Debug, uniffi::Record)]
pub struct CanvasFrame {
    pub scope: i64,
    pub revision: i64,
    pub front: bool,
    pub taps: i32,
    pub angle: i32,
    pub animating: bool,
    // Content of the demo's panel slot. No renderer-specific layer is needed.
    pub triangles: Vec<CanvasTriangle>,
    pub layers: Vec<CanvasLayer>,
    pub reading_order: Vec<CanvasSlot>,
}

// Each uninterrupted run of draws gets one native Canvas. Never paint through
// a slot boundary, even when the slot happens to be transparent.
fn group_draws(layers: impl IntoIterator<Item = CanvasLayer>) -> Vec<CanvasLayer> {
    use CanvasLayer::{Draw, Slot};
    let mut result = Vec::new();
    for layer in layers {
        match layer {
            Draw { commands } => {
                if commands.is_empty() {
                    continue;
                }
                if let Some(Draw { commands: run }) = result.last_mut() {
                    run.extend(commands);
                } else {
                    result.push(Draw { commands });
                }
            }
            Slot { .. } => result.push(layer),
        }
    }
    result
}

impl CanvasRect {
    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.left && y >= self.top && x < self.left + self.width && y < self.top + self.height
    }
}

// One set of shared, pixel-aligned edges for painting, native layout and input.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    stage: CanvasRect,
    stripe: CanvasRect,
    panel: CanvasRect,
    answer: CanvasRect,
    scale: f64,
}

impl Layout {
    fn new(width: f64, height: f64, scale: f64) -> Option<Self> {
        if ![width, height, scale]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0)
        {
            return None;
        }
        let edge = |n: f64| (n * scale).round() / scale;
        let rect = |l: f64, t: f64, r: f64, b: f64| {
            let left = edge(l * width);
            let top = edge(t * height);
            let width = edge(r * width) - left;
            let height = edge(b * height) - top;
            (width.is_finite() && height.is_finite() && width > 0. && height > 0.).then_some(
                CanvasRect {
                    left,
                    top,
                    width,
                    height,
                },
            )
        };
        Some(Self {
            stage: rect(0., 0., 1., 1.)?,
            stripe: rect(0., 0.30, 1., 0.40)?,
            panel: rect(0.125, 0.1, 0.875, 0.9)?,
            answer: rect(1. / 6., 0.65, 5. / 6., 0.90)?,
            scale,
        })
    }

    fn hits_panel(self, x: f64, y: f64) -> bool {
        self.panel.contains(x, y) && !self.answer.contains(x, y)
    }

    fn layers(self, front: bool) -> Vec<CanvasLayer> {
        let paint = |rect, argb| CanvasLayer::Draw {
            commands: vec![CanvasPaint { rect, argb }],
        };
        let background = paint(self.stage, 0xff10_2638);
        let stripe = paint(self.stripe, 0xffff_cf65);
        let panel = CanvasLayer::Slot {
            id: CanvasSlot::Panel,
            rect: self.panel,
        };
        let answer = CanvasLayer::Slot {
            id: CanvasSlot::Answer,
            rect: self.answer,
        };
        group_draws(if front {
            [background, panel, stripe, answer]
        } else {
            [background, stripe, panel, answer]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CanvasLayer::{Draw, Slot};

    #[test]
    fn moving_the_stripe_only_changes_draw_order() {
        let screen = CanvasScreen::new();
        let front = screen.resize(360., 240., 1.).unwrap();
        assert!(screen.adopt(front.revision).is_none());
        let back = screen.toggle().unwrap();
        let [
            Draw { commands: bg },
            panel,
            Draw { commands: band },
            answer,
        ] = front.layers.as_slice()
        else {
            panic!("expected a separate foreground canvas");
        };
        assert!(matches!(
            panel,
            Slot {
                id: CanvasSlot::Panel,
                ..
            }
        ));
        assert!(matches!(
            answer,
            Slot {
                id: CanvasSlot::Answer,
                ..
            }
        ));
        assert_eq!(band[0].rect.top, 72.);
        assert_eq!(band[0].rect.height, 24.);
        let [Draw { commands }, panel_after, answer_after] = back.layers.as_slice() else {
            panic!("expected a single background canvas");
        };
        assert_eq!(commands, &[bg[0], band[0]]);
        assert_eq!((panel, answer), (panel_after, answer_after));
        assert_eq!(front.reading_order, back.reading_order);
        assert_eq!(front.reading_order, [CanvasSlot::Panel, CanvasSlot::Answer]);
    }

    #[test]
    fn reject_unusable_stages() {
        for side in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(Layout::new(side, 240., 1.).is_none());
            assert!(Layout::new(360., side, 1.).is_none());
        }
        assert!(Layout::new(360., 1., 1.).is_none()); // The rounded stripe is empty.
    }

    #[test]
    fn grouping_preserves_order_and_all_slot_boundaries() {
        for len in 0..=12 {
            for bits in 0..1 << len {
                let input: Vec<_> = (0..len)
                    .map(|i| {
                        let rect = CanvasRect {
                            left: f64::from(i),
                            top: 0.,
                            width: 1.,
                            height: 1.,
                        };
                        if bits & (1 << i) == 0 {
                            Draw {
                                commands: vec![CanvasPaint { rect, argb: i }],
                            }
                        } else {
                            Slot {
                                id: CanvasSlot::Panel,
                                rect,
                            }
                        }
                    })
                    .collect();
                let runs = group_draws(input.clone());
                assert!(
                    !runs
                        .windows(2)
                        .any(|w| matches!(w, [Draw { .. }, Draw { .. }]))
                );
                let mut original = input.into_iter();
                for layer in runs {
                    match layer {
                        Draw { commands } => {
                            assert!(!commands.is_empty());
                            for command in commands {
                                assert_eq!(
                                    original.next(),
                                    Some(Draw {
                                        commands: vec![command]
                                    })
                                );
                            }
                        }
                        Slot { .. } => assert_eq!(original.next(), Some(layer)),
                    }
                }
                assert_eq!(original.next(), None);
            }
        }
    }
}
