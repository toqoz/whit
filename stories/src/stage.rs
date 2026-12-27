//! The stage of every story, which `stories.toml` can set for the session.
//! The launcher passes it to both apps and to the page when they start.
use anyhow::{Result, bail, ensure};

/// Both apps render three pixels per point.
pub const SCALE: u32 = 3;

/// The size of the stage in points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    pub width: u32,
    pub height: u32,
}

impl Default for Stage {
    fn default() -> Self {
        Self {
            width: 320,
            height: 192,
        }
    }
}

/// The smallest stage. The position pad of the samples needs some room.
pub const MIN: Stage = Stage {
    width: 64,
    height: 64,
};

/// The largest stage. It fills the display of apksim, 360 × 640 dp, and in
/// the center of an iPhone 17, 402 × 874 pt, it stays clear of the status
/// bar. The emulator gets a display that fits.
pub const MAX: Stage = Stage {
    width: 360,
    height: 640,
};

impl Stage {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let fits = |value: u32, min: u32, max: u32| (min..=max).contains(&value);
        ensure!(
            fits(width, MIN.width, MAX.width) && fits(height, MIN.height, MAX.height),
            "the stage {width} × {height} is outside {} × {} to {} × {} points",
            MIN.width,
            MIN.height,
            MAX.width,
            MAX.height
        );
        Ok(Self { width, height })
    }

    /// A size such as `240x400`.
    pub fn parse(text: &str) -> Result<Self> {
        let parsed = text
            .split_once('x')
            .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)));
        let Some((width, height)) = parsed else {
            bail!("expected a stage such as 240x400, not {text:?}");
        };
        Self::new(width, height)
    }

    /// The size of every frame, in pixels.
    pub fn pixels(self) -> (u32, u32) {
        (self.width * SCALE, self.height * SCALE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_stays_within_the_displays() {
        assert_eq!(Stage::default().pixels(), (960, 576));
        assert_eq!(
            Stage::parse("240x400").unwrap(),
            Stage::new(240, 400).unwrap()
        );
        assert!(Stage::new(360, 640).is_ok() && Stage::new(64, 64).is_ok());
        for text in [
            "361x640", "360x641", "63x100", "100x0", "240", "240x", "x400", "-1x400",
        ] {
            assert!(Stage::parse(text).is_err(), "{text}");
        }
    }
}
