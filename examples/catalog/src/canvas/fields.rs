//! Editor identity and the moving knob are independent of the prism.
use std::sync::{Arc, Mutex};
use whit_canvas::{CanvasFrame, CanvasLayer, Capture, Model, Presenter, Scene, Viewport};

#[derive(Debug, uniffi::Record)]
pub struct FieldsFrame {
    pub canvas: CanvasFrame,
    pub swapped: bool,
    pub show_first: bool,
    pub split: i32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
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
    fields: Fields,
    preview: Option<i32>,
}

impl Model for Session {
    type Key = Fields;
    type Frame = FieldsFrame;

    fn key(&self) -> Fields {
        Fields {
            split: self.preview.unwrap_or(self.fields.split),
            ..self.fields
        }
    }

    fn scene(fields: Fields, v: Viewport) -> Option<Scene> {
        fields.scene(v)
    }

    fn frame(fields: Fields, canvas: CanvasFrame) -> FieldsFrame {
        FieldsFrame {
            canvas,
            swapped: fields.swapped,
            show_first: fields.show_first,
            split: fields.split,
        }
    }

    fn cancel(&mut self) {
        self.preview = None;
    }
}

fn select(press: Capture<Fields>, viewport: Viewport, x: f64) -> Option<i32> {
    let track = viewport.rect(0.14, 0.48, 0.86, 0.52)?;
    if !x.is_finite() {
        return None;
    }
    // A moving knob never becomes the origin of the next measurement.
    Some(
        (0..10)
            .take_while(|&i| {
                x >= press.x + (f64::from(i - press.key.split) + 0.5) * track.width() / 10.
            })
            .count() as i32,
    )
}

#[derive(Default, uniffi::Object)]
pub struct FieldsScreen(Mutex<Presenter<Session>>);

impl FieldsScreen {
    fn presenter(&self) -> std::sync::MutexGuard<'_, Presenter<Session>> {
        self.0.lock().unwrap()
    }
}

whit_canvas::export_lifecycle!(FieldsScreen, FieldsFrame, presenter);

#[uniffi::export]
impl FieldsScreen {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn swap(&self) -> Option<FieldsFrame> {
        let mut s = self.presenter();
        s.model.fields.swapped = !s.model.fields.swapped;
        s.offer()
    }

    pub fn toggle_first(&self) -> Option<FieldsFrame> {
        let mut s = self.presenter();
        s.model.fields.show_first = !s.model.fields.show_first;
        s.offer()
    }

    pub fn reset(&self) -> Option<FieldsFrame> {
        let mut s = self.presenter();
        s.model = Session::default();
        let scope = s.scope() + 1;
        let viewport = s.viewport();
        s.configure(scope, viewport)
    }

    pub fn begin(&self, revision: i64, x: f64, y: f64) -> i64 {
        self.presenter()
            .begin(revision, "divider", x, y)
            .map_or(0, |p| p.operation)
    }

    pub fn drag(&self, operation: i64, revision: i64, x: f64) -> Option<FieldsFrame> {
        if !x.is_finite() {
            return None;
        }
        let mut s = self.presenter();
        let press = s.drag(operation, revision)?;
        s.model.preview = Some(select(press, s.viewport()?, x)?);
        s.offer()
    }

    pub fn end_drag(&self, operation: i64, revision: i64, x: f64) -> Option<FieldsFrame> {
        let mut s = self.presenter();
        let Some(press) = s.drag(operation, revision) else {
            return s.cancel(operation);
        };
        let value = select(press, s.viewport()?, x);
        s.end(operation)?;
        s.model.preview = None;
        if let Some(next) = value {
            s.model.fields.split = next;
        }
        s.offer()
    }

    pub fn adjust(&self, scope: i64, delta: i32) -> Option<FieldsFrame> {
        let mut s = self.presenter();
        if s.scope() != scope || s.captured() || s.viewport().is_none() {
            return None;
        }
        s.model.fields.split = (s.model.fields.split + delta.signum()).clamp(0, 10);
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
        assert!(s.drag(op, a.canvas.revision, 165.).is_none());
        let moved = s.drag(op, a.canvas.revision, 217.).unwrap();
        assert_eq!(moved.split, 7);
        assert!(s.adopt(moved.canvas.revision).is_none());
        assert!(s.drag(op, moved.canvas.revision, 217.).is_none());
        let swapped = s.swap().unwrap();
        assert!(s.end_drag(op, moved.canvas.revision, 191.).is_none());
        let final_frame = s.adopt(swapped.canvas.revision).unwrap();
        assert!(final_frame.swapped);
        assert_eq!(final_frame.split, 6);
        assert!(s.adopt(final_frame.canvas.revision).is_none());
        assert!(s.end_drag(op, final_frame.canvas.revision, 99.).is_none());
        assert_eq!(s.adjust(a.canvas.scope, -1).unwrap().split, 5);
    }
}
