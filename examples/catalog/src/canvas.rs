//! The mobile layer-order experiment. Coordinates are local to the stage, in
//! the units the host measured (points on iOS, pixels on Android).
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

/// The stripe can move past the panel without moving or replacing the editor.
#[uniffi::export]
pub fn canvas_frame(width: f64, height: f64, band_in_front: bool) -> Option<CanvasFrame> {
    if !width.is_finite() || !height.is_finite() || width < 1.0 || height < 1.0 {
        return None;
    }

    let rect = |left: f64, top: f64, right: f64, bottom: f64| {
        let left = (left * width).round();
        let top = (top * height).round();
        let width = (right * width).round() - left;
        let height = (bottom * height).round() - top;
        (width > 0.0 && height > 0.0).then_some(CanvasRect {
            left,
            top,
            width,
            height,
        })
    };
    let paint = |rect, argb| CanvasLayer::Draw {
        commands: vec![CanvasPaint { rect, argb }],
    };
    let background = paint(rect(0., 0., 1., 1.)?, 0xff10_2638);
    let stripe = paint(rect(0., 0.3, 1., 0.4)?, 0xffff_cf65);
    let panel = CanvasLayer::Slot {
        id: CanvasSlot::Panel,
        rect: rect(0.125, 0.1, 0.875, 0.9)?,
    };
    let answer = CanvasLayer::Slot {
        id: CanvasSlot::Answer,
        rect: rect(1. / 6., 0.55, 5. / 6., 0.85)?,
    };
    let layers = if band_in_front {
        [background, panel, stripe, answer]
    } else {
        [background, stripe, panel, answer]
    };
    Some(CanvasFrame {
        layers: group_draws(layers),
        reading_order: vec![CanvasSlot::Panel, CanvasSlot::Answer],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use CanvasLayer::{Draw, Slot};

    #[test]
    fn moving_the_stripe_only_changes_draw_order() {
        let front = canvas_frame(360., 240., true).unwrap();
        let back = canvas_frame(360., 240., false).unwrap();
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
            assert!(canvas_frame(side, 240., true).is_none());
            assert!(canvas_frame(360., side, false).is_none());
        }
        assert!(canvas_frame(360., 1., true).is_none()); // The rounded stripe is empty.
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
