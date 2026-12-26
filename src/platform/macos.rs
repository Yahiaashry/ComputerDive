//! Native macOS backend using CoreGraphics, CoreFoundation, and system utilities (pbcopy/pbpaste/osascript).
//! All CoreFoundation / CoreGraphics resources are wrapped in RAII Drop guards to prevent leaks.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use crate::platform::{CapturedImage, MonitorInfo, PlatformError, WindowInfo};

// ---------------------------------------------------------------------------
// CoreGraphics / CoreFoundation C ABI Declarations
// ---------------------------------------------------------------------------
type CFTypeRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFStringRef = *const c_void;
type CFNumberRef = *const c_void;
type CGEventRef = *mut c_void;
type CGEventSourceRef = *const c_void;
type CGImageRef = *const c_void;
type CGColorSpaceRef = *const c_void;
type CGContextRef = *mut c_void;
type CGDirectDisplayID = u32;
type CGKeyCode = u16;
type CGEventFlags = u64;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT64_TYPE: c_int = 4;
const K_CF_NUMBER_SINT32_TYPE: c_int = 3;

const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE: i32 = 0;

const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
const K_CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
const K_CG_EVENT_RIGHT_MOUSE_DRAGGED: u32 = 7;
const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;
const K_CG_EVENT_OTHER_MOUSE_DRAGGED: u32 = 27;

const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
const K_CG_MOUSE_BUTTON_RIGHT: u32 = 1;
const K_CG_MOUSE_BUTTON_CENTER: u32 = 2;
const K_CG_MOUSE_EVENT_CLICK_STATE: u32 = 1;

const K_CG_SCROLL_EVENT_UNIT_LINE: u32 = 1;

const K_CG_EVENT_FLAG_MASK_SHIFT: CGEventFlags = 1 << 17;
const K_CG_EVENT_FLAG_MASK_CONTROL: CGEventFlags = 1 << 18;
const K_CG_EVENT_FLAG_MASK_ALTERNATE: CGEventFlags = 1 << 19;
const K_CG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 1 << 20;

const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
const K_CG_WINDOW_IMAGE_DEFAULT: u32 = 0;
const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> CGDirectDisplayID;
    fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> i32;
    fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;

    fn CGWindowListCreateImage(
        screen_bounds: CGRect,
        list_option: u32,
        window_id: u32,
        image_option: u32,
    ) -> CGImageRef;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;

    fn CGImageGetWidth(image: CGImageRef) -> usize;
    fn CGImageGetHeight(image: CGImageRef) -> usize;
    fn CGImageRelease(image: CGImageRef);

    fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    fn CGColorSpaceRelease(space: CGColorSpaceRef);

    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    fn CGContextDrawImage(c: CGContextRef, rect: CGRect, image: CGImageRef);
    fn CGContextRelease(c: CGContextRef);

    fn CGEventCreate(source: CGEventSourceRef) -> CGEventRef;
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: u32,
        mouse_cursor_position: CGPoint,
        mouse_button: u32,
    ) -> CGEventRef;
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventCreateScrollWheelEvent(
        source: CGEventSourceRef,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
    ) -> CGEventRef;
    fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const u16,
    );
    fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
    fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGEventSourceKeyState(state_id: i32, key: CGKeyCode) -> bool;

    fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CGRect) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> *const c_void;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFStringCreateWithCString(
        alloc: CFTypeRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFNumberGetValue(number: CFNumberRef, the_type: c_int, value_ptr: *mut c_void) -> bool;
}

// ---------------------------------------------------------------------------
// RAII Guards
// ---------------------------------------------------------------------------
struct CfGuard(CFTypeRef);
impl Drop for CfGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned CoreFoundation object.
            unsafe { CFRelease(self.0) };
        }
    }
}

struct CgImageGuard(CGImageRef);
impl Drop for CgImageGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned CGImageRef.
            unsafe { CGImageRelease(self.0) };
        }
    }
}

struct CgColorSpaceGuard(CGColorSpaceRef);
impl Drop for CgColorSpaceGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned CGColorSpaceRef.
            unsafe { CGColorSpaceRelease(self.0) };
        }
    }
}

