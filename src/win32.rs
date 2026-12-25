//! Isolated Win32 FFI layer using official `windows` crate with RAII resource guards.
//! This is the ONLY module in the crate permitted to contain `unsafe` blocks.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use windows::Win32::Foundation::{GlobalFree, BOOL, HANDLE, HGLOBAL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR,
    MONITORINFO, SRCCOPY,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SetForegroundWindow, ShowWindow, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
};

use crate::coordinates::physical_to_win32_absolute;

const CF_UNICODETEXT: u32 = 13;
const WHEEL_DELTA: i32 = 120;

#[derive(Debug, Error)]
pub enum Win32Error {
    #[error("SendInput injected {sent}/{expected} events (may be blocked by UIPI / elevated window)")]
    SendInputPartial { sent: u32, expected: u32 },
    #[error("unsupported mouse button/action: {0}/{1}")]
    UnsupportedMouseButton(String, String),
    #[error("unknown key name: {0:?}")]
    UnknownKey(String),
    #[error("GDI capture failed: {0}")]
    CaptureFailed(String),
    #[error("clipboard error: {0}")]
    ClipboardFailed(String),
}

// ---------------------------------------------------------------------------
// RAII Guards (guarantee zero leaked GDI/Clipboard/Memory handles)
// ---------------------------------------------------------------------------
struct ScreenDc(HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was obtained from `GetDC(HWND::default())`.
            unsafe {
                let _ = ReleaseDC(HWND::default(), self.0);
            }
        }
    }
}

struct MemDc(HDC);
impl Drop for MemDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was created via `CreateCompatibleDC`.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was created via `CreateCompatibleBitmap` and is deselected before drop.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

struct SelectedObject {
    dc: HDC,
    prev: HGDIOBJ,
}
impl Drop for SelectedObject {
    fn drop(&mut self) {
        if !self.dc.is_invalid() && !self.prev.is_invalid() {
            // SAFETY: Restores the previous GDI object into `self.dc` before the bitmap is deleted.
            unsafe {
                let _ = SelectObject(self.dc, self.prev);
            }
        }
    }
}

struct ClipboardGuard;
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: Matches a successful `OpenClipboard`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct GlobalLockGuard {
    hmem: HGLOBAL,
}
impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: Matches a successful `GlobalLock(self.hmem)`.
        unsafe {
            let _ = GlobalUnlock(self.hmem);
        }
    }
}

// ---------------------------------------------------------------------------
// DPI Awareness
// ---------------------------------------------------------------------------
static DPI_MODE: OnceLock<&'static str> = OnceLock::new();

pub fn enable_dpi_awareness() -> &'static str {
    DPI_MODE.get_or_init(|| {
        // SAFETY: Process-wide DPI awareness declaration; safe to call once at startup.
        let ok = unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok()
        };
        if ok {
            "per_monitor_v2"
        } else {
            "already_set_or_system"
        }
    })
}

// ---------------------------------------------------------------------------
// Virtual Desktop, Monitors, Cursor
// ---------------------------------------------------------------------------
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

