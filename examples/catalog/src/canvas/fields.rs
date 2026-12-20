//! Editor identity and the moving knob are independent of the prism.
use std::sync::{Arc, Mutex};
use whit_canvas::{CanvasFrame, CanvasLayer, Presenter, Scene, Viewport};

#[derive(Debug, uniffi::Record)]
pub struct FieldsFrame {
    pub canvas: CanvasFrame,
    pub swapped: bool,
    pub show_first: bool,
    pub split: i32,
}

#[derive(Clone, Copy, PartialEq)]
struct Fields {
    swapped: bool,
    show_first: bool,
    split: i32,
}

impl Default for Fields {
    fn default() -> Self {
        Self {
            swapped: false,
            show_first: true,
            split: 5,
        }
    }
}

impl Fields {
    fn scene(self, v: Viewport) -> Option<Scene> {
        let top = v.rect(0.08, 0.04, 0.92, 0.32)?;
        let bottom = v.rect(0.08, 0.68, 0.92, 0.96)?;
        let center = 0.14 + 0.072 * f64::from(self.split);
        let mut layers = vec![
            CanvasLayer::paint(v.rect(0., 0., 1., 1.)?, 0xff10_2638),
            CanvasLayer::paint(v.rect(0.14, 0.48, 0.86, 0.52)?, 0xff59_cbc8),
        ];
        let (first, last) = if self.swapped { ("b", "a") } else { ("a", "b") };
        if self.show_first || first != "a" {
            layers.push(CanvasLayer::slot(first, top));
        }
        layers.push(CanvasLayer::slot(
            "divider",
            v.rect(center - 0.08, 0.38, center + 0.08, 0.62)?,
        ));
        if self.show_first || last != "a" {
            layers.push(CanvasLayer::slot(last, bottom));
        }
        let order = ["a", "divider", "b"]
            .into_iter()
            .filter(|id| self.show_first || *id != "a");
        Some(Scene::new(layers, order).expect("fields have distinct IDs"))
    }
}

#[derive(Default)]
struct Session {
    presenter: Presenter<Fields>,
    fields: Fields,
    preview: Option<i32>,
}

impl Session {
    fn offer(&mut self) -> Option<FieldsFrame> {
        let fields = Fields {
            split: self.preview.unwrap_or(self.fields.split),
            ..self.fields
        };
        let canvas = self.presenter.offer(fields, |v| fields.scene(v))?;
        Some(FieldsFrame {
            canvas,
            swapped: fields.swapped,
            show_first: fields.show_first,
            split: fields.split,
        })
    }

    fn select(&self, operation: i64, x: f64) -> Option<i32> {
        let press = self.presenter.capture(operation)?;
        let track = self.presenter.viewport()?.rect(0.14, 0.48, 0.86, 0.52)?;
        if !x.is_finite() {
            return None;
        }
        // A moving knob never becomes the origin of the next measurement.
        Some(
            (0..10)
                .take_while(|&i| {
                    x >= press.x + (f64::from(i - press.key.split) + 0.5) * track.width / 10.
                })
                .count() as i32,
        )
    }

    fn stop(&mut self) {
        self.presenter.cancel();
        self.preview = None;
    }
}

#[derive(Default, uniffi::Object)]
pub struct FieldsScreen(Mutex<Session>);

#[uniffi::export]
impl FieldsScreen {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn resize(&self, width: f64, height: f64, pixels_per_unit: f64) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        let scope = s.presenter.scope();
        if s.presenter
            .configure(scope, Viewport::new(width, height, pixels_per_unit))
        {
            s.stop();
        }
        s.offer()
    }

    pub fn adopt(&self, revision: i64) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        if !s.presenter.adopt(revision) {
            return None;
        }
        s.offer()
    }

    pub fn discard(&self, revision: i64) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        if !s.presenter.discard(revision) {
            return None;
        }
        if !s.presenter.captured() {
            s.preview = None;
        }
        s.offer()
    }

    pub fn reconnect(&self) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        s.stop();
        s.presenter.reconnect();
        s.offer()
    }

    pub fn swap(&self) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        s.fields.swapped = !s.fields.swapped;
        s.offer()
    }

    pub fn toggle_first(&self) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        s.fields.show_first = !s.fields.show_first;
        s.offer()
    }

    pub fn reset(&self) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        let scope = s.presenter.scope() + 1;
        let v = s.presenter.viewport();
        s.presenter.configure(scope, v);
        s.stop();
        s.fields = Fields::default();
        s.offer()
    }

    pub fn begin(&self, revision: i64, x: f64, y: f64) -> i64 {
        self.0
            .lock()
            .unwrap()
            .presenter
            .begin(revision, "divider", x, y)
            .map_or(0, |c| c.operation)
    }

    pub fn drag(&self, operation: i64, x: f64) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        s.preview = Some(s.select(operation, x)?);
        s.offer()
    }

    pub fn end_drag(&self, operation: i64, x: f64) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        let selected = s.select(operation, x);
        s.presenter.end(operation)?;
        if let Some(stop) = selected {
            s.fields.split = stop;
        }
        s.preview = None;
        s.offer()
    }

    pub fn cancel(&self, operation: i64) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        s.presenter.end(operation)?;
        s.preview = None;
        s.offer()
    }

    pub fn adjust(&self, scope: i64, delta: i32) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        if s.presenter.scope() != scope
            || s.presenter.captured()
            || s.presenter.viewport().is_none()
        {
            return None;
        }
        s.fields.split = (s.fields.split + delta.signum()).clamp(0, 10);
        s.offer()
    }

    pub fn stop(&self) -> Option<FieldsFrame> {
        let mut s = self.0.lock().unwrap();
        s.stop();
        s.offer()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_divider_preserves_the_original_grab_offset_and_final_value() {
        let s = FieldsScreen::new();
        let a = s.resize(360., 240., 2.).unwrap();
        assert!(s.adopt(a.canvas.revision).is_none());
        let op = s.begin(a.canvas.revision, 165., 120.);
        assert_ne!(op, 0);
        assert!(s.drag(op, 165.).is_none());
        let moved = s.drag(op, 217.).unwrap();
        assert_eq!(moved.split, 7);
        assert!(s.adopt(moved.canvas.revision).is_none());
        assert!(s.drag(op, 217.).is_none());
        let swapped = s.swap().unwrap();
        assert!(s.end_drag(op, 191.).is_none());
        let final_frame = s.adopt(swapped.canvas.revision).unwrap();
        assert!(final_frame.swapped);
        assert_eq!(final_frame.split, 6);
        assert!(s.adopt(final_frame.canvas.revision).is_none());
        assert!(s.end_drag(op, 99.).is_none());
        assert_eq!(s.adjust(a.canvas.scope, -1).unwrap().split, 5);
    }
}