struct CgContextGuard(CGContextRef);
impl Drop for CgContextGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an owned CGContextRef.
            unsafe { CGContextRelease(self.0) };
        }
    }
}

// ---------------------------------------------------------------------------
// DPI Awareness & Escape Polling
// ---------------------------------------------------------------------------
static DPI_MODE: OnceLock<&'static str> = OnceLock::new();

pub fn enable_dpi_awareness() -> &'static str {
    DPI_MODE.get_or_init(|| "macos_retina_points")
}

pub fn is_escape_key_down() -> bool {
    const K_VK_ESCAPE: CGKeyCode = 0x35;
    // SAFETY: Pure hardware key state query.
    unsafe { CGEventSourceKeyState(K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE, K_VK_ESCAPE) }
}

// ---------------------------------------------------------------------------
// Monitors & Cursor
// ---------------------------------------------------------------------------
pub fn get_cursor_position() -> (i32, i32) {
    // SAFETY: Creates a temporary CGEvent to query the current global mouse location.
    let ev = unsafe { CGEventCreate(std::ptr::null()) };
    if ev.is_null() {
        return (0, 0);
    }
    let _guard = CfGuard(ev as CFTypeRef);
    let pt = unsafe { CGEventGetLocation(ev) };
    (pt.x.round() as i32, pt.y.round() as i32)
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    let main_id = unsafe { CGMainDisplayID() };
    let mut ids = [0u32; 32];
    let mut count: u32 = 0;
    let err = unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };

    let mut physical: Vec<(i32, i32, i32, i32, bool)> = Vec::new();
    if err == 0 && count > 0 {
        for &id in &ids[..(count as usize).min(ids.len())] {
            let b = unsafe { CGDisplayBounds(id) };
            let left = b.origin.x.round() as i32;
            let top = b.origin.y.round() as i32;
            let width = (b.size.width.round() as i32).max(1);
            let height = (b.size.height.round() as i32).max(1);
            physical.push((left, top, width, height, id == main_id));
        }
    }

    if physical.is_empty() {
        physical.push((0, 0, 1440, 900, true));
    }

    // Put primary monitor at index 1 (0 = virtual desktop, 1 = primary).
    physical.sort_by_key(|m| (!m.4, m.0, m.1));

    let min_x = physical.iter().map(|m| m.0).min().unwrap_or(0);
    let min_y = physical.iter().map(|m| m.1).min().unwrap_or(0);
    let max_x = physical.iter().map(|m| m.0 + m.2).max().unwrap_or(1440);
    let max_y = physical.iter().map(|m| m.1 + m.3).max().unwrap_or(900);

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
            width,
            height,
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
        (0, 0, 1440, 900)
    }
}

// ---------------------------------------------------------------------------
// Screen Capture (CoreGraphics primary + `screencapture` CLI fallback)
// ---------------------------------------------------------------------------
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

    if let Ok(img) = capture_region_cg(left, top, width, height) {
        return Ok(img);
    }

    capture_region_screencapture_cli(left, top, width, height)
}

