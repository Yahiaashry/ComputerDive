//! Native Linux backend using pure-Rust `x11rb` (X11 + XRandR + XTest + EWMH)
//! with automatic Wayland fallbacks (`grim`, `wl-copy`/`wl-paste`).
//! Zero C system library dependencies required to compile!

#![forbid(unsafe_code)]

use std::env;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as RandrExt;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageData, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as XprotoExt,
    EventMask, ImageFormat as XImageFormat, InputFocus, StackMode, Visualtype, Window,
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, CLIENT_MESSAGE_EVENT, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as XtestExt;
use x11rb::rust_connection::RustConnection;

use crate::platform::{CapturedImage, MonitorInfo, PlatformError, WindowInfo};

// ---------------------------------------------------------------------------
// DPI / Display Server Mode & X11 Connection Helper
// ---------------------------------------------------------------------------
static DPI_MODE: OnceLock<&'static str> = OnceLock::new();

pub fn enable_dpi_awareness() -> &'static str {
    DPI_MODE.get_or_init(|| {
        let has_wayland = env::var_os("WAYLAND_DISPLAY").is_some();
        let has_x11 = env::var_os("DISPLAY").is_some();
        match (has_wayland, has_x11) {
            (true, true) => "wayland_xwayland",
            (true, false) => "wayland",
            _ => "x11_physical_pixels",
        }
    })
}

fn x11_connect() -> Result<(RustConnection, usize), PlatformError> {
    x11rb::connect(None).map_err(|e| {
        PlatformError::Unavailable(format!(
            "could not connect to X11 display (DISPLAY={:?}): {e}",
            env::var("DISPLAY").ok()
        ))
    })
}

fn intern_atom(conn: &RustConnection, name: &str) -> Result<u32, PlatformError> {
    conn.intern_atom(false, name.as_bytes())
        .map_err(|e| PlatformError::Unavailable(e.to_string()))?
        .reply()
        .map(|r| r.atom)
        .map_err(|e| PlatformError::Unavailable(e.to_string()))
}

