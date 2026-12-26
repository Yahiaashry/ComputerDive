#![forbid(unsafe_code)]

use std::io::Cursor;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::{ColorType, ImageEncoder, Rgb, RgbImage};
use serde_json::{json, Value};
use thiserror::Error;

use crate::config::ImageFormat;
use crate::coordinates::CaptureViewport;
use crate::platform::{self, WindowInfo};

#[derive(Debug, Error)]
pub enum CaptureError {
    #[error("monitor_index={0} out of range (available: 0..={1})")]
    InvalidMonitor(usize, usize),
    #[error("invalid capture region: width and height must be positive")]
    InvalidRegion,
    #[error("platform capture error: {0}")]
    Platform(#[from] platform::PlatformError),
    #[error("failed to construct RGB image buffer")]
    ImageBuffer,
    #[error("image encoding error: {0}")]
    Encode(String),
}

#[derive(Debug, Clone)]
pub struct ScreenshotResult {
    pub image_bytes: Vec<u8>,
    pub mime_type: &'static str,
    pub viewport: CaptureViewport,
    pub cursor_physical: (i32, i32),
    pub cursor_image: (i32, i32),
    pub cursor_normalized: (i32, i32),
    pub active_window: Option<WindowInfo>,
    pub frame_hash: u64,
}

impl ScreenshotResult {
    pub fn base64_data(&self) -> String {
        BASE64.encode(&self.image_bytes)
    }

    /// Ultra-compact token-efficient metadata (~20 tokens instead of ~200).
    pub fn compact_metadata(&self) -> Value {
        let win_title = self
            .active_window
            .as_ref()
            .map(|w| w.title.chars().take(60).collect::<String>())
            .unwrap_or_default();
        json!({
            "img": [self.viewport.image_width, self.viewport.image_height],
            "cur": [self.cursor_image.0, self.cursor_image.1],
            "win": win_title,
        })
    }

