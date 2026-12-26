//! Cross-platform OS abstraction layer for Computerdive.
//! Dispatches to native Win32 (Windows), CoreGraphics/AppKit (macOS), or X11/Wayland (Linux).

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
use self::windows as imp;

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
use self::macos as imp;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
use self::linux as imp;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("input injection sent {sent}/{expected} events (may be blocked by OS permissions or elevated window)")]
    InputPartial { sent: u32, expected: u32 },
    #[error("unsupported mouse button/action: {0}/{1}")]
    UnsupportedMouseButton(String, String),
    #[error("unknown key name: {0:?}")]
    UnknownKey(String),
    #[error("screen capture failed: {0}")]
    CaptureFailed(String),
    #[error("clipboard error: {0}")]
    ClipboardFailed(String),
    #[error("input injection failed: {0}")]
    InputFailed(String),
    #[error("platform feature unavailable: {0}")]
    Unavailable(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    pub is_virtual_desktop: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub pid: u32,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub is_minimized: bool,
    pub is_foreground: bool,
}

/// Raw RGB8 image returned by the platform screen capture backend.
/// `width` and `height` are the actual pixel dimensions of `rgb` (which on Retina macOS
/// displays may be 2x the logical point dimensions).
#[derive(Debug, Clone)]
pub struct CapturedImage {
    pub rgb: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub fn platform_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "windows"
    }
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(target_os = "linux")]
    {
        "linux"
    }
}

pub fn enable_dpi_awareness() -> &'static str {
    imp::enable_dpi_awareness()
}

pub fn get_virtual_screen_rect() -> (i32, i32, i32, i32) {
    imp::get_virtual_screen_rect()
}

pub fn get_cursor_position() -> (i32, i32) {
    imp::get_cursor_position()
}

pub fn is_escape_key_down() -> bool {
    imp::is_escape_key_down()
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    imp::list_monitors()
}

pub fn capture_region_rgb(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<CapturedImage, PlatformError> {
    imp::capture_region_rgb(left, top, width, height)
}

pub fn mouse_move_physical(phys_x: i32, phys_y: i32) -> Result<(), PlatformError> {
    imp::mouse_move_physical(phys_x, phys_y)
}

pub fn mouse_button(button: &str, action: &str) -> Result<(), PlatformError> {
    imp::mouse_button(button, action)
}

pub fn mouse_click_physical(
    phys_x: i32,
    phys_y: i32,
    button: &str,
    clicks: u32,
) -> Result<(), PlatformError> {
    imp::mouse_click_physical(phys_x, phys_y, button, clicks)
}

pub fn mouse_drag_physical<F>(
    start_x: i32,
    start_y: i32,
    end_x: i32,
    end_y: i32,
    button: &str,
    duration_secs: f64,
    step_guard: F,
) -> Result<(), String>
where
    F: FnMut() -> Result<(), String>,
{
    imp::mouse_drag_physical(start_x, start_y, end_x, end_y, button, duration_secs, step_guard)
}

pub fn mouse_scroll(
    delta_y: i32,
    delta_x: i32,
    phys_pos: Option<(i32, i32)>,
) -> Result<(), PlatformError> {
    imp::mouse_scroll(delta_y, delta_x, phys_pos)
}

pub fn resolve_key(key: &str) -> Result<u32, PlatformError> {
    imp::resolve_key(key)
}

pub fn key_down(key: &str) -> Result<(), PlatformError> {
    imp::key_down(key)
}

pub fn key_up(key: &str) -> Result<(), PlatformError> {
    imp::key_up(key)
}

pub fn press_key(key: &str, presses: u32, interval_ms: u64) -> Result<(), PlatformError> {
    imp::press_key(key, presses, interval_ms)
}

pub fn press_hotkey(keys: &[String]) -> Result<(), PlatformError> {
    imp::press_hotkey(keys)
}

pub fn type_unicode_text(text: &str, interval_ms: u64) -> Result<(), PlatformError> {
    imp::type_unicode_text(text, interval_ms)
}

pub fn get_active_window_info() -> Option<WindowInfo> {
    imp::get_active_window_info()
}

pub fn list_visible_windows(title_filter: Option<&str>) -> Vec<WindowInfo> {
    imp::list_visible_windows(title_filter)
}

pub fn focus_window(hwnd_val: isize) -> bool {
    imp::focus_window(hwnd_val)
}

pub fn minimize_window(hwnd_val: isize) -> bool {
    imp::minimize_window(hwnd_val)
}

pub fn maximize_window(hwnd_val: isize) -> bool {
    imp::maximize_window(hwnd_val)
}

pub fn restore_window(hwnd_val: isize) -> bool {
    imp::restore_window(hwnd_val)
}

pub fn get_clipboard_text() -> Result<String, PlatformError> {
    imp::get_clipboard_text()
}

pub fn set_clipboard_text(text: &str) -> Result<(), PlatformError> {
    imp::set_clipboard_text(text)
}
