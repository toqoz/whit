//! The stage of every story. Each app and the page have their own copy of
//! this size: `Story.kt`, `LivePad.h` and `index.html`.

/// The size of the stage in points.
pub const WIDTH: u32 = 320;
pub const HEIGHT: u32 = 192;
/// Both apps render three pixels per point.
pub const SCALE: u32 = 3;
/// The size of every frame, in pixels.
pub const PIXELS: (u32, u32) = (WIDTH * SCALE, HEIGHT * SCALE);