    pub fn metadata(&self) -> Value {
        json!({
            "monitor_index": self.viewport.monitor_index,
            "image_width": self.viewport.image_width,
            "image_height": self.viewport.image_height,
            "physical_left": self.viewport.physical_left,
            "physical_top": self.viewport.physical_top,
            "physical_width": self.viewport.physical_width,
            "physical_height": self.viewport.physical_height,
            "scale_x": (self.viewport.scale_x() * 10000.0).round() / 10000.0,
            "scale_y": (self.viewport.scale_y() * 10000.0).round() / 10000.0,
            "cursor": {
                "image": [self.cursor_image.0, self.cursor_image.1],
                "normalized": [self.cursor_normalized.0, self.cursor_normalized.1],
                "physical": [self.cursor_physical.0, self.cursor_physical.1],
            },
            "active_window": self.active_window,
            "mime_type": self.mime_type,
            "size_bytes": self.image_bytes.len(),
        })
    }
}

pub fn capture_screen(
    monitor_index: usize,
    region: Option<(i32, i32, i32, i32)>,
    max_width: u32,
    image_format: ImageFormat,
    jpeg_quality: u8,
    draw_cursor: bool,
    show_grid: bool,
) -> Result<ScreenshotResult, CaptureError> {
    platform::enable_dpi_awareness();

    let (phys_left, phys_top, phys_width, phys_height) = if let Some((l, t, w, h)) = region {
        if w <= 0 || h <= 0 {
            return Err(CaptureError::InvalidRegion);
        }
        (l, t, w, h)
    } else {
        let monitors = platform::list_monitors();
        let mon = monitors
            .get(monitor_index)
            .ok_or_else(|| CaptureError::InvalidMonitor(monitor_index, monitors.len().saturating_sub(1)))?;
        (mon.left, mon.top, mon.width, mon.height)
    };

    let captured = platform::capture_region_rgb(phys_left, phys_top, phys_width, phys_height)?;
    let mut img = RgbImage::from_raw(captured.width, captured.height, captured.rgb)
        .ok_or(CaptureError::ImageBuffer)?;

    if max_width > 0 && img.width() > max_width {
        let scale = f64::from(max_width) / f64::from(img.width());
        let new_h = (f64::from(img.height()) * scale).round().max(1.0) as u32;
        img = image::imageops::resize(&img, max_width, new_h, FilterType::Lanczos3);
    }

    let viewport = CaptureViewport {
        monitor_index,
        physical_left: phys_left,
        physical_top: phys_top,
        physical_width: phys_width,
        physical_height: phys_height,
        image_width: img.width(),
        image_height: img.height(),
    };

    let cursor_physical = platform::get_cursor_position();
    let cursor_image = viewport.physical_to_image(cursor_physical.0, cursor_physical.1);
    let cursor_normalized = viewport.physical_to_normalized(cursor_physical.0, cursor_physical.1);
    let frame_hash = compute_frame_hash(&img);

    if show_grid {
        draw_coordinate_grid(&mut img, 10);
    }
    if draw_cursor {
        draw_cursor_overlay(&mut img, cursor_image.0, cursor_image.1);
    }

    let mut encoded = Vec::new();
    match image_format {
        ImageFormat::Png => {
            let encoder = PngEncoder::new(&mut encoded);
            encoder
                .write_image(img.as_raw(), img.width(), img.height(), ColorType::Rgb8.into())
                .map_err(|e| CaptureError::Encode(e.to_string()))?;
        }
        ImageFormat::Jpeg => {
            let mut cursor = Cursor::new(&mut encoded);
            let encoder = JpegEncoder::new_with_quality(&mut cursor, jpeg_quality.clamp(1, 95));
            encoder
                .write_image(img.as_raw(), img.width(), img.height(), ColorType::Rgb8.into())
                .map_err(|e| CaptureError::Encode(e.to_string()))?;
        }
    }

    Ok(ScreenshotResult {
        image_bytes: encoded,
        mime_type: image_format.mime_type(),
        viewport,
        cursor_physical,
        cursor_image,
        cursor_normalized,
        active_window: platform::get_active_window_info(),
        frame_hash,
    })
}

/// Fast 64-bit FNV-1a visual fingerprint sampled across a 32x18 grid (quantized to ignore minor JPEG/clock noise).
fn compute_frame_hash(img: &RgbImage) -> u64 {
    let w = img.width().max(1);
    let h = img.height().max(1);
    let mut hash: u64 = 0xcbf29ce484222325;
    for gy in 0..18u32 {
        let y = (gy * h) / 18;
        for gx in 0..32u32 {
            let x = (gx * w) / 32;
            let p = img.get_pixel(x, y).0;
            // Quantize each channel to 5 bits so imperceptible 1-2 LSB noise doesn't break dedup
            let q = ((u64::from(p[0] >> 3)) << 10)
                | ((u64::from(p[1] >> 3)) << 5)
                | u64::from(p[2] >> 3);
            hash ^= q;
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

fn blend_pixel(img: &mut RgbImage, x: i32, y: i32, color: [u8; 3], alpha: f32) {
    if x < 0 || y < 0 {
        return;
    }
    let (ux, uy) = (x as u32, y as u32);
    if ux >= img.width() || uy >= img.height() {
        return;
    }
    let dst = img.get_pixel_mut(ux, uy);
    let inv = 1.0 - alpha;
    dst.0[0] = (f32::from(dst.0[0]) * inv + f32::from(color[0]) * alpha).round() as u8;
    dst.0[1] = (f32::from(dst.0[1]) * inv + f32::from(color[1]) * alpha).round() as u8;
    dst.0[2] = (f32::from(dst.0[2]) * inv + f32::from(color[2]) * alpha).round() as u8;
}

fn put_pixel(img: &mut RgbImage, x: i32, y: i32, color: [u8; 3]) {
    if x < 0 || y < 0 {
        return;
    }
    let (ux, uy) = (x as u32, y as u32);
    if ux < img.width() && uy < img.height() {
        img.put_pixel(ux, uy, Rgb(color));
    }
}

/// Draw an OpenAI Computer Use style glowing blue cursor ring + crisp pointer indicator.
fn draw_cursor_overlay(img: &mut RgbImage, cx: i32, cy: i32) {
    if cx < 0 || cy < 0 || cx >= img.width() as i32 || cy >= img.height() as i32 {
        return;
    }
    let blue = [59, 130, 246];
    let light_blue = [96, 165, 250];
    let white = [255, 255, 255];
    let navy = [15, 23, 42];
    let base_r = 12.0f32;

    // Soft glowing blue ring + white inner ring
    for dy in -18..=18 {
        for dx in -18..=18 {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if (d - base_r).abs() <= 1.5 {
                blend_pixel(img, cx + dx, cy + dy, blue, 0.92);
            } else if d > base_r + 1.5 && d <= base_r + 5.0 {
                let a = (1.0 - (d - (base_r + 1.5)) / 3.5).clamp(0.0, 1.0) * 0.45;
                blend_pixel(img, cx + dx, cy + dy, light_blue, a);
            } else if (d - (base_r - 2.0)).abs() <= 0.8 {
                blend_pixel(img, cx + dx, cy + dy, white, 0.85);
            }
        }
    }

    // Crisp OpenAI-style blue pointer arrow with white border anchored at (cx, cy)
    let arrow_rows: [(i32, i32); 13] = [
        (0, 0),
        (0, 1),
        (0, 2),
        (0, 3),
        (0, 4),
        (0, 5),
        (0, 6),
        (0, 7),
        (0, 8),
        (0, 5),
        (0, 3),
        (0, 1),
        (0, 0),
    ];
    for (dy, &(x0, x1)) in arrow_rows.iter().enumerate() {
        let y = cy + dy as i32;
        for dx in (x0 - 1)..=(x1 + 1) {
            if dx < x0 || dx > x1 || dy == 0 || dy == arrow_rows.len() - 1 {
                put_pixel(img, cx + dx, y, white);
            } else if dx == x0 || dx == x1 {
                put_pixel(img, cx + dx, y, navy);
            } else {
                put_pixel(img, cx + dx, y, blue);
            }
        }
    }
}

fn draw_coordinate_grid(img: &mut RgbImage, divisions: u32) {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let step = 1000 / divisions.max(2);
    let cyan = [0, 210, 255];

    for i in 1..divisions {
        let norm = i * step;
        let x = ((f64::from(norm) / 1000.0) * f64::from(w)).round() as i32;
        let y = ((f64::from(norm) / 1000.0) * f64::from(h)).round() as i32;

        for py in 0..h {
            blend_pixel(img, x, py, cyan, 0.35);
        }
        for px in 0..w {
            blend_pixel(img, px, y, cyan, 0.35);
        }

        let label = norm.to_string();
        draw_badge(img, x + 3, 3, &label);
        draw_badge(img, 3, y + 3, &label);
    }
}

fn draw_badge(img: &mut RgbImage, x: i32, y: i32, text: &str) {
    let badge_w = (text.len() as i32) * 5 + 4;
    let badge_h = 9;
    for by in y..(y + badge_h) {
        for bx in x..(x + badge_w) {
            blend_pixel(img, bx, by, [0, 0, 0], 0.65);
        }
    }
    let mut cursor_x = x + 2;
    for ch in text.chars() {
        draw_digit_3x5(img, cursor_x, y + 2, ch, [0, 255, 255]);
        cursor_x += 5;
    }
}

fn draw_digit_3x5(img: &mut RgbImage, x: i32, y: i32, ch: char, color: [u8; 3]) {
    let glyph: [u8; 5] = match ch {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        _ => [0, 0, 0, 0, 0],
    };
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..3 {
            if (bits >> (2 - col)) & 1 == 1 {
                put_pixel(img, x + col, y + row as i32, color);
            }
        }
    }
}