fn capture_region_cg(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<CapturedImage, PlatformError> {
    let rect = CGRect {
        origin: CGPoint {
            x: f64::from(left),
            y: f64::from(top),
        },
        size: CGSize {
            width: f64::from(width),
            height: f64::from(height),
        },
    };

    // SAFETY: CoreGraphics screen capture; returned CGImageRef is RAII-guarded.
    let cg_img = unsafe {
        CGWindowListCreateImage(
            rect,
            K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY,
            0,
            K_CG_WINDOW_IMAGE_DEFAULT,
        )
    };
    if cg_img.is_null() {
        return Err(PlatformError::CaptureFailed(
            "CGWindowListCreateImage returned null (check Screen Recording permission in System Settings -> Privacy & Security -> Screen Recording)".into(),
        ));
    }
    let _img_guard = CgImageGuard(cg_img);

    let px_w = unsafe { CGImageGetWidth(cg_img) };
    let px_h = unsafe { CGImageGetHeight(cg_img) };
    if px_w == 0 || px_h == 0 {
        return Err(PlatformError::CaptureFailed(
            "captured CGImage has zero dimensions".into(),
        ));
    }

    let pixel_count = px_w
        .checked_mul(px_h)
        .ok_or_else(|| PlatformError::CaptureFailed("capture size overflow".into()))?;
    let mut rgba = vec![0u8; pixel_count * 4];

    let cs = unsafe { CGColorSpaceCreateDeviceRGB() };
    if cs.is_null() {
        return Err(PlatformError::CaptureFailed(
            "CGColorSpaceCreateDeviceRGB failed".into(),
        ));
    }
    let _cs_guard = CgColorSpaceGuard(cs);

    let ctx = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr() as *mut c_void,
            px_w,
            px_h,
            8,
            px_w * 4,
            cs,
            K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
        )
    };
    if ctx.is_null() {
        return Err(PlatformError::CaptureFailed(
            "CGBitmapContextCreate failed".into(),
        ));
    }
    let _ctx_guard = CgContextGuard(ctx);

    let draw_rect = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: px_w as f64,
            height: px_h as f64,
        },
    };
    unsafe {
        CGContextDrawImage(ctx, draw_rect, cg_img);
    }

    let mut rgb = Vec::with_capacity(pixel_count * 3);
    for px in rgba.chunks_exact(4) {
        rgb.push(px[0]);
        rgb.push(px[1]);
        rgb.push(px[2]);
    }
    Ok(CapturedImage {
        rgb,
        width: px_w as u32,
        height: px_h as u32,
    })
}

