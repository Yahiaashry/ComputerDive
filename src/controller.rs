#![forbid(unsafe_code)]

use std::thread;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use thiserror::Error;

use crate::capture::{capture_screen, CaptureError, ScreenshotResult};
use crate::config::{ComputerdiveConfig, ImageFormat};
use crate::coordinates::{CaptureViewport, CoordinateError, CoordinateSpace};
use crate::overlay::OverlayHandle;
use crate::platform::{self, MonitorInfo, PlatformError, WindowInfo};
use crate::safety::{SafetyError, SafetyGuard};

#[derive(Debug, Error)]
pub enum ControllerError {
    #[error(transparent)]
    Safety(#[from] SafetyError),
    #[error(transparent)]
    Coordinate(#[from] CoordinateError),
    #[error(transparent)]
    Capture(#[from] CaptureError),
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error("{0}")]
    InvalidInput(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct MouseParams {
    pub action: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub end_x: Option<f64>,
    pub end_y: Option<f64>,
    #[serde(default = "default_button")]
    pub button: String,
    pub keys: Option<Vec<String>>,
    #[serde(default)]
    pub scroll_y: i32,
    #[serde(default)]
    pub scroll_x: i32,
    #[serde(default = "default_duration")]
    pub duration: f64,
    #[serde(default)]
    pub coordinate_space: CoordinateSpace,
    #[serde(default)]
    pub post_screenshot: bool,
    pub post_delay: Option<f64>,
}

fn default_button() -> String {
    "left".into()
}

fn default_duration() -> f64 {
    0.35
}

#[derive(Debug, Clone, Deserialize)]
pub struct KeyboardParams {
    pub action: String,
    pub text: Option<String>,
    pub key: Option<String>,
    pub keys: Option<Vec<String>>,
    #[serde(default = "default_presses")]
    pub presses: u32,
    #[serde(default = "default_interval")]
    pub interval: f64,
    #[serde(default)]
    pub post_screenshot: bool,
    pub post_delay: Option<f64>,
}

fn default_presses() -> u32 {
    1
}

fn default_interval() -> f64 {
    0.01
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum BatchStep {
    Mouse {
        action: String,
        x: Option<f64>,
        y: Option<f64>,
        end_x: Option<f64>,
        end_y: Option<f64>,
        #[serde(default = "default_button")]
        button: String,
        #[serde(default)]
        scroll_y: i32,
        #[serde(default)]
        scroll_x: i32,
        #[serde(default = "default_duration")]
        duration: f64,
        #[serde(default)]
        coordinate_space: CoordinateSpace,
    },
    Keyboard {
        action: String,
        text: Option<String>,
        key: Option<String>,
        keys: Option<Vec<String>>,
        #[serde(default = "default_presses")]
        presses: u32,
        #[serde(default = "default_interval")]
        interval: f64,
    },
    Wait {
        #[serde(default = "default_wait_step")]
        seconds: f64,
    },
}

fn default_wait_step() -> f64 {
    0.5
}

pub struct ComputerController {
    safety: SafetyGuard,
    dpi_mode: &'static str,
    last_viewport: Option<CaptureViewport>,
    last_monitor_index: usize,
    last_frame_hash: Option<u64>,
    overlay: Option<OverlayHandle>,
}

impl ComputerController {
    pub fn new(config: ComputerdiveConfig) -> Self {
        let dpi_mode = platform::enable_dpi_awareness();
        Self {
            safety: SafetyGuard::new(config),
            dpi_mode,
            last_viewport: None,
            last_monitor_index: 1,
            last_frame_hash: None,
            overlay: None,
        }
    }

    pub fn ensure_overlay_active(&mut self) -> Result<(), ControllerError> {
        if self.safety.config().dry_run || !self.safety.config().overlay_enabled {
            return Ok(());
        }
        if let Some(ref ov) = self.overlay {
            if ov.is_escaped() {
                return Err(ControllerError::Safety(SafetyError::UserEscaped));
            }
            return Ok(());
        }
        self.overlay = Some(OverlayHandle::start(self.last_monitor_index));
        // Brief pause so the layered window paints before the first action
        thread::sleep(Duration::from_millis(45));
        Ok(())
    }

    pub fn start_overlay(&mut self, monitor_index: Option<usize>) -> Value {
        let mon = monitor_index.unwrap_or(self.last_monitor_index);
        if let Some(mut old) = self.overlay.take() {
            old.stop();
        }
        self.overlay = Some(OverlayHandle::start(mon));
        thread::sleep(Duration::from_millis(45));
        json!({
            "ok": true,
            "active": true,
            "monitor_index": mon,
            "banner": "Press ESC if you want to leave Computerdive"
        })
    }

    pub fn stop_overlay(&mut self) -> Value {
        let was_active = self.overlay.is_some();
        if let Some(mut ov) = self.overlay.take() {
            ov.stop();
        }
        json!({ "ok": true, "active": false, "was_active": was_active })
    }

    pub fn overlay_status(&self) -> Value {
        match &self.overlay {
            Some(ov) => json!({
                "ok": true,
                "active": !ov.is_escaped(),
                "escaped": ov.is_escaped(),
                "overlay_enabled": self.safety.config().overlay_enabled,
            }),
            None => json!({
                "ok": true,
                "active": false,
                "escaped": false,
                "overlay_enabled": self.safety.config().overlay_enabled,
            }),
        }
    }

    pub fn config(&self) -> &ComputerdiveConfig {
        self.safety.config()
    }

    pub fn dpi_mode(&self) -> &'static str {
        self.dpi_mode
    }

    pub fn safety(&self) -> &SafetyGuard {
        &self.safety
    }

    fn ensure_viewport(&mut self) -> CaptureViewport {
        if let Some(vp) = self.last_viewport {
            return vp;
        }
        let monitors = platform::list_monitors();
        let mon = monitors
            .get(1)
            .or_else(|| monitors.first())
            .cloned()
            .unwrap_or(MonitorInfo {
                index: 0,
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
                is_virtual_desktop: true,
            });
        let vp = CaptureViewport {
            monitor_index: mon.index,
            physical_left: mon.left,
            physical_top: mon.top,
            physical_width: mon.width,
            physical_height: mon.height,
            image_width: mon.width.max(1) as u32,
            image_height: mon.height.max(1) as u32,
        };
        self.last_viewport = Some(vp);
        vp
    }

    pub fn resolve_point(
        &mut self,
        x: f64,
        y: f64,
        space: CoordinateSpace,
    ) -> Result<(i32, i32), ControllerError> {
        let vp = self.ensure_viewport();
        Ok(vp.to_physical(x, y, space)?)
    }

    // ------------------------------------------------------------------
    // Screen Capture
    // ------------------------------------------------------------------
    #[allow(clippy::too_many_arguments)]
    pub fn screenshot(
        &mut self,
        monitor_index: Option<usize>,
        region: Option<[f64; 4]>,
        region_space: CoordinateSpace,
        active_window_only: bool,
        max_width: Option<u32>,
        image_format: Option<ImageFormat>,
        jpeg_quality: Option<u8>,
        draw_cursor: bool,
        show_grid: bool,
    ) -> Result<ScreenshotResult, ControllerError> {
        self.ensure_overlay_active()?;
        let target_monitor = monitor_index.unwrap_or(self.last_monitor_index);

        let phys_region = if let Some([rx, ry, rw, rh]) = region {
            if !rx.is_finite() || !ry.is_finite() || !rw.is_finite() || !rh.is_finite() {
                return Err(ControllerError::InvalidInput(
                    "region values must be finite numbers".into(),
                ));
            }
            if rw <= 0.0 || rh <= 0.0 {
                return Err(ControllerError::InvalidInput(
                    "region width and height must be positive".into(),
                ));
            }
            if region_space == CoordinateSpace::Physical {
                Some((
                    rx.round() as i32,
                    ry.round() as i32,
                    rw.round().max(1.0) as i32,
                    rh.round().max(1.0) as i32,
                ))
            } else {
                let vp = self.ensure_viewport();
                let (x1, y1) = vp.to_physical(rx, ry, region_space)?;
                let (x2, y2) = vp.to_physical(rx + rw, ry + rh, region_space)?;
                Some((
                    x1.min(x2),
                    y1.min(y2),
                    (x2 - x1).abs().max(1),
                    (y2 - y1).abs().max(1),
                ))
            }
        } else if active_window_only {
            platform::get_active_window_info().and_then(|w| {
                if w.width > 32 && w.height > 32 && !w.is_minimized {
                    Some((w.left, w.top, w.width, w.height))
                } else {
                    None
                }
            })
        } else {
            None
        };

        let cfg = self.safety.config();
        let resolved_max_width = max_width.unwrap_or(cfg.default_max_width);
        let resolved_fmt = image_format.unwrap_or(cfg.default_image_format);
        let resolved_quality = jpeg_quality.unwrap_or(cfg.default_jpeg_quality);

        let shot = capture_screen(
            target_monitor,
            phys_region,
            resolved_max_width,
            resolved_fmt,
            resolved_quality,
            draw_cursor,
            show_grid,
        )?;

        self.last_viewport = Some(shot.viewport);
        if region.is_none() && !active_window_only {
            self.last_monitor_index = target_monitor;
        }
        self.safety.audit(
            "screenshot",
            json!({
                "monitor_index": target_monitor,
                "region": phys_region,
                "active_window_only": active_window_only,
                "image_size": [shot.viewport.image_width, shot.viewport.image_height],
            }),
        );
        Ok(shot)
    }

    /// Returns `Some(shot)` if the screen changed (or `force == true`), or `None` if identical to last sent frame.
    pub fn dedup_screenshot(
        &mut self,
        shot: ScreenshotResult,
        force: bool,
    ) -> (Option<ScreenshotResult>, bool) {
        let unchanged = !force
            && self.safety.config().skip_unchanged_screenshots
            && self.last_frame_hash == Some(shot.frame_hash);
        self.last_frame_hash = Some(shot.frame_hash);
        if unchanged {
            (None, true)
        } else {
            (Some(shot), false)
        }
    }

    fn maybe_post_screenshot(
        &mut self,
        post_screenshot: bool,
        post_delay: Option<f64>,
    ) -> Result<(Option<ScreenshotResult>, bool), ControllerError> {
        if !post_screenshot {
            return Ok((None, false));
        }
        let delay_ms = match post_delay {
            Some(s) if s.is_finite() => (s.clamp(0.0, 10.0) * 1000.0).round() as u64,
            _ => self.safety.config().default_post_action_delay_ms,
        };
        if delay_ms > 0 {
            self.sleep_interruptible(Duration::from_millis(delay_ms))?;
        }
        let shot = self.screenshot(
            Some(self.last_monitor_index),
            None,
            CoordinateSpace::Image,
            false,
            None,
            None,
            None,
            true,
            false,
        )?;
        Ok(self.dedup_screenshot(shot, false))
    }

    fn sleep_interruptible(&self, total: Duration) -> Result<(), ControllerError> {
        let start = std::time::Instant::now();
        while start.elapsed() < total {
            if let Some(ref ov) = self.overlay {
                if ov.is_escaped() {
                    return Err(ControllerError::Safety(SafetyError::UserEscaped));
                }
            }
            let remaining = total.saturating_sub(start.elapsed());
            thread::sleep(remaining.min(Duration::from_millis(25)));
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Mouse
    // ------------------------------------------------------------------
    #[allow(clippy::type_complexity)]
    fn validate_mouse_params(
        &mut self,
        p: &MouseParams,
    ) -> Result<(Option<(i32, i32)>, Option<(i32, i32)>), ControllerError> {
        let act = p.action.trim().to_ascii_lowercase();
        let valid_actions = [
            "move",
            "click",
            "left_click",
            "double_click",
            "triple_click",
            "right_click",
            "middle_click",
            "down",
            "up",
            "drag",
            "scroll",
        ];
        if !valid_actions.contains(&act.as_str()) {
            return Err(ControllerError::InvalidInput(format!(
                "unsupported mouse action {:?}; expected one of: {}",
                p.action,
                valid_actions.join(", ")
            )));
        }

        let btn = normalize_button(&p.button);
        if !matches!(btn, "left" | "right" | "middle") {
            return Err(ControllerError::InvalidInput(format!(
                "unsupported mouse button {:?}; expected 'left', 'right', 'middle', or 'wheel'",
                p.button
            )));
        }
        if let Some(ref keys) = p.keys {
            for k in keys {
                platform::resolve_key(k)?;
            }
        }

        let start = match (p.x, p.y) {
            (Some(x), Some(y)) => Some(self.resolve_point(x, y, p.coordinate_space)?),
            (None, None) => None,
            _ => {
                return Err(ControllerError::InvalidInput(
                    "provide both x and y, or omit both".into(),
                ))
            }
        };

        let end = match (p.end_x, p.end_y) {
            (Some(ex), Some(ey)) => Some(self.resolve_point(ex, ey, p.coordinate_space)?),
            (None, None) => None,
            _ => {
                return Err(ControllerError::InvalidInput(
                    "provide both end_x and end_y, or omit both".into(),
                ))
            }
        };

        if act == "move" && start.is_none() {
            return Err(ControllerError::InvalidInput("mouse move requires x and y".into()));
        }
        if act == "drag" && (start.is_none() || end.is_none()) {
            return Err(ControllerError::InvalidInput(
                "mouse drag requires x, y, end_x, and end_y".into(),
            ));
        }
        if !p.duration.is_finite() || p.duration < 0.0 || p.duration > 15.0 {
            return Err(ControllerError::InvalidInput(
                "duration must be between 0.0 and 15.0 seconds".into(),
            ));
        }

        Ok((start, end))
    }

    pub fn mouse(
        &mut self,
        params: MouseParams,
    ) -> Result<(Value, Option<ScreenshotResult>), ControllerError> {
        self.ensure_overlay_active()?;
        self.safety.check_failsafe()?;
        let (phys_xy, phys_end_xy) = self.validate_mouse_params(&params)?;
        self.safety.check_and_record_rate()?;

        let act = params.action.trim().to_ascii_lowercase();
        let btn = normalize_button(&params.button).to_string();
        let dry_run = self.safety.config().dry_run;
        let mod_keys = params.keys.clone().unwrap_or_default();

        if !dry_run {
            // Press OpenAI-style modifier keys (e.g. Shift+click) before mouse action
            for k in &mod_keys {
                platform::key_down(k)?;
            }
            let exec_res: Result<(), ControllerError> = (|| {
                match act.as_str() {
                    "move" => {
                        let (px, py) = phys_xy.ok_or_else(|| {
                            ControllerError::InvalidInput("mouse move requires x and y".into())
                        })?;
                        platform::mouse_move_physical(px, py)?;
                        if let Some(ref ov) = self.overlay {
                            ov.notify_cursor(px, py, false);
                        }
                    }
                    "click" | "left_click" => {
                        let (px, py) = phys_xy.unwrap_or_else(platform::get_cursor_position);
                        if let Some(ref ov) = self.overlay {
                            ov.notify_cursor(px, py, true);
                        }
                        platform::mouse_click_physical(px, py, &btn, 1)?;
                    }
                    "double_click" => {
                        let (px, py) = phys_xy.unwrap_or_else(platform::get_cursor_position);
                        if let Some(ref ov) = self.overlay {
                            ov.notify_cursor(px, py, true);
                        }
                        platform::mouse_click_physical(px, py, &btn, 2)?;
                    }
                    "triple_click" => {
                        let (px, py) = phys_xy.unwrap_or_else(platform::get_cursor_position);
                        if let Some(ref ov) = self.overlay {
                            ov.notify_cursor(px, py, true);
                        }
                        platform::mouse_click_physical(px, py, &btn, 3)?;
                    }
                    "right_click" => {
                        let (px, py) = phys_xy.unwrap_or_else(platform::get_cursor_position);
                        if let Some(ref ov) = self.overlay {
                            ov.notify_cursor(px, py, true);
                        }
                        platform::mouse_click_physical(px, py, "right", 1)?;
                    }
                    "middle_click" => {
                        let (px, py) = phys_xy.unwrap_or_else(platform::get_cursor_position);
                        if let Some(ref ov) = self.overlay {
                            ov.notify_cursor(px, py, true);
                        }
                        platform::mouse_click_physical(px, py, "middle", 1)?;
                    }
                    "down" => {
                        if let Some((px, py)) = phys_xy {
                            platform::mouse_move_physical(px, py)?;
                            if let Some(ref ov) = self.overlay {
                                ov.notify_cursor(px, py, true);
                            }
                        }
                        platform::mouse_button(&btn, "down")?;
                    }
                    "up" => {
                        if let Some((px, py)) = phys_xy {
                            platform::mouse_move_physical(px, py)?;
                            if let Some(ref ov) = self.overlay {
                                ov.notify_cursor(px, py, false);
                            }
                        }
                        platform::mouse_button(&btn, "up")?;
                    }
                    "drag" => {
                        let (sx, sy) = phys_xy.ok_or_else(|| {
                            ControllerError::InvalidInput("drag requires x, y".into())
                        })?;
                        let (ex, ey) = phys_end_xy.ok_or_else(|| {
                            ControllerError::InvalidInput("drag requires end_x, end_y".into())
                        })?;
                        let failsafe_enabled = self.safety.config().failsafe_enabled;
                        let corner_px = self.safety.config().failsafe_corner_px;
                        let overlay_ref = self.overlay.as_ref();
                        platform::mouse_drag_physical(sx, sy, ex, ey, &btn, params.duration, || {
                            if let Some(ov) = overlay_ref {
                                if ov.is_escaped() {
                                    return Err("User pressed Escape to leave Computerdive".into());
                                }
                            }
                            if failsafe_enabled {
                                let (cx, cy) = platform::get_cursor_position();
                                if cx >= 0 && cx <= corner_px && cy >= 0 && cy <= corner_px {
                                    return Err(format!(
                                        "Computerdive failsafe triggered mid-drag at ({cx}, {cy})"
                                    ));
                                }
                            }
                            Ok(())
                        })
                        .map_err(ControllerError::InvalidInput)?;
                    }
                    "scroll" => {
                        platform::mouse_scroll(params.scroll_y, params.scroll_x, phys_xy)?;
                    }
                    _ => {
                        return Err(ControllerError::InvalidInput(format!(
                            "unsupported mouse action {:?}",
                            params.action
                        )))
                    }
                }
                Ok(())
            })();
            // Always release modifier keys in reverse order, even if the mouse action failed
            for k in mod_keys.iter().rev() {
                let _ = platform::key_up(k);
            }
            exec_res?;
        }

        let final_pos = phys_xy.unwrap_or_else(platform::get_cursor_position);
        let mut info = json!({
            "ok": true,
            "action": act,
            "coordinate_space": params.coordinate_space.as_str(),
            "physical": [final_pos.0, final_pos.1],
            "dry_run": dry_run,
        });
        if let Some((ex, ey)) = phys_end_xy {
            info["physical_end"] = json!([ex, ey]);
        }
        if act == "scroll" {
            info["scroll_y"] = json!(params.scroll_y);
            info["scroll_x"] = json!(params.scroll_x);
        }

        self.safety.audit("mouse", info.clone());
        let (shot, unchanged) = self.maybe_post_screenshot(params.post_screenshot, params.post_delay)?;
        if self.safety.config().compact_responses {
            let mut compact = json!({ "ok": true });
            if unchanged {
                compact["unchanged"] = json!(true);
            }
            if dry_run {
                compact["dry_run"] = json!(true);
            }
            return Ok((compact, shot));
        }
        if unchanged {
            info["unchanged"] = json!(true);
        }
        Ok((info, shot))
    }

    // ------------------------------------------------------------------
    // Keyboard
    // ------------------------------------------------------------------
    fn validate_keyboard_params(&self, p: &KeyboardParams) -> Result<Option<Vec<String>>, ControllerError> {
        let act = p.action.trim().to_ascii_lowercase();
        match act.as_str() {
            "type" => {
                let text = p.text.as_deref().ok_or_else(|| {
                    ControllerError::InvalidInput("keyboard type requires 'text'".into())
                })?;
                self.safety.validate_text(text)?;
                Ok(None)
            }
            "press" | "key_down" | "key_up" => {
                let key = p.key.as_deref().ok_or_else(|| {
                    ControllerError::InvalidInput(format!("keyboard {act} requires 'key'"))
                })?;
                platform::resolve_key(key)?;
                Ok(None)
            }
            "hotkey" => {
                let chord: Vec<String> = if let Some(ref keys) = p.keys {
                    keys.clone()
                } else if let Some(ref k) = p.key {
                    k.split('+')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                } else {
                    Vec::new()
                };
                self.safety.validate_hotkey(&chord)?;
                Ok(Some(chord))
            }
            _ => Err(ControllerError::InvalidInput(format!(
                "unsupported keyboard action {:?}; expected 'type', 'press', 'hotkey', 'key_down', or 'key_up'",
                p.action
            ))),
        }
    }

    pub fn keyboard(
        &mut self,
        params: KeyboardParams,
    ) -> Result<(Value, Option<ScreenshotResult>), ControllerError> {
        self.ensure_overlay_active()?;
        self.safety.check_failsafe()?;
        let validated_chord = self.validate_keyboard_params(&params)?;
        self.safety.check_and_record_rate()?;

        let act = params.action.trim().to_ascii_lowercase();
        let dry_run = self.safety.config().dry_run;
        let interval_ms = if params.interval.is_finite() {
            (params.interval.clamp(0.0, 2.0) * 1000.0).round() as u64
        } else {
            10
        };

        if !dry_run {
            if let Some(ref ov) = self.overlay {
                ov.notify_activity();
            }
            match act.as_str() {
                "type" => {
                    if let Some(ref text) = params.text {
                        platform::type_unicode_text(text, interval_ms)?;
                    }
                }
                "press" => {
                    if let Some(ref key) = params.key {
                        platform::press_key(key, params.presses.clamp(1, 50), interval_ms)?;
                    }
                }
                "hotkey" => {
                    if let Some(ref chord) = validated_chord {
                        platform::press_hotkey(chord)?;
                    }
                }
                "key_down" => {
                    if let Some(ref key) = params.key {
                        platform::key_down(key)?;
                    }
                }
                "key_up" => {
                    if let Some(ref key) = params.key {
                        platform::key_up(key)?;
                    }
                }
                _ => {}
            }
        }

        let audit_text = params.text.as_ref().map(|t| {
            if self.safety.config().mask_typed_text_in_audit {
                format!("<masked:{} chars>", t.chars().count())
            } else {
                t.clone()
            }
        });

        let info = json!({
            "ok": true,
            "action": act,
            "key": params.key,
            "keys": validated_chord,
            "text_length": params.text.as_ref().map(|t| t.chars().count()),
            "dry_run": dry_run,
        });

        self.safety.audit(
            "keyboard",
            json!({
                "action": act,
                "key": params.key,
                "keys": validated_chord,
                "text": audit_text,
            }),
        );

        let (shot, unchanged) = self.maybe_post_screenshot(params.post_screenshot, params.post_delay)?;
        if self.safety.config().compact_responses {
            let mut compact = json!({ "ok": true });
            if unchanged {
                compact["unchanged"] = json!(true);
            }
            if dry_run {
                compact["dry_run"] = json!(true);
            }
            return Ok((compact, shot));
        }
        Ok((info, shot))
    }

    // ------------------------------------------------------------------
    // Wait & Pre-Flight Validated Batch
    // ------------------------------------------------------------------
    pub fn wait(
        &mut self,
        seconds: f64,
        post_screenshot: bool,
    ) -> Result<(Value, Option<ScreenshotResult>), ControllerError> {
        self.ensure_overlay_active()?;
        let max_s = self.safety.config().max_wait_seconds;
        let capped = if seconds.is_finite() {
            seconds.clamp(0.0, max_s)
        } else {
            1.0
        };
        if capped > 0.0 {
            self.sleep_interruptible(Duration::from_secs_f64(capped))?;
        }
        let info = json!({ "ok": true, "waited_seconds": capped });
        self.safety.audit("wait", info.clone());
        let (shot, unchanged) = if post_screenshot {
            let s = self.screenshot(
                Some(self.last_monitor_index),
                None,
                CoordinateSpace::Image,
                false,
                None,
                None,
                None,
                true,
                false,
            )?;
            self.dedup_screenshot(s, false)
        } else {
            (None, false)
        };
        if self.safety.config().compact_responses {
            let mut compact = json!({ "ok": true });
            if unchanged {
                compact["unchanged"] = json!(true);
            }
            return Ok((compact, shot));
        }
        Ok((info, shot))
    }

    /// Pre-flight validates EVERY step before executing step 0 so a malformed later step
    /// never leaves earlier actions half-executed.
    pub fn execute_batch(
        &mut self,
        steps: Vec<BatchStep>,
        post_screenshot: bool,
        post_delay: Option<f64>,
    ) -> Result<(Value, Option<ScreenshotResult>), ControllerError> {
        self.safety.validate_batch_size(steps.len())?;
        self.safety.check_failsafe()?;

        // Phase 1: 100% pre-flight validation BEFORE touching the OS
        for (idx, step) in steps.iter().enumerate() {
            match step {
                BatchStep::Mouse {
                    action,
                    x,
                    y,
                    end_x,
                    end_y,
                    button,
                    scroll_y,
                    scroll_x,
                    duration,
                    coordinate_space,
                } => {
                    let mp = MouseParams {
                        action: action.clone(),
                        x: *x,
                        y: *y,
                        end_x: *end_x,
                        end_y: *end_y,
                        button: button.clone(),
                        keys: None,
                        scroll_y: *scroll_y,
                        scroll_x: *scroll_x,
                        duration: *duration,
                        coordinate_space: *coordinate_space,
                        post_screenshot: false,
                        post_delay: None,
                    };
                    self.validate_mouse_params(&mp).map_err(|e| {
                        ControllerError::InvalidInput(format!("batch step {idx} invalid: {e}"))
                    })?;
                }
                BatchStep::Keyboard {
                    action,
                    text,
                    key,
                    keys,
                    presses,
                    interval,
                } => {
                    let kp = KeyboardParams {
                        action: action.clone(),
                        text: text.clone(),
                        key: key.clone(),
                        keys: keys.clone(),
                        presses: *presses,
                        interval: *interval,
                        post_screenshot: false,
                        post_delay: None,
                    };
                    self.validate_keyboard_params(&kp).map_err(|e| {
                        ControllerError::InvalidInput(format!("batch step {idx} invalid: {e}"))
                    })?;
                }
                BatchStep::Wait { seconds } => {
                    if !seconds.is_finite() || *seconds < 0.0 {
                        return Err(ControllerError::InvalidInput(format!(
                            "batch step {idx} invalid wait seconds"
                        )));
                    }
                }
            }
        }

        // Phase 2: Execute validated steps sequentially
        let mut results = Vec::with_capacity(steps.len());
        for (idx, step) in steps.into_iter().enumerate() {
            match step {
                BatchStep::Mouse {
                    action,
                    x,
                    y,
                    end_x,
                    end_y,
                    button,
                    scroll_y,
                    scroll_x,
                    duration,
                    coordinate_space,
                } => {
                    let (res, _) = self.mouse(MouseParams {
                        action,
                        x,
                        y,
                        end_x,
                        end_y,
                        button,
                        keys: None,
                        scroll_y,
                        scroll_x,
                        duration,
                        coordinate_space,
                        post_screenshot: false,
                        post_delay: None,
                    })?;
                    results.push(json!({ "step": idx, "type": "mouse", "result": res }));
                }
                BatchStep::Keyboard {
                    action,
                    text,
                    key,
                    keys,
                    presses,
                    interval,
                } => {
                    let (res, _) = self.keyboard(KeyboardParams {
                        action,
                        text,
                        key,
                        keys,
                        presses,
                        interval,
                        post_screenshot: false,
                        post_delay: None,
                    })?;
                    results.push(json!({ "step": idx, "type": "keyboard", "result": res }));
                }
                BatchStep::Wait { seconds } => {
                    let (res, _) = self.wait(seconds, false)?;
                    results.push(json!({ "step": idx, "type": "wait", "result": res }));
                }
            }
        }

        let steps_executed = results.len();
        let (shot, unchanged) = self.maybe_post_screenshot(post_screenshot, post_delay)?;
        if self.safety.config().compact_responses {
            let mut compact = json!({ "ok": true, "n": steps_executed });
            if unchanged {
                compact["unchanged"] = json!(true);
            }
            return Ok((compact, shot));
        }
        let summary = json!({
            "ok": true,
            "steps_executed": steps_executed,
            "results": results,
        });
        Ok((summary, shot))
    }

    // ------------------------------------------------------------------
    // Displays, Windows, Clipboard
    // ------------------------------------------------------------------
    pub fn list_monitors(&self) -> Vec<MonitorInfo> {
        platform::list_monitors()
    }

    pub fn list_windows(&self, title_filter: Option<&str>) -> Vec<WindowInfo> {
        platform::list_visible_windows(title_filter)
    }

    pub fn get_active_window(&self) -> Option<WindowInfo> {
        platform::get_active_window_info()
    }

    pub fn window_action(
        &self,
        action: &str,
        hwnd: Option<isize>,
        title_contains: Option<&str>,
    ) -> Result<Value, ControllerError> {
        let act = action.trim().to_ascii_lowercase();
        let mut target_hwnd = hwnd;
        let mut matched_title = None;

        if target_hwnd.is_none() {
            if let Some(needle) = title_contains {
                let matches = platform::list_visible_windows(Some(needle));
                if let Some(first) = matches.first() {
                    target_hwnd = Some(first.hwnd);
                    matched_title = Some(first.title.clone());
                } else {
                    return Ok(json!({
                        "ok": false,
                        "error": format!("No visible window matching {needle:?}"),
                    }));
                }
            }
        }

        let hwnd_val = target_hwnd.ok_or_else(|| {
            ControllerError::InvalidInput("provide either 'hwnd' or 'title_contains'".into())
        })?;

        let dry_run = self.safety.config().dry_run;
        let ok = if dry_run {
            true
        } else {
            match act.as_str() {
                "focus" => platform::focus_window(hwnd_val),
                "minimize" => platform::minimize_window(hwnd_val),
                "maximize" => platform::maximize_window(hwnd_val),
                "restore" => platform::restore_window(hwnd_val),
                _ => {
                    return Err(ControllerError::InvalidInput(format!(
                        "unsupported window action {action:?}"
                    )))
                }
            }
        };

        let info = json!({
            "ok": ok,
            "action": act,
            "hwnd": hwnd_val,
            "title": matched_title,
            "dry_run": dry_run,
        });
        self.safety.audit("window", info.clone());
        Ok(info)
    }

    pub fn clipboard_read(&self) -> Result<Value, ControllerError> {
        let text = platform::get_clipboard_text()?;
        Ok(json!({
            "ok": true,
            "length": text.chars().count(),
            "text": text,
        }))
    }

    pub fn clipboard_write(&self, text: &str) -> Result<Value, ControllerError> {
        if text.contains('\0') {
            return Err(ControllerError::InvalidInput(
                "NUL character is not permitted in clipboard text".into(),
            ));
        }
        let dry_run = self.safety.config().dry_run;
        if !dry_run {
            platform::set_clipboard_text(text)?;
        }
        let info = json!({
            "ok": true,
            "length": text.chars().count(),
            "dry_run": dry_run,
        });
        self.safety.audit("clipboard_write", info.clone());
        Ok(info)
    }
}

fn normalize_button(raw: &str) -> &str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" => "left",
        "right" => "right",
        "middle" | "wheel" => "middle",
        _ => "invalid",
    }
}
