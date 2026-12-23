//! A convex, brilliant-cut stone. Hosts only have to fill the visible triangles.
use std::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct CanvasTriangle {
    pub ax: f32,
    pub ay: f32,
    pub bx: f32,
    pub by: f32,
    pub cx: f32,
    pub cy: f32,
    pub argb: u32,
}

type Point = [f64; 3];

// Broad mint and blue lights on the crown, tighter reflections below the belt.
fn shade([a, b, c]: [Point; 3]) -> u32 {
    let [x, y, z] = std::array::from_fn(|i| b[i] - a[i]);
    let [u, v, w] = std::array::from_fn(|i| c[i] - a[i]);
    let [x, y, z] = [y * w - z * v, z * u - x * w, x * v - y * u];
    let len = (x * x + y * y + z * z).sqrt();
    let (x, y, z) = (x / len, y / len, z / len);
    let (mint, blue) = if y > 0. {
        (
            (-0.48 * x + 0.73 * y - 0.49 * z).max(0.).powi(24),
            (0.46 * x + 0.70 * y - 0.55 * z).max(0.).powi(21),
        )
    } else {
        (
            (-0.60 * x - 0.59 * y - 0.54 * z).max(0.).powi(4),
            (0.62 * x - 0.50 * y - 0.61 * z).max(0.).powi(4),
        )
    };
    let glint = (-0.3 * x - 0.90 * y - 0.32 * z).max(0.).powi(32)
        + (0.74 * x - 0.45 * y - 0.50 * z).max(0.).powi(49);
    let rgb = |base: f64, a: f64, b: f64| (base + mint * a + blue * b + glint * 220.) as u8;
    u32::from_be_bytes([
        255,
        rgb(10., 109., 122.),
        rgb(65., 216., 129.),
        rgb(103., 117., 206.),
    ])
}

pub(super) fn project(angle: f64, aspect: f64) -> Vec<CanvasTriangle> {
    if !angle.is_finite() || !aspect.is_finite() || aspect <= 0. {
        return vec![];
    }
    const SIDES: usize = 9;
    let (sin, cos) = angle.sin_cos();
    let (tilt, level) = 0.28f64.sin_cos();
    let vertex = |r: f64, y: f64, i: f64| {
        let (s, c) = (i * TAU / SIDES as f64).sin_cos();
        let (x, z) = (s * r, -0.80 * c * r);
        let (x, z) = (x * cos - z * sin, x * sin + z * cos);
        [x, y * level - z * tilt, y * tilt + z * level]
    };
    // Perspective from z = -4. Fit the same physical size in x and y.
    let scale = 0.276_f64.min(0.35 * aspect);
    let screen = |[x, y, z]: Point| {
        let k = scale / (1. + z / 4.);
        ((0.5 + k * x / aspect) as f32, (0.33 + k * y) as f32)
    };
    let mut mesh = Vec::with_capacity(2 * SIDES);
    let mut face = |a, b, c| {
        let (ax, ay) = screen(a);
        let (bx, by) = screen(b);
        let (cx, cy) = screen(c);
        // A convex solid has no overlapping front faces. Reject back faces and
        // edges after projection at the precision used by both hosts.
        if (bx - ax) * (cy - ay) < (by - ay) * (cx - ax) {
            mesh.push(CanvasTriangle {
                ax,
                ay,
                bx,
                by,
                cx,
                cy,
                argb: shade([a, b, c]),
            });
        }
    };
    let top = vertex(0., -0.82, 0.);
    let tip = vertex(0., 1.10, 0.);
    let ring: [(Point, Point); SIDES] = std::array::from_fn(|i| {
        let t = i as f64;
        (vertex(0.62, -0.68, t), vertex(1., -0.16, t + 0.5))
    });
    for (i, &(crown, belt)) in ring.iter().enumerate() {
        let (next_crown, next_belt) = ring[(i + 1) % SIDES];
        face(top, crown, next_crown);
        face(crown, belt, next_crown);
        face(next_crown, belt, next_belt);
        face(belt, tip, next_belt);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_facets_fit_the_panel_and_leave_both_ends_of_the_stripe_clear() {
        for aspect in [0.25, 0.75, 1., 1.25, 2., 4.] {
            for degree in 0..360 {
                let mesh = project(f64::from(degree).to_radians(), aspect);
                assert!((1..=20).contains(&mesh.len()));
                for t in mesh {
                    assert!((t.bx - t.ax) * (t.cy - t.ay) < (t.by - t.ay) * (t.cx - t.ax));
                    for (x, y) in [(t.ax, t.ay), (t.bx, t.by), (t.cx, t.cy)] {
                        assert!(x > 0.1 && x < 0.9 && (0.04..0.62).contains(&y));
                    }
                }
            }
        }
    }

    #[test]
    fn poses_are_repeatable_and_keep_their_shape_and_highlights() {
        for step in 0..12 {
            let angle = TAU * f64::from(step) / 12.;
            let mesh = project(angle, 1.);
            assert_eq!(mesh, project(angle, 1.));
            assert_ne!(mesh, project(angle + TAU / 12., 1.));
            let wide = project(angle, 2.);
            assert_eq!(mesh.len(), wide.len());
            let mut light = 0;
            let mut dark = 765;
            for (t, w) in mesh.iter().zip(wide) {
                assert!((t.ax - 0.5 - 2. * (w.ax - 0.5)).abs() < 1e-6);
                assert_eq!((t.ay, t.argb), (w.ay, w.argb));
                let [a, r, g, b] = t.argb.to_be_bytes();
                assert_eq!(a, 255);
                let sum = u16::from(r) + u16::from(g) + u16::from(b);
                light = light.max(sum);
                dark = dark.min(sum);
            }
            assert!(light - dark > 250);
        }
    }

    #[test]
    fn invalid_views_are_empty() {
        for bad in [f64::INFINITY, f64::NAN, f64::NEG_INFINITY] {
            assert!(project(bad, 1.).is_empty());
            assert!(project(0., bad).is_empty());
        }
        assert!(project(0., 0.).is_empty());
        assert!(project(0., -1.).is_empty());
    }
}