fn capture_region_screencapture_cli(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<CapturedImage, PlatformError> {
    let tmp = std::env::temp_dir().join(format!(
        "computerdive_cap_{}_{}.png",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let region_arg = format!("{left},{top},{width},{height}");
    let status = Command::new("/usr/sbin/screencapture")
        .args(["-x", "-t", "png", "-R", &region_arg])
        .arg(&tmp)
        .status()
        .map_err(|e| PlatformError::CaptureFailed(format!("screencapture failed: {e}")))?;

    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(PlatformError::CaptureFailed(
            "screencapture failed (grant Screen Recording permission in System Settings -> Privacy & Security -> Screen Recording)".into(),
        ));
    }

    let bytes = std::fs::read(&tmp)
        .map_err(|e| PlatformError::CaptureFailed(format!("failed to read capture file: {e}")))?;
    let _ = std::fs::remove_file(&tmp);

    let decoded = image::load_from_memory(&bytes)
        .map_err(|e| PlatformError::CaptureFailed(format!("failed to decode PNG capture: {e}")))?
        .to_rgb8();

    Ok(CapturedImage {
        width: decoded.width(),
        height: decoded.height(),
        rgb: decoded.into_raw(),
    })
}

// ---------------------------------------------------------------------------
// Mouse Input (CoreGraphics CGEvent)
// ---------------------------------------------------------------------------
fn post_mouse_event(
    event_type: u32,
    x: f64,
    y: f64,
    button: u32,
    click_state: Option<i64>,
) -> Result<(), PlatformError> {
    let pt = CGPoint { x, y };
    // SAFETY: Creates and posts a CoreGraphics mouse event, then releases it.
    let ev = unsafe { CGEventCreateMouseEvent(std::ptr::null(), event_type, pt, button) };
    if ev.is_null() {
        return Err(PlatformError::InputFailed(
            "CGEventCreateMouseEvent failed (grant Accessibility permission in System Settings -> Privacy & Security -> Accessibility)".into(),
        ));
    }
    let _guard = CfGuard(ev as CFTypeRef);
    if let Some(clicks) = click_state {
        unsafe {
            CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_CLICK_STATE, clicks);
        }
    }
    unsafe {
        CGEventPost(K_CG_HID_EVENT_TAP, ev);
    }
    Ok(())
}

pub fn mouse_move_physical(phys_x: i32, phys_y: i32) -> Result<(), PlatformError> {
    post_mouse_event(
        K_CG_EVENT_MOUSE_MOVED,
        f64::from(phys_x),
        f64::from(phys_y),
        K_CG_MOUSE_BUTTON_LEFT,
        None,
    )
}

fn button_codes(button: &str) -> Result<(u32, u32, u32, u32), PlatformError> {
    match button.to_ascii_lowercase().as_str() {
        "left" => Ok((
            K_CG_MOUSE_BUTTON_LEFT,
            K_CG_EVENT_LEFT_MOUSE_DOWN,
            K_CG_EVENT_LEFT_MOUSE_UP,
            K_CG_EVENT_LEFT_MOUSE_DRAGGED,
        )),
        "right" => Ok((
            K_CG_MOUSE_BUTTON_RIGHT,
            K_CG_EVENT_RIGHT_MOUSE_DOWN,
            K_CG_EVENT_RIGHT_MOUSE_UP,
            K_CG_EVENT_RIGHT_MOUSE_DRAGGED,
        )),
        "middle" => Ok((
            K_CG_MOUSE_BUTTON_CENTER,
            K_CG_EVENT_OTHER_MOUSE_DOWN,
            K_CG_EVENT_OTHER_MOUSE_UP,
            K_CG_EVENT_OTHER_MOUSE_DRAGGED,
        )),
        _ => Err(PlatformError::UnsupportedMouseButton(
            button.to_string(),
            "button".into(),
        )),
    }
}

pub fn mouse_button(button: &str, action: &str) -> Result<(), PlatformError> {
    let (btn_code, down_ev, up_ev, _) = button_codes(button)?;
    let (cx, cy) = get_cursor_position();
    let ev_type = match action.to_ascii_lowercase().as_str() {
        "down" => down_ev,
        "up" => up_ev,
        _ => {
            return Err(PlatformError::UnsupportedMouseButton(
                button.to_string(),
                action.to_string(),
            ))
        }
    };
    post_mouse_event(ev_type, f64::from(cx), f64::from(cy), btn_code, None)
}

pub fn mouse_click_physical(
    phys_x: i32,
    phys_y: i32,
    button: &str,
    clicks: u32,
) -> Result<(), PlatformError> {
    let (btn_code, down_ev, up_ev, _) = button_codes(button)?;
    mouse_move_physical(phys_x, phys_y)?;
    thread::sleep(Duration::from_millis(20));
    let count = clicks.max(1);
    for i in 1..=count {
        post_mouse_event(
            down_ev,
            f64::from(phys_x),
            f64::from(phys_y),
            btn_code,
            Some(i64::from(i)),
        )?;
        thread::sleep(Duration::from_millis(25));
        post_mouse_event(
            up_ev,
            f64::from(phys_x),
            f64::from(phys_y),
            btn_code,
            Some(i64::from(i)),
        )?;
        if i < count {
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
    let (btn_code, down_ev, up_ev, drag_ev) = button_codes(button).map_err(|e| e.to_string())?;
    mouse_move_physical(start_x, start_y).map_err(|e| e.to_string())?;
    thread::sleep(Duration::from_millis(30));
    post_mouse_event(
        down_ev,
        f64::from(start_x),
        f64::from(start_y),
        btn_code,
        Some(1),
    )
    .map_err(|e| e.to_string())?;

    let steps = 20u32;
    let step_ms = ((duration_secs.max(0.05) * 1000.0) / f64::from(steps)).round() as u64;
    let mut drag_err: Option<String> = None;
    let mut last_x = start_x;
    let mut last_y = start_y;

    for i in 1..=steps {
        if let Err(e) = step_guard() {
            drag_err = Some(e);
            break;
        }
        let t = f64::from(i) / f64::from(steps);
        let eased = 3.0 * t * t - 2.0 * t * t * t;
        last_x = (f64::from(start_x) + f64::from(end_x - start_x) * eased).round() as i32;
        last_y = (f64::from(start_y) + f64::from(end_y - start_y) * eased).round() as i32;
        if let Err(e) = post_mouse_event(
            drag_ev,
            f64::from(last_x),
            f64::from(last_y),
            btn_code,
            None,
        ) {
            drag_err = Some(e.to_string());
            break;
        }
        thread::sleep(Duration::from_millis(step_ms.max(5)));
    }

    thread::sleep(Duration::from_millis(30));
    let up_res = post_mouse_event(
        up_ev,
        f64::from(last_x),
        f64::from(last_y),
        btn_code,
        Some(1),
    )
    .map_err(|e| e.to_string());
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
    if delta_y == 0 && delta_x == 0 {
        return Ok(());
    }
    // SAFETY: Creates and posts a 2-axis line scroll wheel event.
    let ev = unsafe {
        CGEventCreateScrollWheelEvent(
            std::ptr::null(),
            K_CG_SCROLL_EVENT_UNIT_LINE,
            2,
            delta_y,
            delta_x,
        )
    };
    if ev.is_null() {
        return Err(PlatformError::InputFailed(
            "CGEventCreateScrollWheelEvent failed".into(),
        ));
    }
    let _guard = CfGuard(ev as CFTypeRef);
    unsafe {
        CGEventPost(K_CG_HID_EVENT_TAP, ev);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Keyboard Input (CoreGraphics CGKeyCode + Unicode String Events)
// ---------------------------------------------------------------------------
fn resolve_macos_keycode(key: &str) -> Result<CGKeyCode, PlatformError> {
    let norm: String = key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '_' && *c != ' ')
        .collect();

    let code: CGKeyCode = match norm.as_str() {
        "a" => 0x00,
        "s" => 0x01,
        "d" => 0x02,
        "f" => 0x03,
        "h" => 0x04,
        "g" => 0x05,
        "z" => 0x06,
        "x" => 0x07,
        "c" => 0x08,
        "v" => 0x09,
        "b" => 0x0B,
        "q" => 0x0C,
        "w" => 0x0D,
        "e" => 0x0E,
        "r" => 0x0F,
        "y" => 0x10,
        "t" => 0x11,
        "1" => 0x12,
        "2" => 0x13,
        "3" => 0x14,
        "4" => 0x15,
        "6" => 0x16,
        "5" => 0x17,
        "=" | "equal" | "plus" => 0x18,
        "9" => 0x19,
        "7" => 0x1A,
        "-" | "minus" => 0x1B,
        "8" => 0x1C,
        "0" => 0x1D,
        "]" | "rbracket" => 0x1E,
        "o" => 0x1F,
        "u" => 0x20,
        "[" | "lbracket" => 0x21,
        "i" => 0x22,
        "p" => 0x23,
        "enter" | "return" => 0x24,
        "l" => 0x25,
        "j" => 0x26,
        "'" | "quote" => 0x27,
        "k" => 0x28,
        ";" | "semicolon" => 0x29,
        "\\" | "backslash" => 0x2A,
        "," | "comma" => 0x2B,
        "/" | "slash" => 0x2C,
        "n" => 0x2D,
        "m" => 0x2E,
        "." | "period" => 0x2F,
        "tab" => 0x30,
        "space" | "spacebar" => 0x31,
        "`" | "grave" => 0x32,
        "backspace" | "bs" => 0x33,
        "escape" | "esc" => 0x35,
        "rwin" | "rcmd" | "rcommand" => 0x36,
        "win" | "lwin" | "meta" | "super" | "cmd" | "command" => 0x37,
        "shift" | "lshift" => 0x38,
        "capslock" | "caps" => 0x39,
        "alt" | "menu" | "lalt" | "option" | "opt" | "loption" => 0x3A,
        "ctrl" | "control" | "lctrl" => 0x3B,
        "rshift" => 0x3C,
        "ralt" | "roption" => 0x3D,
        "rctrl" => 0x3E,
        "numlock" => 0x47,
        "volumeup" => 0x48,
        "volumedown" => 0x49,
        "volumemute" => 0x4A,
        "f17" => 0x40,
        "f18" => 0x4F,
        "f19" => 0x50,
        "f20" => 0x5A,
        "f5" => 0x60,
        "f6" => 0x61,
        "f7" => 0x62,
        "f3" => 0x63,
        "f8" => 0x64,
        "f9" => 0x65,
        "f11" => 0x67,
        "f13" | "printscreen" | "prtsc" => 0x69,
        "f16" => 0x6A,
        "f14" | "scrolllock" => 0x6B,
        "f10" => 0x6D,
        "apps" => 0x6E,
        "f12" => 0x6F,
        "f15" | "pause" => 0x71,
        "insert" | "ins" => 0x72,
        "home" => 0x73,
        "pageup" | "pgup" => 0x74,
        "delete" | "del" => 0x75,
        "f4" => 0x76,
        "end" => 0x77,
        "f2" => 0x78,
        "pagedown" | "pgdn" => 0x79,
        "f1" => 0x7A,
        "left" => 0x7B,
        "right" => 0x7C,
        "down" => 0x7D,
        "up" => 0x7E,
        _ => return Err(PlatformError::UnknownKey(key.to_string())),
    };
    Ok(code)
}

pub fn resolve_key(key: &str) -> Result<u32, PlatformError> {
    resolve_macos_keycode(key).map(u32::from)
}

fn modifier_flag_for_key(key: &str) -> CGEventFlags {
    let norm: String = key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '_' && *c != ' ')
        .collect();
    match norm.as_str() {
        "shift" | "lshift" | "rshift" => K_CG_EVENT_FLAG_MASK_SHIFT,
        "ctrl" | "control" | "lctrl" | "rctrl" => K_CG_EVENT_FLAG_MASK_CONTROL,
        "alt" | "menu" | "lalt" | "ralt" | "option" | "opt" | "loption" | "roption" => {
            K_CG_EVENT_FLAG_MASK_ALTERNATE
        }
        "win" | "lwin" | "rwin" | "meta" | "super" | "cmd" | "command" | "rcmd" | "rcommand" => {
            K_CG_EVENT_FLAG_MASK_COMMAND
        }
        _ => 0,
    }
}

fn post_key_event(code: CGKeyCode, down: bool, flags: Option<CGEventFlags>) -> Result<(), PlatformError> {
    // SAFETY: Creates and posts a CoreGraphics keyboard event, then releases it.
    let ev = unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), code, down) };
    if ev.is_null() {
        return Err(PlatformError::InputFailed(
            "CGEventCreateKeyboardEvent failed (grant Accessibility permission in System Settings -> Privacy & Security -> Accessibility)".into(),
        ));
    }
    let _guard = CfGuard(ev as CFTypeRef);
    if let Some(f) = flags {
        unsafe { CGEventSetFlags(ev, f) };
    }
    unsafe { CGEventPost(K_CG_HID_EVENT_TAP, ev) };
    Ok(())
}

