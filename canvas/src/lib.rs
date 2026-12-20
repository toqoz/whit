#![doc = include_str!("../README.md")]
#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

mod presenter;
pub use presenter::{Capture, Presenter};

use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CanvasRect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl CanvasRect {
    fn valid(self) -> bool {
        self.width > 0.
            && self.height > 0.
            && self.left.is_finite()
            && self.top.is_finite()
            && (self.left + self.width).is_finite()
            && (self.top + self.height).is_finite()
    }

    pub fn contains(self, x: f64, y: f64) -> bool {
        self.left <= x && x < self.left + self.width && self.top <= y && y < self.top + self.height
    }
}

/// Host units are points on Apple platforms and pixels on Android.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    width: f64,
    height: f64,
    pixels_per_unit: f64,
}

impl Viewport {
    pub fn new(width: f64, height: f64, pixels_per_unit: f64) -> Option<Self> {
        let value = Self {
            width,
            height,
            pixels_per_unit,
        };
        if ![width, height, pixels_per_unit]
            .iter()
            .all(|v| v.is_finite() && *v > 0.)
        {
            return None;
        }
        value.rect(0., 0., 1., 1.)?;
        Some(value)
    }

    /// Place a rectangle given fractional edges. Snap shared edges once in
    /// physical pixels, then derive the sizes used by paint, slots and hit tests.
    pub fn rect(self, left: f64, top: f64, right: f64, bottom: f64) -> Option<CanvasRect> {
        let snap = |n: f64| (n * self.pixels_per_unit).round() / self.pixels_per_unit;
        let left = snap(left * self.width);
        let top = snap(top * self.height);
        let r = CanvasRect {
            left,
            top,
            width: snap(right * self.width) - left,
            height: snap(bottom * self.height) - top,
        };
        r.valid().then_some(r)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CanvasPaint {
    pub rect: CanvasRect,
    pub argb: u32,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CanvasLayer {
    Draw { commands: Vec<CanvasPaint> },
    Slot { id: String, rect: CanvasRect },
}

impl CanvasLayer {
    pub fn paint(rect: CanvasRect, argb: u32) -> Self {
        Self::Draw {
            commands: vec![CanvasPaint { rect, argb }],
        }
    }

    pub fn slot(id: impl Into<String>, rect: CanvasRect) -> Self {
        Self::Slot {
            id: id.into(),
            rect,
        }
    }
}

#[derive(Debug, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CanvasFrame {
    pub scope: i64,
    pub revision: i64,
    pub layers: Vec<CanvasLayer>,
    pub reading_order: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SceneError {
    InvalidRect,
    InvalidSlotId,
    InvalidReadingOrder,
}

/// A validated scene. The order for assistive technology is an independent
/// permutation of the slot IDs. Paint is decorative and never receives input.
#[derive(Debug)]
pub struct Scene {
    layers: Vec<CanvasLayer>,
    reading_order: Vec<String>,
}

impl Scene {
    pub fn new(
        layers: impl IntoIterator<Item = CanvasLayer>,
        order: impl IntoIterator<Item = impl Into<String>>,
    ) -> Result<Self, SceneError> {
        use CanvasLayer::{Draw, Slot};
        let mut runs = Vec::new();
        for layer in layers {
            match layer {
                Draw { commands } => {
                    if commands.is_empty() {
                        continue;
                    }
                    if !commands.iter().all(|c| c.rect.valid()) {
                        return Err(SceneError::InvalidRect);
                    }
                    if let Some(Draw { commands: run }) = runs.last_mut() {
                        run.extend(commands);
                    } else {
                        runs.push(Draw { commands });
                    }
                }
                Slot { rect, .. } if !rect.valid() => return Err(SceneError::InvalidRect),
                Slot { .. } => runs.push(layer),
            }
        }
        let mut ids = HashSet::new();
        for layer in &runs {
            if let Slot { id, .. } = layer
                && (id.is_empty() || !ids.insert(id.as_str()))
            {
                return Err(SceneError::InvalidSlotId);
            }
        }
        let reading_order: Vec<String> = order.into_iter().map(Into::into).collect();
        if !reading_order.iter().all(|id| ids.remove(id.as_str())) || !ids.is_empty() {
            return Err(SceneError::InvalidReadingOrder);
        }
        Ok(Self {
            layers: runs,
            reading_order,
        })
    }

    /// For static output or previews. Interactive screens use [Presenter].
    pub fn frame(self, scope: i64, revision: i64) -> CanvasFrame {
        CanvasFrame {
            scope,
            revision,
            layers: self.layers,
            reading_order: self.reading_order,
        }
    }
}
