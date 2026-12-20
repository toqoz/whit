//! Two unrelated applications of the same ordered Canvas renderer.
mod fields;
mod prism;
mod screen;

pub use fields::{FieldsFrame, FieldsScreen};
pub use prism::CanvasTriangle;
pub use screen::{PrismFrame, PrismScreen};

use whit_canvas::{CanvasFrame, CanvasLayer, CanvasRect, Scene};

/// Two fixed 720x480 phases for the Android frame-clock smoke check.
/// The same 256 rectangles are painted in the same order in every case.
#[uniffi::export]
pub fn canvas_load(slot_count: i32, alternating: bool, step: i32) -> CanvasFrame {
    let count = slot_count.clamp(0, 256);
    let phase = step.rem_euclid(2);
    let rect = |i: i32, side: f64, offset: f64| {
        let left = f64::from(i % 16) * 45. + offset;
        let top = f64::from(i / 16) * 30. + offset;
        CanvasRect {
            left,
            top,
            right: left + side,
            bottom: top + side,
        }
    };
    let mut layers = Vec::new();
    let slot = |i| CanvasLayer::slot(i32::to_string(&i), rect(i, 10., f64::from(phase) * 3.));
    for i in 0..256 {
        layers.push(CanvasLayer::paint(
            rect(i, 24., 0.),
            if phase == 0 { 0xff11_3559 } else { 0xff18_5775 },
        ));
        if alternating && i < count {
            layers.push(slot(i));
        }
    }
    if !alternating {
        layers.extend((0..count).map(slot));
    }
    Scene::new(layers, (0..count).map(|i| i.to_string()))
        .expect("valid timing slots")
        .frame(0, i64::from(phase) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_changes_only_the_partition_and_phase() {
        for count in [0, 1, 16, 64, 256] {
            for alternating in [true, false] {
                let frame = canvas_load(count, alternating, 0);
                let runs = frame.layers.len() - count as usize;
                assert_eq!(
                    runs,
                    if alternating {
                        (count as usize + 1).min(256)
                    } else {
                        1
                    }
                );
                assert_ne!(frame.layers, canvas_load(count, alternating, 1).layers);
            }
        }
    }
}