pub fn key_down(key: &str) -> Result<(), PlatformError> {
    let code = resolve_macos_keycode(key)?;
    post_key_event(code, true, None)
}

pub fn key_up(key: &str) -> Result<(), PlatformError> {
    let code = resolve_macos_keycode(key)?;
    post_key_event(code, false, None)
}

pub fn press_key(key: &str, presses: u32, interval_ms: u64) -> Result<(), PlatformError> {
    let code = resolve_macos_keycode(key)?;
    let count = presses.max(1);
    for i in 0..count {
        post_key_event(code, true, None)?;
        thread::sleep(Duration::from_millis(12));
        post_key_event(code, false, None)?;
        if i + 1 < count && interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    Ok(())
}

pub fn press_hotkey(keys: &[String]) -> Result<(), PlatformError> {
    let mut codes = Vec::with_capacity(keys.len());
    let mut combined_flags: CGEventFlags = 0;
    for k in keys {
        codes.push(resolve_macos_keycode(k)?);
        combined_flags |= modifier_flag_for_key(k);
    }

    let mut active_flags: CGEventFlags = 0;
    for (k, &code) in keys.iter().zip(codes.iter()) {
        let mf = modifier_flag_for_key(k);
        active_flags |= mf;
        let flags_to_set = if mf != 0 { active_flags } else { combined_flags };
        post_key_event(code, true, Some(flags_to_set))?;
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(30));
    for (k, &code) in keys.iter().zip(codes.iter()).rev() {
        let mf = modifier_flag_for_key(k);
        let flags_to_set = if mf != 0 {
            active_flags & !mf
        } else {
            combined_flags
        };
        post_key_event(code, false, Some(flags_to_set))?;
        active_flags &= !mf;
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

pub fn type_unicode_text(text: &str, interval_ms: u64) -> Result<(), PlatformError> {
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

            let down = unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), 0, true) };
            if down.is_null() {
                return Err(PlatformError::InputFailed(
                    "CGEventCreateKeyboardEvent failed".into(),
                ));
            }
            let _dg = CfGuard(down as CFTypeRef);
            unsafe {
                CGEventKeyboardSetUnicodeString(down, units.len(), units.as_ptr());
                CGEventPost(K_CG_HID_EVENT_TAP, down);
            }

            let up = unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), 0, false) };
            if !up.is_null() {
                let _ug = CfGuard(up as CFTypeRef);
                unsafe {
                    CGEventKeyboardSetUnicodeString(up, units.len(), units.as_ptr());
                    CGEventPost(K_CG_HID_EVENT_TAP, up);
                }
            }
        }
        if interval_ms > 0 {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Window Management (CGWindowListCopyWindowInfo + System Events AppleScript)
// ---------------------------------------------------------------------------
fn cf_string_new(s: &str) -> Option<CfGuard> {
    let cs = CString::new(s).ok()?;
    let ptr = unsafe {
        CFStringCreateWithCString(std::ptr::null(), cs.as_ptr(), K_CF_STRING_ENCODING_UTF8)
    };
    if ptr.is_null() {
        None
    } else {
        Some(CfGuard(ptr))
    }
}

fn cf_dict_get_string(dict: CFDictionaryRef, key: &str) -> Option<String> {
    let k = cf_string_new(key)?;
    let val = unsafe { CFDictionaryGetValue(dict, k.0) };
    if val.is_null() {
        return None;
    }
    let mut buf = [0u8; 1024];
    let ok = unsafe {
        CFStringGetCString(
            val as CFStringRef,
            buf.as_mut_ptr() as *mut c_char,
            buf.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if !ok {
        return None;
    }
    // SAFETY: `CFStringGetCString` writes a NUL-terminated UTF-8 string into `buf`.
    let cstr = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) };
    Some(cstr.to_string_lossy().into_owned())
}

fn cf_dict_get_i64(dict: CFDictionaryRef, key: &str) -> Option<i64> {
    let k = cf_string_new(key)?;
    let val = unsafe { CFDictionaryGetValue(dict, k.0) };
    if val.is_null() {
        return None;
    }
    let mut out: i64 = 0;
    if unsafe { CFNumberGetValue(val as CFNumberRef, K_CF_NUMBER_SINT64_TYPE, &mut out as *mut _ as *mut c_void) } {
        return Some(out);
    }
    let mut out32: i32 = 0;
    if unsafe { CFNumberGetValue(val as CFNumberRef, K_CF_NUMBER_SINT32_TYPE, &mut out32 as *mut _ as *mut c_void) } {
        return Some(i64::from(out32));
    }
    None
}

fn cf_dict_get_rect(dict: CFDictionaryRef, key: &str) -> Option<CGRect> {
    let k = cf_string_new(key)?;
    let val = unsafe { CFDictionaryGetValue(dict, k.0) };
    if val.is_null() {
        return None;
    }
    let mut rect = CGRect::default();
    if unsafe { CGRectMakeWithDictionaryRepresentation(val as CFDictionaryRef, &mut rect) } {
        Some(rect)
    } else {
        None
    }
}

pub fn list_visible_windows(title_filter: Option<&str>) -> Vec<WindowInfo> {
    let arr = unsafe {
        CGWindowListCopyWindowInfo(
            K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            0,
        )
    };
    if arr.is_null() {
        return Vec::new();
    }
    let _arr_guard = CfGuard(arr);

    let needle = title_filter.map(|s| s.to_ascii_lowercase());
    let count = unsafe { CFArrayGetCount(arr) };
    let mut out = Vec::new();
    let mut found_first_fg = false;

    for i in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(arr, i) as CFDictionaryRef };
        if dict.is_null() {
            continue;
        }
        let layer = cf_dict_get_i64(dict, "kCGWindowLayer").unwrap_or(-1);
        if layer != 0 {
            continue;
        }
        let Some(rect) = cf_dict_get_rect(dict, "kCGWindowBounds") else {
            continue;
        };
        let w = rect.size.width.round() as i32;
        let h = rect.size.height.round() as i32;
        if w <= 1 || h <= 1 {
            continue;
        }
        let owner = cf_dict_get_string(dict, "kCGWindowOwnerName").unwrap_or_default();
        let name = cf_dict_get_string(dict, "kCGWindowName").unwrap_or_default();
        let title = match (owner.trim().is_empty(), name.trim().is_empty()) {
            (false, false) if !name.contains(&owner) => format!("{owner} — {name}"),
            (_, false) => name,
            (false, true) => owner,
            (true, true) => continue,
        };

        let is_fg = !found_first_fg;
        found_first_fg = true;

        if let Some(ref n) = needle {
            if !title.to_ascii_lowercase().contains(n) {
                continue;
            }
        }

        let win_num = cf_dict_get_i64(dict, "kCGWindowNumber").unwrap_or(0) as isize;
        let pid = cf_dict_get_i64(dict, "kCGWindowOwnerPID").unwrap_or(0) as u32;

        out.push(WindowInfo {
            hwnd: win_num,
            title,
            pid,
            left: rect.origin.x.round() as i32,
            top: rect.origin.y.round() as i32,
            width: w,
            height: h,
            is_minimized: false,
            is_foreground: is_fg,
        });
    }
    out
}