pub fn get_virtual_screen_rect() -> (i32, i32, i32, i32) {
    // SAFETY: Pure query of system metrics.
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

pub fn get_cursor_position() -> (i32, i32) {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid stack pointer.
    let ok = unsafe { GetCursorPos(&mut pt).is_ok() };
    if ok {
        (pt.x, pt.y)
    } else {
        (0, 0)
    }
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    enable_dpi_awareness();
    let (v_left, v_top, v_width, v_height) = get_virtual_screen_rect();

    let mut physical: Vec<(i32, i32, i32, i32, bool)> = Vec::new();

    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info.cbSize` is initialized and `lparam` points to `physical` Vec.
        if unsafe { GetMonitorInfoW(hmon, &mut info).as_bool() } {
            let r = info.rcMonitor;
            let is_primary = (info.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY = 1
            let list = unsafe { &mut *(lparam.0 as *mut Vec<(i32, i32, i32, i32, bool)>) };
            list.push((r.left, r.top, r.right - r.left, r.bottom - r.top, is_primary));
        }
        BOOL(1)
    }

    // SAFETY: `physical` lives for the duration of `EnumDisplayMonitors`.
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_proc),
            LPARAM(&mut physical as *mut _ as isize),
        );
    }

    // Put primary monitor at index 1 (matching standard Computer Use convention: 0 = all, 1 = primary).
    physical.sort_by_key(|m| (!m.4, m.0, m.1));

    let mut monitors = Vec::with_capacity(physical.len() + 1);
    monitors.push(MonitorInfo {
        index: 0,
        left: v_left,
        top: v_top,
        width: v_width.max(1),
        height: v_height.max(1),
        is_primary: false,
        is_virtual_desktop: true,
    });

    for (i, (left, top, width, height, is_primary)) in physical.into_iter().enumerate() {
        monitors.push(MonitorInfo {
            index: i + 1,
            left,
            top,
            width: width.max(1),
            height: height.max(1),
            is_primary,
            is_virtual_desktop: false,
        });
    }

    monitors
}

// ---------------------------------------------------------------------------
// GDI Screen Capture (RAII-guarded, zero leaks, top-down RGB)
// ---------------------------------------------------------------------------
pub fn capture_region_rgb(left: i32, top: i32, width: i32, height: i32) -> Result<Vec<u8>, Win32Error> {
    if width <= 0 || height <= 0 {
        return Err(Win32Error::CaptureFailed(format!(
            "invalid capture dimensions {width}x{height}"
        )));
    }
    enable_dpi_awareness();

    // SAFETY: All handles are wrapped in RAII drop guards immediately after creation.
    let screen_dc = ScreenDc(unsafe { GetDC(HWND::default()) });
    if screen_dc.0.is_invalid() {
        return Err(Win32Error::CaptureFailed("GetDC(desktop) failed".into()));
    }

    let mem_dc = MemDc(unsafe { CreateCompatibleDC(screen_dc.0) });
    if mem_dc.0.is_invalid() {
        return Err(Win32Error::CaptureFailed("CreateCompatibleDC failed".into()));
    }

    let bitmap = OwnedBitmap(unsafe { CreateCompatibleBitmap(screen_dc.0, width, height) });
    if bitmap.0.is_invalid() {
        return Err(Win32Error::CaptureFailed("CreateCompatibleBitmap failed".into()));
    }

    let prev = unsafe { SelectObject(mem_dc.0, HGDIOBJ(bitmap.0 .0)) };
    if prev.is_invalid() {
        return Err(Win32Error::CaptureFailed("SelectObject failed".into()));
    }
    let _selected = SelectedObject { dc: mem_dc.0, prev };

    let blt_ok = unsafe {
        BitBlt(
            mem_dc.0,
            0,
            0,
            width,
            height,
            screen_dc.0,
            left,
            top,
            SRCCOPY | CAPTUREBLT,
        )
    };
    if blt_ok.is_err() {
        return Err(Win32Error::CaptureFailed("BitBlt failed".into()));
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative = top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| Win32Error::CaptureFailed("capture size overflow".into()))?;
    let mut bgra = vec![0u8; pixel_count * 4];

    let lines = unsafe {
        GetDIBits(
            mem_dc.0,
            bitmap.0,
            0,
            height as u32,
            Some(bgra.as_mut_ptr() as *mut c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return Err(Win32Error::CaptureFailed("GetDIBits returned 0 scanlines".into()));
    }

    // Convert BGRA -> RGB in safe Rust
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }
    Ok(rgb)
}

// ---------------------------------------------------------------------------
// Hardware SendInput: Mouse & Keyboard
// ---------------------------------------------------------------------------
fn send_inputs(inputs: &[INPUT]) -> Result<(), Win32Error> {
    if inputs.is_empty() {
        return Ok(());
    }
    // SAFETY: `inputs` is a valid slice of `INPUT` structs with exact `size_of::<INPUT>()`.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    let expected = inputs.len() as u32;
    if sent != expected {
        return Err(Win32Error::SendInputPartial { sent, expected });
    }
    Ok(())
}

pub fn mouse_move_physical(phys_x: i32, phys_y: i32) -> Result<(), Win32Error> {
    let (v_left, v_top, v_width, v_height) = get_virtual_screen_rect();
    let (abs_x, abs_y) =
        physical_to_win32_absolute(phys_x, phys_y, v_left, v_top, v_width, v_height);

    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: abs_x,
                dy: abs_y,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_inputs(&[inp])
}

pub fn mouse_button(button: &str, action: &str) -> Result<(), Win32Error> {
    let flags: MOUSE_EVENT_FLAGS = match (
        button.to_ascii_lowercase().as_str(),
        action.to_ascii_lowercase().as_str(),
    ) {
        ("left", "down") => MOUSEEVENTF_LEFTDOWN,
        ("left", "up") => MOUSEEVENTF_LEFTUP,
        ("right", "down") => MOUSEEVENTF_RIGHTDOWN,
        ("right", "up") => MOUSEEVENTF_RIGHTUP,
        ("middle", "down") => MOUSEEVENTF_MIDDLEDOWN,
        ("middle", "up") => MOUSEEVENTF_MIDDLEUP,
        _ => {
            return Err(Win32Error::UnsupportedMouseButton(
                button.to_string(),
                action.to_string(),
            ))
        }
    };

    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send_inputs(&[inp])
}

pub fn mouse_click_physical(
    phys_x: i32,
    phys_y: i32,
    button: &str,
    clicks: u32,
) -> Result<(), Win32Error> {
    mouse_move_physical(phys_x, phys_y)?;
    thread::sleep(Duration::from_millis(20));
    let count = clicks.max(1);
    for i in 0..count {
        mouse_button(button, "down")?;
        thread::sleep(Duration::from_millis(25));
        mouse_button(button, "up")?;
        if i + 1 < count {
            thread::sleep(Duration::from_millis(60));
        }
    }
    Ok(())
}

/// Smoothly drag from start to end with a per-step callback (used to check failsafe mid-drag)
/// and guaranteed button release even if aborted.
pub fn mouse_drag_physical<F>(
    start_x: i32,
    start_y: i32,
    end_x: i32,
    end_y: i32,
    button: &str,
    duration_secs: f64,
    mut step_guard: F,
) -> Result<(), String>
where
    F: FnMut() -> Result<(), String>,
{
    mouse_move_physical(start_x, start_y).map_err(|e| e.to_string())?;
    thread::sleep(Duration::from_millis(30));
    mouse_button(button, "down").map_err(|e| e.to_string())?;

    let steps = 20u32;
    let step_ms = ((duration_secs.max(0.05) * 1000.0) / f64::from(steps)).round() as u64;
    let mut drag_err: Option<String> = None;

    for i in 1..=steps {
        if let Err(e) = step_guard() {
            drag_err = Some(e);
            break;
        }
        let t = f64::from(i) / f64::from(steps);
        let eased = 3.0 * t * t - 2.0 * t * t * t;
        let cx = (f64::from(start_x) + f64::from(end_x - start_x) * eased).round() as i32;
        let cy = (f64::from(start_y) + f64::from(end_y - start_y) * eased).round() as i32;
        if let Err(e) = mouse_move_physical(cx, cy) {
            drag_err = Some(e.to_string());
            break;
        }
        thread::sleep(Duration::from_millis(step_ms.max(5)));
    }

    thread::sleep(Duration::from_millis(30));
    let up_res = mouse_button(button, "up").map_err(|e| e.to_string());
    if let Some(err) = drag_err {
        return Err(err);
    }
    up_res
}

pub fn mouse_scroll(
    delta_y: i32,
    delta_x: i32,
    phys_pos: Option<(i32, i32)>,
) -> Result<(), Win32Error> {
    if let Some((px, py)) = phys_pos {
        mouse_move_physical(px, py)?;
        thread::sleep(Duration::from_millis(20));
    }
    let mut events = Vec::new();
    if delta_y != 0 {
        let data = delta_y.saturating_mul(WHEEL_DELTA) as u32;
        events.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: data,
                    dwFlags: MOUSEEVENTF_WHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }
    if delta_x != 0 {
        let data = delta_x.saturating_mul(WHEEL_DELTA) as u32;
        events.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: data,
                    dwFlags: MOUSEEVENTF_HWHEEL,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }
    send_inputs(&events)
}

// ---------------------------------------------------------------------------
// Keyboard Virtual Keys & Unicode Input
// ---------------------------------------------------------------------------
pub fn resolve_vk(key: &str) -> Result<u16, Win32Error> {
    let norm: String = key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '_' && *c != ' ')
        .collect();

    let vk = match norm.as_str() {
        "backspace" | "bs" => 0x08,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "shift" => 0x10,
        "lshift" => 0xA0,
        "rshift" => 0xA1,
        "ctrl" | "control" => 0x11,
        "lctrl" => 0xA2,
        "rctrl" => 0xA3,
        "alt" | "menu" => 0x12,
        "lalt" => 0xA4,
        "ralt" => 0xA5,
        "pause" => 0x13,
        "capslock" | "caps" => 0x14,
        "escape" | "esc" => 0x1B,
        "space" | "spacebar" => 0x20,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "printscreen" | "prtsc" => 0x2C,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "win" | "lwin" | "meta" | "super" | "cmd" | "command" => 0x5B,
        "rwin" => 0x5C,
        "apps" => 0x5D,
        "numlock" => 0x90,
        "scrolllock" => 0x91,
        "volumemute" => 0xAD,
        "volumedown" => 0xAE,
        "volumeup" => 0xAF,
        "nexttrack" => 0xB0,
        "prevtrack" => 0xB1,
        "playpause" => 0xB3,
        "browserback" => 0xA6,
        "browserforward" => 0xA7,
        "browserrefresh" => 0xA8,
        ";" | "semicolon" => 0xBA,
        "=" | "equal" | "plus" => 0xBB,
        "," | "comma" => 0xBC,
        "-" | "minus" => 0xBD,
        "." | "period" => 0xBE,
        "/" | "slash" => 0xBF,
        "`" | "grave" => 0xC0,
        "[" | "lbracket" => 0xDB,
        "\\" | "backslash" => 0xDC,
        "]" | "rbracket" => 0xDD,
        "'" | "quote" => 0xDE,
        s if s.starts_with('f') && s.len() >= 2 => {
            let num: u16 = s[1..]
                .parse()
                .map_err(|_| Win32Error::UnknownKey(key.to_string()))?;
            if (1..=24).contains(&num) {
                0x6F + num
            } else {
                return Err(Win32Error::UnknownKey(key.to_string()));
            }
        }
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_digit() {
                u16::from(b)
            } else if b.is_ascii_lowercase() {
                u16::from(b.to_ascii_uppercase())
            } else {
                return Err(Win32Error::UnknownKey(key.to_string()));
            }
        }
        _ => return Err(Win32Error::UnknownKey(key.to_string())),
    };
    Ok(vk)
}

fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x21..=0x28 | 0x2C..=0x2E | 0x5B..=0x5D | 0xA3 | 0xA5
    )
}

fn key_event(vk: u16, key_up: bool) -> INPUT {
    // SAFETY: Pure mapping lookup.
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if is_extended_vk(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn key_down(key: &str) -> Result<(), Win32Error> {
    let vk = resolve_vk(key)?;
    send_inputs(&[key_event(vk, false)])
}

pub fn key_up(key: &str) -> Result<(), Win32Error> {
    let vk = resolve_vk(key)?;
    send_inputs(&[key_event(vk, true)])
}

pub fn press_key(key: &str, presses: u32, interval_ms: u64) -> Result<(), Win32Error> {
    let vk = resolve_vk(key)?;
    let count = presses.max(1);
    for i in 0..count {
        send_inputs(&[key_event(vk, false), key_event(vk, true)])?;
        if i + 1 < count && interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    Ok(())
}

pub fn press_hotkey(keys: &[String]) -> Result<(), Win32Error> {
    let mut vks = Vec::with_capacity(keys.len());
    for k in keys {
        vks.push(resolve_vk(k)?);
    }
    let downs: Vec<INPUT> = vks.iter().map(|&vk| key_event(vk, false)).collect();
    let ups: Vec<INPUT> = vks.iter().rev().map(|&vk| key_event(vk, true)).collect();
    send_inputs(&downs)?;
    thread::sleep(Duration::from_millis(30));
    send_inputs(&ups)
}

pub fn type_unicode_text(text: &str, interval_ms: u64) -> Result<(), Win32Error> {
    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            press_key("enter", 1, 0)?;
        } else if ch == '\t' {
            press_key("tab", 1, 0)?;
        } else {
            let mut buf = [0u16; 2];
            let units = ch.encode_utf16(&mut buf);
            let mut events = Vec::with_capacity(units.len() * 2);
            for &unit in units.iter() {
                events.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
                events.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(0),
                            wScan: unit,
                            dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            }
            send_inputs(&events)?;
        }
        if interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Window Management
// ---------------------------------------------------------------------------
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

fn get_window_title(hwnd: HWND) -> String {
    // SAFETY: Standard Win32 window title query.
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
}

pub fn get_active_window_info() -> Option<WindowInfo> {
    // SAFETY: Query foreground window handle and attributes.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let title = get_window_title(hwnd);
    let mut rect = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let is_minimized = unsafe { IsIconic(hwnd).as_bool() };

    Some(WindowInfo {
        hwnd: hwnd.0 as isize,
        title,
        pid,
        left: rect.left,
        top: rect.top,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
        is_minimized,
        is_foreground: true,
    })
}

pub fn list_visible_windows(title_filter: Option<&str>) -> Vec<WindowInfo> {
    struct Ctx {
        fg: isize,
        needle: Option<String>,
        out: Vec<WindowInfo>,
    }

    let fg = unsafe { GetForegroundWindow().0 as isize };
    let mut ctx = Ctx {
        fg,
        needle: title_filter.map(|s| s.to_ascii_lowercase()),
        out: Vec::new(),
    };

    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to stack-owned `Ctx` alive during `EnumWindows`.
        if !unsafe { IsWindowVisible(hwnd).as_bool() } {
            return BOOL(1);
        }
        let title = get_window_title(hwnd);
        if title.trim().is_empty() {
            return BOOL(1);
        }
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        if let Some(ref needle) = ctx.needle {
            if !title.to_ascii_lowercase().contains(needle) {
                return BOOL(1);
            }
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect).is_err() } {
            return BOOL(1);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0 || h <= 0 {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        let hwnd_val = hwnd.0 as isize;
        ctx.out.push(WindowInfo {
            hwnd: hwnd_val,
            title,
            pid,
            left: rect.left,
            top: rect.top,
            width: w,
            height: h,
            is_minimized: unsafe { IsIconic(hwnd).as_bool() },
            is_foreground: hwnd_val == ctx.fg,
        });
        BOOL(1)
    }

    // SAFETY: `ctx` outlives `EnumWindows`.
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.out
}

pub fn focus_window(hwnd_val: isize) -> bool {
    let hwnd = HWND(hwnd_val as *mut c_void);
    // SAFETY: Standard Win32 window visibility/foreground calls.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        SetForegroundWindow(hwnd).as_bool()
    }
}

pub fn minimize_window(hwnd_val: isize) -> bool {
    let hwnd = HWND(hwnd_val as *mut c_void);
    unsafe { ShowWindow(hwnd, SW_MINIMIZE).as_bool() }
}

pub fn maximize_window(hwnd_val: isize) -> bool {
    let hwnd = HWND(hwnd_val as *mut c_void);
    unsafe { ShowWindow(hwnd, SW_MAXIMIZE).as_bool() }
}

pub fn restore_window(hwnd_val: isize) -> bool {
    let hwnd = HWND(hwnd_val as *mut c_void);
    unsafe { ShowWindow(hwnd, SW_RESTORE).as_bool() }
}

// ---------------------------------------------------------------------------
// Clipboard (RAII-guarded UTF-16 Unicode text)
// ---------------------------------------------------------------------------
fn open_clipboard_retry() -> Result<ClipboardGuard, Win32Error> {
    for _ in 0..10 {
        // SAFETY: Opening clipboard for current task.
        if unsafe { OpenClipboard(HWND::default()).is_ok() } {
            return Ok(ClipboardGuard);
        }
        thread::sleep(Duration::from_millis(20));
    }
    Err(Win32Error::ClipboardFailed(
        "could not open Windows clipboard (locked by another process)".into(),
    ))
}

pub fn get_clipboard_text() -> Result<String, Win32Error> {
    let _guard = open_clipboard_retry()?;
    // SAFETY: Clipboard is open and guarded by `_guard`.
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() } {
        return Ok(String::new());
    }
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }
        .map_err(|_| Win32Error::ClipboardFailed("GetClipboardData failed".into()))?;
    if handle.0.is_null() {
        return Ok(String::new());
    }
    let hmem = HGLOBAL(handle.0);
    let ptr = unsafe { GlobalLock(hmem) };
    if ptr.is_null() {
        return Err(Win32Error::ClipboardFailed("GlobalLock failed".into()));
    }
    let _lock = GlobalLockGuard { hmem };

    let wide_ptr = ptr as *const u16;
    let mut len = 0usize;
    // Bounded scan to guard against malformed non-terminated clipboard memory (max 1M UTF-16 units)
    const MAX_UNITS: usize = 1_048_576;
    while len < MAX_UNITS {
        // SAFETY: `wide_ptr` points to locked CF_UNICODETEXT buffer; stops at NUL terminator.
        let unit = unsafe { *wide_ptr.add(len) };
        if unit == 0 {
            break;
        }
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(wide_ptr, len) };
    Ok(String::from_utf16_lossy(slice))
}

pub fn set_clipboard_text(text: &str) -> Result<(), Win32Error> {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * size_of::<u16>();

    let _guard = open_clipboard_retry()?;
    // SAFETY: Clipboard is open and guarded by `_guard`.
    unsafe { EmptyClipboard() }
        .map_err(|_| Win32Error::ClipboardFailed("EmptyClipboard failed".into()))?;

    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }
        .map_err(|_| Win32Error::ClipboardFailed("GlobalAlloc failed".into()))?;

    let ptr = unsafe { GlobalLock(hmem) };
    if ptr.is_null() {
        unsafe {
            let _ = GlobalFree(hmem);
        }
        return Err(Win32Error::ClipboardFailed("GlobalLock failed".into()));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr as *mut u16, utf16.len());
        let _ = GlobalUnlock(hmem);
    }

    if unsafe { SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)) }.is_err() {
        // Ownership did NOT transfer to the OS on failure, so we must free `hmem`.
        unsafe {
            let _ = GlobalFree(hmem);
        }
        return Err(Win32Error::ClipboardFailed("SetClipboardData failed".into()));
    }
    Ok(())
}

pub fn send_input_struct_size() -> usize {
    size_of::<INPUT>()
}