// ---------------------------------------------------------------------------
// Escape Key Polling
// ---------------------------------------------------------------------------
pub fn is_escape_key_down() -> bool {
    let Ok((conn, _)) = x11_connect() else {
        return false;
    };
    let esc_keycode = find_keycode_for_keysym(&conn, 0xFF1B)
        .map(|(kc, _)| kc)
        .unwrap_or(9); // Standard evdev/X11 Escape keycode is 9
    let Ok(cookie) = conn.query_keymap() else {
        return false;
    };
    let Ok(reply) = cookie.reply() else {
        return false;
    };
    let byte_idx = (esc_keycode / 8) as usize;
    let bit_mask = 1u8 << (esc_keycode % 8);
    reply
        .keys
        .get(byte_idx)
        .map(|b| (b & bit_mask) != 0)
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Monitors & Cursor
// ---------------------------------------------------------------------------
pub fn get_cursor_position() -> (i32, i32) {
    let Ok((conn, screen_num)) = x11_connect() else {
        return (0, 0);
    };
    let root = conn.setup().roots[screen_num].root;
    conn.query_pointer(root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| (i32::from(r.root_x), i32::from(r.root_y)))
        .unwrap_or((0, 0))
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    let Ok((conn, screen_num)) = x11_connect() else {
        return vec![
            MonitorInfo {
                index: 0,
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                is_primary: false,
                is_virtual_desktop: true,
            },
            MonitorInfo {
                index: 1,
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
                is_virtual_desktop: false,
            },
        ];
    };

    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let v_width = i32::from(screen.width_in_pixels).max(1);
    let v_height = i32::from(screen.height_in_pixels).max(1);

    let mut physical: Vec<(i32, i32, i32, i32, bool)> = Vec::new();

    if let Ok(res_cookie) = conn.randr_get_screen_resources_current(root) {
        if let Ok(res) = res_cookie.reply() {
            let primary_output = conn
                .randr_get_output_primary(root)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.output)
                .unwrap_or(0);

            for &output in &res.outputs {
                let Ok(out_cookie) = conn.randr_get_output_info(output, res.config_timestamp) else {
                    continue;
                };
                let Ok(out_info) = out_cookie.reply() else {
                    continue;
                };
                if out_info.crtc == 0 {
                    continue;
                }
                let Ok(crtc_cookie) = conn.randr_get_crtc_info(out_info.crtc, res.config_timestamp)
                else {
                    continue;
                };
                let Ok(crtc) = crtc_cookie.reply() else {
                    continue;
                };
                if crtc.width == 0 || crtc.height == 0 {
                    continue;
                }
                physical.push((
                    i32::from(crtc.x),
                    i32::from(crtc.y),
                    i32::from(crtc.width),
                    i32::from(crtc.height),
                    output == primary_output,
                ));
            }
        }
    }

    if physical.is_empty() {
        physical.push((0, 0, v_width, v_height, true));
    } else if !physical.iter().any(|m| m.4) {
        physical[0].4 = true;
    }

    // Put primary monitor at index 1 (0 = virtual desktop, 1 = primary).
    physical.sort_by_key(|m| (!m.4, m.0, m.1));

    let min_x = physical.iter().map(|m| m.0).min().unwrap_or(0);
    let min_y = physical.iter().map(|m| m.1).min().unwrap_or(0);
    let max_x = physical.iter().map(|m| m.0 + m.2).max().unwrap_or(v_width);
    let max_y = physical.iter().map(|m| m.1 + m.3).max().unwrap_or(v_height);

    let mut monitors = Vec::with_capacity(physical.len() + 1);
    monitors.push(MonitorInfo {
        index: 0,
        left: min_x,
        top: min_y,
        width: (max_x - min_x).max(1),
        height: (max_y - min_y).max(1),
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

pub fn get_virtual_screen_rect() -> (i32, i32, i32, i32) {
    let mons = list_monitors();
    if let Some(v) = mons.first() {
        (v.left, v.top, v.width, v.height)
    } else {
        (0, 0, 1920, 1080)
    }
}

// ---------------------------------------------------------------------------
// Screen Capture (X11 ZPixmap primary + Wayland `grim` fallback)
// ---------------------------------------------------------------------------
fn find_root_visual(conn: &RustConnection, screen_num: usize) -> Option<Visualtype> {
    let screen = &conn.setup().roots[screen_num];
    let root_visual_id = screen.root_visual;
    for depth in &screen.allowed_depths {
        for vis in &depth.visuals {
            if vis.visual_id == root_visual_id {
                return Some(*vis);
            }
        }
    }
    None
}

pub fn capture_region_rgb(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<CapturedImage, PlatformError> {
    if width <= 0 || height <= 0 {
        return Err(PlatformError::CaptureFailed(format!(
            "invalid capture dimensions {width}x{height}"
        )));
    }

    if env::var_os("DISPLAY").is_none() && env::var_os("WAYLAND_DISPLAY").is_some() {
        return capture_region_wayland_grim(left, top, width, height);
    }

    let (conn, screen_num) = x11_connect()?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;

    // Clamp capture region to root screen bounds so X11 GetImage never raises BadMatch.
    let screen_w = i32::from(screen.width_in_pixels);
    let screen_h = i32::from(screen.height_in_pixels);
    let clamped_left = left.clamp(0, (screen_w - 1).max(0));
    let clamped_top = top.clamp(0, (screen_h - 1).max(0));
    let clamped_w = width.min(screen_w - clamped_left).max(1);
    let clamped_h = height.min(screen_h - clamped_top).max(1);

    let reply = conn
        .get_image(
            XImageFormat::Z_PIXMAP,
            root,
            clamped_left as i16,
            clamped_top as i16,
            clamped_w as u16,
            clamped_h as u16,
            !0u32,
        )
        .map_err(|e| PlatformError::CaptureFailed(format!("X11 get_image failed: {e}")))?
        .reply()
        .map_err(|e| PlatformError::CaptureFailed(format!("X11 get_image reply failed: {e}")))?;

    let visual = find_root_visual(&conn, screen_num);
    let (r_mask, g_mask, b_mask) = visual
        .map(|v| (v.red_mask, v.green_mask, v.blue_mask))
        .unwrap_or((0x00FF_0000, 0x0000_FF00, 0x0000_00FF));

    let r_shift = r_mask.trailing_zeros();
    let g_shift = g_mask.trailing_zeros();
    let b_shift = b_mask.trailing_zeros();

    let pixel_count = (clamped_w as usize)
        .checked_mul(clamped_h as usize)
        .ok_or_else(|| PlatformError::CaptureFailed("capture size overflow".into()))?;
    let bytes_per_pixel = if reply.data.len() >= pixel_count * 4 {
        4
    } else if reply.data.len() >= pixel_count * 3 {
        3
    } else {
        return Err(PlatformError::CaptureFailed(format!(
            "unexpected X11 image buffer size: {} bytes for {}x{} (depth={})",
            reply.data.len(),
            clamped_w,
            clamped_h,
            reply.depth
        )));
    };

    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for chunk in reply.data.chunks_exact(bytes_per_pixel).take(pixel_count) {
        let px: u32 = if bytes_per_pixel == 4 {
            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        } else {
            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], 0])
        };
        rgb.push(((px & r_mask) >> r_shift) as u8);
        rgb.push(((px & g_mask) >> g_shift) as u8);
        rgb.push(((px & b_mask) >> b_shift) as u8);
    }

    Ok(CapturedImage {
        rgb,
        width: clamped_w as u32,
        height: clamped_h as u32,
    })
}

fn capture_region_wayland_grim(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<CapturedImage, PlatformError> {
    let geom = format!("{left},{top} {width}x{height}");
    let out = Command::new("grim")
        .args(["-g", &geom, "-t", "png", "-"])
        .output()
        .map_err(|e| {
            PlatformError::CaptureFailed(format!(
                "Wayland capture requires `grim` (or an X11/XWayland session with DISPLAY set): {e}"
            ))
        })?;
    if !out.status.success() {
        return Err(PlatformError::CaptureFailed(format!(
            "grim failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    let decoded = image::load_from_memory(&out.stdout)
        .map_err(|e| PlatformError::CaptureFailed(format!("failed to decode grim PNG: {e}")))?
        .to_rgb8();
    Ok(CapturedImage {
        width: decoded.width(),
        height: decoded.height(),
        rgb: decoded.into_raw(),
    })
}

// ---------------------------------------------------------------------------
// Mouse Input (X11 XTest)
// ---------------------------------------------------------------------------
fn x11_button_code(button: &str) -> Result<u8, PlatformError> {
    match button.to_ascii_lowercase().as_str() {
        "left" => Ok(1),
        "middle" => Ok(2),
        "right" => Ok(3),
        _ => Err(PlatformError::UnsupportedMouseButton(
            button.to_string(),
            "button".into(),
        )),
    }
}

pub fn mouse_move_physical(phys_x: i32, phys_y: i32) -> Result<(), PlatformError> {
    let (conn, screen_num) = x11_connect()?;
    let root = conn.setup().roots[screen_num].root;
    conn.xtest_fake_input(
        MOTION_NOTIFY_EVENT,
        0,
        0,
        root,
        phys_x as i16,
        phys_y as i16,
        0,
    )
    .map_err(|e| PlatformError::InputFailed(format!("XTest motion failed: {e}")))?;
    conn.flush()
        .map_err(|e| PlatformError::InputFailed(format!("X11 flush failed: {e}")))
}

pub fn mouse_button(button: &str, action: &str) -> Result<(), PlatformError> {
    let code = x11_button_code(button)?;
    let ev_type = match action.to_ascii_lowercase().as_str() {
        "down" => BUTTON_PRESS_EVENT,
        "up" => BUTTON_RELEASE_EVENT,
        _ => {
            return Err(PlatformError::UnsupportedMouseButton(
                button.to_string(),
                action.to_string(),
            ))
        }
    };
    let (conn, _) = x11_connect()?;
    conn.xtest_fake_input(ev_type, code, 0, x11rb::NONE, 0, 0, 0)
        .map_err(|e| PlatformError::InputFailed(format!("XTest button failed: {e}")))?;
    conn.flush()
        .map_err(|e| PlatformError::InputFailed(format!("X11 flush failed: {e}")))
}

pub fn mouse_click_physical(
    phys_x: i32,
    phys_y: i32,
    button: &str,
    clicks: u32,
) -> Result<(), PlatformError> {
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
) -> Result<(), PlatformError> {
    if let Some((px, py)) = phys_pos {
        mouse_move_physical(px, py)?;
        thread::sleep(Duration::from_millis(20));
    }
    let (conn, _) = x11_connect()?;
    if delta_y != 0 {
        let btn: u8 = if delta_y > 0 { 4 } else { 5 };
        for _ in 0..delta_y.unsigned_abs().min(100) {
            conn.xtest_fake_input(BUTTON_PRESS_EVENT, btn, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
            conn.xtest_fake_input(BUTTON_RELEASE_EVENT, btn, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
        }
    }
    if delta_x != 0 {
        let btn: u8 = if delta_x < 0 { 6 } else { 7 };
        for _ in 0..delta_x.unsigned_abs().min(100) {
            conn.xtest_fake_input(BUTTON_PRESS_EVENT, btn, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
            conn.xtest_fake_input(BUTTON_RELEASE_EVENT, btn, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
        }
    }
    conn.flush()
        .map_err(|e| PlatformError::InputFailed(e.to_string()))
}

// ---------------------------------------------------------------------------
// Keyboard Input (X11 KeySym -> KeyCode + Dynamic Unicode Keymap)
// ---------------------------------------------------------------------------
pub fn resolve_x11_keysym(key: &str) -> Result<u32, PlatformError> {
    let norm: String = key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '_' && *c != ' ')
        .collect();

    let sym: u32 = match norm.as_str() {
        "backspace" | "bs" => 0xFF08,
        "tab" => 0xFF09,
        "enter" | "return" => 0xFF0D,
        "pause" => 0xFF13,
        "scrolllock" => 0xFF14,
        "escape" | "esc" => 0xFF1B,
        "home" => 0xFF50,
        "left" => 0xFF51,
        "up" => 0xFF52,
        "right" => 0xFF53,
        "down" => 0xFF54,
        "pageup" | "pgup" => 0xFF55,
        "pagedown" | "pgdn" => 0xFF56,
        "end" => 0xFF57,
        "printscreen" | "prtsc" => 0xFF61,
        "insert" | "ins" => 0xFF63,
        "apps" => 0xFF67,
        "numlock" => 0xFF7F,
        "delete" | "del" => 0xFFFF,
        "shift" | "lshift" => 0xFFE1,
        "rshift" => 0xFFE2,
        "ctrl" | "control" | "lctrl" => 0xFFE3,
        "rctrl" => 0xFFE4,
        "capslock" | "caps" => 0xFFE5,
        "alt" | "menu" | "lalt" | "option" | "opt" | "loption" => 0xFFE9,
        "ralt" | "roption" => 0xFFEA,
        "win" | "lwin" | "meta" | "super" | "cmd" | "command" => 0xFFEB,
        "rwin" | "rcmd" | "rcommand" => 0xFFEC,
        "space" | "spacebar" => 0x0020,
        "volumedown" => 0x1008_FF11,
        "volumemute" => 0x1008_FF12,
        "volumeup" => 0x1008_FF13,
        "playpause" => 0x1008_FF14,
        "prevtrack" => 0x1008_FF16,
        "nexttrack" => 0x1008_FF17,
        "browserback" => 0x1008_FF26,
        "browserforward" => 0x1008_FF27,
        "browserrefresh" => 0x1008_FF29,
        ";" | "semicolon" => 0x003B,
        "=" | "equal" | "plus" => 0x003D,
        "," | "comma" => 0x002C,
        "-" | "minus" => 0x002D,
        "." | "period" => 0x002E,
        "/" | "slash" => 0x002F,
        "`" | "grave" => 0x0060,
        "[" | "lbracket" => 0x005B,
        "\\" | "backslash" => 0x005C,
        "]" | "rbracket" => 0x005D,
        "'" | "quote" => 0x0027,
        s if s.starts_with('f') && s.len() >= 2 => {
            let num: u32 = s[1..]
                .parse()
                .map_err(|_| PlatformError::UnknownKey(key.to_string()))?;
            if (1..=24).contains(&num) {
                0xFFBD + num // F1 = 0xFFBE
            } else {
                return Err(PlatformError::UnknownKey(key.to_string()));
            }
        }
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_alphanumeric() {
                u32::from(b)
            } else {
                return Err(PlatformError::UnknownKey(key.to_string()));
            }
        }
        _ => return Err(PlatformError::UnknownKey(key.to_string())),
    };
    Ok(sym)
}

pub fn resolve_key(key: &str) -> Result<u32, PlatformError> {
    resolve_x11_keysym(key)
}

/// Search the X11 server's active keyboard mapping for `keysym`.
/// Returns `Some((keycode, needs_shift))`.
fn find_keycode_for_keysym(conn: &RustConnection, target: u32) -> Option<(u8, bool)> {
    let min_kc = conn.setup().min_keycode;
    let max_kc = conn.setup().max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);
    let reply = conn.get_keyboard_mapping(min_kc, count).ok()?.reply().ok()?;
    let per_code = usize::from(reply.keysyms_per_keycode);
    if per_code == 0 {
        return None;
    }

    // Prefer unshifted column 0 first
    for idx in 0..usize::from(count) {
        let base = idx * per_code;
        if reply.keysyms.get(base).copied() == Some(target) {
            return Some((min_kc.wrapping_add(idx as u8), false));
        }
    }
    // Check shifted column 1
    if per_code >= 2 {
        for idx in 0..usize::from(count) {
            let base = idx * per_code;
            if reply.keysyms.get(base + 1).copied() == Some(target) {
                return Some((min_kc.wrapping_add(idx as u8), true));
            }
        }
    }
    None
}

fn find_unused_keycode(conn: &RustConnection) -> Option<u8> {
    let min_kc = conn.setup().min_keycode;
    let max_kc = conn.setup().max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);
    let reply = conn.get_keyboard_mapping(min_kc, count).ok()?.reply().ok()?;
    let per_code = usize::from(reply.keysyms_per_keycode);
    if per_code == 0 {
        return None;
    }
    // Scan from the top down so we don't touch standard low keycodes
    for idx in (0..usize::from(count)).rev() {
        let base = idx * per_code;
        let slice = &reply.keysyms[base..(base + per_code).min(reply.keysyms.len())];
        if slice.iter().all(|&s| s == 0) {
            return Some(min_kc.wrapping_add(idx as u8));
        }
    }
    None
}

fn send_keycode(conn: &RustConnection, keycode: u8, down: bool) -> Result<(), PlatformError> {
    let ev_type = if down {
        KEY_PRESS_EVENT
    } else {
        KEY_RELEASE_EVENT
    };
    conn.xtest_fake_input(ev_type, keycode, 0, x11rb::NONE, 0, 0, 0)
        .map_err(|e| PlatformError::InputFailed(format!("XTest key event failed: {e}")))?;
    Ok(())
}

pub fn key_down(key: &str) -> Result<(), PlatformError> {
    let sym = resolve_x11_keysym(key)?;
    let (conn, _) = x11_connect()?;
    let (kc, _) = find_keycode_for_keysym(&conn, sym)
        .ok_or_else(|| PlatformError::InputFailed(format!("no X11 keycode mapped for {key:?}")))?;
    send_keycode(&conn, kc, true)?;
    conn.flush()
        .map_err(|e| PlatformError::InputFailed(e.to_string()))
}

pub fn key_up(key: &str) -> Result<(), PlatformError> {
    let sym = resolve_x11_keysym(key)?;
    let (conn, _) = x11_connect()?;
    let (kc, _) = find_keycode_for_keysym(&conn, sym)
        .ok_or_else(|| PlatformError::InputFailed(format!("no X11 keycode mapped for {key:?}")))?;
    send_keycode(&conn, kc, false)?;
    conn.flush()
        .map_err(|e| PlatformError::InputFailed(e.to_string()))
}

pub fn press_key(key: &str, presses: u32, interval_ms: u64) -> Result<(), PlatformError> {
    let sym = resolve_x11_keysym(key)?;
    let (conn, _) = x11_connect()?;
    let (kc, _) = find_keycode_for_keysym(&conn, sym)
        .ok_or_else(|| PlatformError::InputFailed(format!("no X11 keycode mapped for {key:?}")))?;
    let count = presses.max(1);
    for i in 0..count {
        send_keycode(&conn, kc, true)?;
        send_keycode(&conn, kc, false)?;
        conn.flush()
            .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
        if i + 1 < count && interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    Ok(())
}

pub fn press_hotkey(keys: &[String]) -> Result<(), PlatformError> {
    let (conn, _) = x11_connect()?;
    let mut kcs = Vec::with_capacity(keys.len());
    for k in keys {
        let sym = resolve_x11_keysym(k)?;
        let (kc, _) = find_keycode_for_keysym(&conn, sym).ok_or_else(|| {
            PlatformError::InputFailed(format!("no X11 keycode mapped for {k:?}"))
        })?;
        kcs.push(kc);
    }
    for &kc in &kcs {
        send_keycode(&conn, kc, true)?;
    }
    conn.flush()
        .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
    thread::sleep(Duration::from_millis(30));
    for &kc in kcs.iter().rev() {
        send_keycode(&conn, kc, false)?;
    }
    conn.flush()
        .map_err(|e| PlatformError::InputFailed(e.to_string()))
}

fn char_to_keysym(ch: char) -> u32 {
    let cp = ch as u32;
    if (0x0020..=0x007E).contains(&cp) || (0x00A0..=0x00FF).contains(&cp) {
        cp
    } else {
        0x0100_0000 | cp
    }
}

pub fn type_unicode_text(text: &str, interval_ms: u64) -> Result<(), PlatformError> {
    let (conn, _) = x11_connect()?;
    let shift_kc = find_keycode_for_keysym(&conn, 0xFFE1).map(|(kc, _)| kc);
    let scratch_kc = find_unused_keycode(&conn);

    for ch in text.chars() {
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            if let Some((kc, _)) = find_keycode_for_keysym(&conn, 0xFF0D) {
                send_keycode(&conn, kc, true)?;
                send_keycode(&conn, kc, false)?;
                conn.flush()
                    .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
            }
        } else if ch == '\t' {
            if let Some((kc, _)) = find_keycode_for_keysym(&conn, 0xFF09) {
                send_keycode(&conn, kc, true)?;
                send_keycode(&conn, kc, false)?;
                conn.flush()
                    .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
            }
        } else {
            let sym = char_to_keysym(ch);
            if let Some((kc, needs_shift)) = find_keycode_for_keysym(&conn, sym) {
                if needs_shift {
                    if let Some(skc) = shift_kc {
                        send_keycode(&conn, skc, true)?;
                    }
                }
                send_keycode(&conn, kc, true)?;
                send_keycode(&conn, kc, false)?;
                if needs_shift {
                    if let Some(skc) = shift_kc {
                        send_keycode(&conn, skc, false)?;
                    }
                }
                conn.flush()
                    .map_err(|e| PlatformError::InputFailed(e.to_string()))?;
            } else if let Some(temp_kc) = scratch_kc {
                // Temporarily bind Unicode keysym to an unused scratch keycode, type, and clear.
                let _ = conn.change_keyboard_mapping(1, temp_kc, 1, &[sym]);
                let _ = conn.flush();
                thread::sleep(Duration::from_millis(5));
                send_keycode(&conn, temp_kc, true)?;
                send_keycode(&conn, temp_kc, false)?;
                let _ = conn.flush();
                thread::sleep(Duration::from_millis(5));
                let _ = conn.change_keyboard_mapping(1, temp_kc, 1, &[0]);
                let _ = conn.flush();
            }
        }

        if interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Window Management (EWMH via X11)
// ---------------------------------------------------------------------------
fn get_window_title(conn: &RustConnection, win: Window, net_wm_name: u32, utf8_string: u32) -> String {
    if let Ok(cookie) = conn.get_property(false, win, net_wm_name, utf8_string, 0, 1024) {
        if let Ok(reply) = cookie.reply() {
            if !reply.value.is_empty() {
                return String::from_utf8_lossy(&reply.value).into_owned();
            }
        }
    }
    if let Ok(cookie) = conn.get_property(false, win, AtomEnum::WM_NAME, AtomEnum::STRING, 0, 1024) {
        if let Ok(reply) = cookie.reply() {
            if !reply.value.is_empty() {
                return String::from_utf8_lossy(&reply.value).into_owned();
            }
        }
    }
    String::new()
}

fn get_window_pid(conn: &RustConnection, win: Window, net_wm_pid: u32) -> u32 {
    conn.get_property(false, win, net_wm_pid, AtomEnum::CARDINAL, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().and_then(|mut it| it.next()))
        .unwrap_or(0)
}

fn is_window_hidden(conn: &RustConnection, win: Window, net_wm_state: u32, hidden_atom: u32) -> bool {
    conn.get_property(false, win, net_wm_state, AtomEnum::ATOM, 0, 32)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().map(|mut it| it.any(|a| a == hidden_atom)))
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn build_window_info(
    conn: &RustConnection,
    root: Window,
    win: Window,
    active_win: Window,
    net_wm_name: u32,
    utf8_string: u32,
    net_wm_pid: u32,
    net_wm_state: u32,
    hidden_atom: u32,
) -> Option<WindowInfo> {
    let title = get_window_title(conn, win, net_wm_name, utf8_string);
    if title.trim().is_empty() {
        return None;
    }
    let geom = conn.get_geometry(win).ok()?.reply().ok()?;
    let w = i32::from(geom.width);
    let h = i32::from(geom.height);
    if w <= 0 || h <= 0 {
        return None;
    }
    let translated = conn.translate_coordinates(win, root, 0, 0).ok()?.reply().ok()?;
    let pid = get_window_pid(conn, win, net_wm_pid);
    let is_minimized = is_window_hidden(conn, win, net_wm_state, hidden_atom);

    Some(WindowInfo {
        hwnd: win as isize,
        title,
        pid,
        left: i32::from(translated.dst_x),
        top: i32::from(translated.dst_y),
        width: w,
        height: h,
        is_minimized,
        is_foreground: win == active_win,
    })
}

pub fn get_active_window_info() -> Option<WindowInfo> {
    let (conn, screen_num) = x11_connect().ok()?;
    let root = conn.setup().roots[screen_num].root;
    let net_active = intern_atom(&conn, "_NET_ACTIVE_WINDOW").ok()?;
    let net_wm_name = intern_atom(&conn, "_NET_WM_NAME").ok()?;
    let utf8_string = intern_atom(&conn, "UTF8_STRING").ok()?;
    let net_wm_pid = intern_atom(&conn, "_NET_WM_PID").ok()?;
    let net_wm_state = intern_atom(&conn, "_NET_WM_STATE").ok()?;
    let hidden_atom = intern_atom(&conn, "_NET_WM_STATE_HIDDEN").ok()?;

    let active_win = conn
        .get_property(false, root, net_active, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?
        .value32()?
        .next()?;
    if active_win == 0 {
        return None;
    }

    build_window_info(
        &conn,
        root,
        active_win,
        active_win,
        net_wm_name,
        utf8_string,
        net_wm_pid,
        net_wm_state,
        hidden_atom,
    )
}

pub fn list_visible_windows(title_filter: Option<&str>) -> Vec<WindowInfo> {
    let Ok((conn, screen_num)) = x11_connect() else {
        return Vec::new();
    };
    let root = conn.setup().roots[screen_num].root;
    let Ok(net_client_list) = intern_atom(&conn, "_NET_CLIENT_LIST") else {
        return Vec::new();
    };
    let net_active = intern_atom(&conn, "_NET_ACTIVE_WINDOW").unwrap_or(0);
    let net_wm_name = intern_atom(&conn, "_NET_WM_NAME").unwrap_or(0);
    let utf8_string = intern_atom(&conn, "UTF8_STRING").unwrap_or(0);
    let net_wm_pid = intern_atom(&conn, "_NET_WM_PID").unwrap_or(0);
    let net_wm_state = intern_atom(&conn, "_NET_WM_STATE").unwrap_or(0);
    let hidden_atom = intern_atom(&conn, "_NET_WM_STATE_HIDDEN").unwrap_or(0);

    let active_win = conn
        .get_property(false, root, net_active, AtomEnum::WINDOW, 0, 1)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().and_then(|mut it| it.next()))
        .unwrap_or(0);

    let windows: Vec<Window> = conn
        .get_property(false, root, net_client_list, AtomEnum::WINDOW, 0, 1024)
        .ok()
        .and_then(|c| c.reply().ok())
        .and_then(|r| r.value32().map(|it| it.collect()))
        .unwrap_or_default();

    let needle = title_filter.map(|s| s.to_ascii_lowercase());
    let mut out = Vec::new();
    for win in windows {
        if let Some(info) = build_window_info(
            &conn,
            root,
            win,
            active_win,
            net_wm_name,
            utf8_string,
            net_wm_pid,
            net_wm_state,
            hidden_atom,
        ) {
            if let Some(ref n) = needle {
                if !info.title.to_ascii_lowercase().contains(n) {
                    continue;
                }
            }
            out.push(info);
        }
    }
    out
}

fn send_ewmh_client_message(
    conn: &RustConnection,
    root: Window,
    win: Window,
    msg_type: u32,
    data: [u32; 5],
) -> bool {
    let ev = ClientMessageEvent {
        response_type: CLIENT_MESSAGE_EVENT,
        format: 32,
        sequence: 0,
        window: win,
        type_: msg_type,
        data: ClientMessageData::from(data),
    };
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    conn.send_event(false, root, mask, ev).is_ok() && conn.flush().is_ok()
}

pub fn focus_window(hwnd_val: isize) -> bool {
    let Ok((conn, screen_num)) = x11_connect() else {
        return false;
    };
    let root = conn.setup().roots[screen_num].root;
    let win = hwnd_val as Window;
    let Ok(net_active) = intern_atom(&conn, "_NET_ACTIVE_WINDOW") else {
        return false;
    };
    let _ = conn.map_window(win);
    let _ = conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
    let ok = send_ewmh_client_message(&conn, root, win, net_active, [1, 0, 0, 0, 0]);
    let _ = conn.set_input_focus(InputFocus::PARENT, win, x11rb::CURRENT_TIME);
    let _ = conn.flush();
    ok
}

pub fn minimize_window(hwnd_val: isize) -> bool {
    let Ok((conn, screen_num)) = x11_connect() else {
        return false;
    };
    let root = conn.setup().roots[screen_num].root;
    let win = hwnd_val as Window;
    let Ok(wm_change_state) = intern_atom(&conn, "WM_CHANGE_STATE") else {
        return false;
    };
    // IconicState = 3
    send_ewmh_client_message(&conn, root, win, wm_change_state, [3, 0, 0, 0, 0])
}

pub fn maximize_window(hwnd_val: isize) -> bool {
    let Ok((conn, screen_num)) = x11_connect() else {
        return false;
    };
    let root = conn.setup().roots[screen_num].root;
    let win = hwnd_val as Window;
    let Ok(net_wm_state) = intern_atom(&conn, "_NET_WM_STATE") else {
        return false;
    };
    let Ok(max_h) = intern_atom(&conn, "_NET_WM_STATE_MAXIMIZED_HORZ") else {
        return false;
    };
    let Ok(max_v) = intern_atom(&conn, "_NET_WM_STATE_MAXIMIZED_VERT") else {
        return false;
    };
    // _NET_WM_STATE_ADD = 1
    send_ewmh_client_message(&conn, root, win, net_wm_state, [1, max_h, max_v, 1, 0])
}

pub fn restore_window(hwnd_val: isize) -> bool {
    let Ok((conn, screen_num)) = x11_connect() else {
        return false;
    };
    let root = conn.setup().roots[screen_num].root;
    let win = hwnd_val as Window;
    let Ok(net_wm_state) = intern_atom(&conn, "_NET_WM_STATE") else {
        return false;
    };
    let Ok(max_h) = intern_atom(&conn, "_NET_WM_STATE_MAXIMIZED_HORZ") else {
        return false;
    };
    let Ok(max_v) = intern_atom(&conn, "_NET_WM_STATE_MAXIMIZED_VERT") else {
        return false;
    };
    // _NET_WM_STATE_REMOVE = 0
    let _ = send_ewmh_client_message(&conn, root, win, net_wm_state, [0, max_h, max_v, 1, 0]);
    focus_window(hwnd_val)
}

// ---------------------------------------------------------------------------
// Clipboard (`wl-paste`/`wl-copy`, `xclip`, or `xsel`)
// ---------------------------------------------------------------------------
pub fn get_clipboard_text() -> Result<String, PlatformError> {
    let candidates: &[(&str, &[&str])] = if env::var_os("WAYLAND_DISPLAY").is_some() {
        &[
            ("wl-paste", &["--no-newline"]),
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
            ("wl-paste", &["--no-newline"]),
        ]
    };

    for (bin, args) in candidates {
        if let Ok(out) = Command::new(bin).args(*args).output() {
            if out.status.success() {
                return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
            }
            // Empty clipboard often returns exit code 1 with empty stderr/stdout on xclip
            if out.stdout.is_empty() && out.stderr.is_empty() {
                return Ok(String::new());
            }
        }
    }

    Err(PlatformError::ClipboardFailed(
        "no Linux clipboard utility found (install `xclip`, `xsel`, or `wl-clipboard`)".into(),
    ))
}

pub fn set_clipboard_text(text: &str) -> Result<(), PlatformError> {
    let candidates: &[(&str, &[&str])] = if env::var_os("WAYLAND_DISPLAY").is_some() {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard", "-i"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-i"]),
            ("xsel", &["--clipboard", "--input"]),
            ("wl-copy", &[]),
        ]
    };

    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(status) = child.wait() {
                if status.success() {
                    return Ok(());
                }
            }
        }
    }

    Err(PlatformError::ClipboardFailed(
        "no Linux clipboard utility found (install `xclip`, `xsel`, or `wl-clipboard`)".into(),
    ))
}