pub fn get_active_window_info() -> Option<WindowInfo> {
    list_visible_windows(None).into_iter().next()
}

fn find_window_pid(hwnd_val: isize) -> Option<u32> {
    list_visible_windows(None)
        .into_iter()
        .find(|w| w.hwnd == hwnd_val)
        .map(|w| w.pid)
}

fn run_osascript(script: &str) -> bool {
    Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn focus_window(hwnd_val: isize) -> bool {
    let Some(pid) = find_window_pid(hwnd_val) else {
        return false;
    };
    let script = format!(
        "tell application \"System Events\" to set frontmost of (first process whose unix id is {pid}) to true"
    );
    run_osascript(&script)
}

pub fn minimize_window(hwnd_val: isize) -> bool {
    let Some(pid) = find_window_pid(hwnd_val) else {
        return false;
    };
    let script = format!(
        "tell application \"System Events\" to tell (first process whose unix id is {pid}) to set value of attribute \"AXMinimized\" of window 1 to true"
    );
    run_osascript(&script)
}

pub fn maximize_window(hwnd_val: isize) -> bool {
    let Some(pid) = find_window_pid(hwnd_val) else {
        return false;
    };
    let mons = list_monitors();
    let mon = mons.get(1).or_else(|| mons.first());
    let (mx, my, mw, mh) = mon
        .map(|m| (m.left, m.top, m.width, m.height))
        .unwrap_or((0, 0, 1440, 900));
    let script = format!(
        "tell application \"System Events\" to tell (first process whose unix id is {pid}) \
         to tell window 1\n\
           set position to {{{mx}, {my}}}\n\
           set size to {{{mw}, {mh}}}\n\
         end tell"
    );
    run_osascript(&script)
}

pub fn restore_window(hwnd_val: isize) -> bool {
    let Some(pid) = find_window_pid(hwnd_val) else {
        return false;
    };
    let script = format!(
        "tell application \"System Events\" to tell (first process whose unix id is {pid})\n\
           set value of attribute \"AXMinimized\" of window 1 to false\n\
           set frontmost to true\n\
         end tell"
    );
    run_osascript(&script)
}

// ---------------------------------------------------------------------------
// Clipboard (`pbpaste` / `pbcopy`)
// ---------------------------------------------------------------------------
pub fn get_clipboard_text() -> Result<String, PlatformError> {
    let out = Command::new("/usr/bin/pbpaste")
        .env("LANG", "en_US.UTF-8")
        .output()
        .map_err(|e| PlatformError::ClipboardFailed(format!("pbpaste failed: {e}")))?;
    if !out.status.success() {
        return Err(PlatformError::ClipboardFailed(
            "pbpaste exited with error".into(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn set_clipboard_text(text: &str) -> Result<(), PlatformError> {
    let mut child = Command::new("/usr/bin/pbcopy")
        .env("LANG", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| PlatformError::ClipboardFailed(format!("pbcopy failed: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| PlatformError::ClipboardFailed(format!("pbcopy write failed: {e}")))?;
    }
    let status = child
        .wait()
        .map_err(|e| PlatformError::ClipboardFailed(format!("pbcopy wait failed: {e}")))?;
    if !status.success() {
        return Err(PlatformError::ClipboardFailed(
            "pbcopy exited with error".into(),
        ));
    }
    Ok(())
}
