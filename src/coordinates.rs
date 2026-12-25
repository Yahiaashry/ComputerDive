#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoordinateError {
    #[error("coordinate values must be finite numbers (got x={0}, y={1})")]
    NonFinite(f64, f64),
    #[error("unsupported coordinate_space: {0:?} (expected 'image', 'normalized', or 'physical')")]
    UnsupportedSpace(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CoordinateSpace {
    #[default]
    Image,
    Normalized,
    Physical,
}

impl CoordinateSpace {
    pub fn parse(raw: &str) -> Result<Self, CoordinateError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "image" => Ok(Self::Image),
            "normalized" => Ok(Self::Normalized),
            "physical" => Ok(Self::Physical),
            other => Err(CoordinateError::UnsupportedSpace(other.to_string())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Normalized => "normalized",
            Self::Physical => "physical",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureViewport {
    pub monitor_index: usize,
    pub physical_left: i32,
    pub physical_top: i32,
    pub physical_width: i32,
    pub physical_height: i32,
    pub image_width: u32,
    pub image_height: u32,
}

impl CaptureViewport {
    pub fn scale_x(&self) -> f64 {
        f64::from(self.physical_width.max(1)) / f64::from(self.image_width.max(1))
    }

    pub fn scale_y(&self) -> f64 {
        f64::from(self.physical_height.max(1)) / f64::from(self.image_height.max(1))
    }

    /// Map coordinates from `image`, `normalized` (0..1000), or `physical` space to OS physical pixels.
    pub fn to_physical(
        &self,
        x: f64,
        y: f64,
        space: CoordinateSpace,
    ) -> Result<(i32, i32), CoordinateError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(CoordinateError::NonFinite(x, y));
        }

        let (px, py) = match space {
            CoordinateSpace::Physical => (x.round() as i32, y.round() as i32),
            CoordinateSpace::Normalized => {
                let cx = x.clamp(0.0, 1000.0);
                let cy = y.clamp(0.0, 1000.0);
                let span_x = f64::from((self.physical_width - 1).max(1));
                let span_y = f64::from((self.physical_height - 1).max(1));
                let px = f64::from(self.physical_left) + (cx / 1000.0) * span_x;
                let py = f64::from(self.physical_top) + (cy / 1000.0) * span_y;
                (px.round() as i32, py.round() as i32)
            }
            CoordinateSpace::Image => {
                let cx = x.clamp(0.0, f64::from(self.image_width));
                let cy = y.clamp(0.0, f64::from(self.image_height));
                let px = f64::from(self.physical_left) + cx * self.scale_x();
                let py = f64::from(self.physical_top) + cy * self.scale_y();
                (px.round() as i32, py.round() as i32)
            }
        };

        Ok((px, py))
    }

    pub fn physical_to_image(&self, phys_x: i32, phys_y: i32) -> (i32, i32) {
        let ix = f64::from(phys_x - self.physical_left) / self.scale_x();
        let iy = f64::from(phys_y - self.physical_top) / self.scale_y();
        (ix.round() as i32, iy.round() as i32)
    }

    pub fn physical_to_normalized(&self, phys_x: i32, phys_y: i32) -> (i32, i32) {
        let span_x = f64::from((self.physical_width - 1).max(1));
        let span_y = f64::from((self.physical_height - 1).max(1));
        let nx = (f64::from(phys_x - self.physical_left) / span_x) * 1000.0;
        let ny = (f64::from(phys_y - self.physical_top) / span_y) * 1000.0;
        (
            (nx.round() as i32).clamp(0, 1000),
            (ny.round() as i32).clamp(0, 1000),
        )
    }
}

/// Convert physical screen coordinates into Win32 `SendInput` `MOUSEEVENTF_VIRTUALDESK` 0..=65535 space.
pub fn physical_to_win32_absolute(
    phys_x: i32,
    phys_y: i32,
    virtual_left: i32,
    virtual_top: i32,
    virtual_width: i32,
    virtual_height: i32,
) -> (i32, i32) {
    let denom_x = i64::from((virtual_width - 1).max(1));
    let denom_y = i64::from((virtual_height - 1).max(1));
    let num_x = i64::from(phys_x - virtual_left) * 65535;
    let num_y = i64::from(phys_y - virtual_top) * 65535;
    let abs_x = ((num_x as f64) / (denom_x as f64)).round() as i32;
    let abs_y = ((num_y as f64) / (denom_y as f64)).round() as i32;
    (abs_x.clamp(0, 65535), abs_y.clamp(0, 65535))
}
