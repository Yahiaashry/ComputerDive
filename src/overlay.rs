//! OpenAI-style transparent click-through HUD overlay for Computerdive:
//! - Electric blue glowing border around the active screen (visible start -> finish)
//! - Top-center translucent pill rendered in anti-aliased Google Sans font:
//!   "Press Escape if you want to leave Computerdive"
//! - Always-visible live OpenAI-style blue cursor ring + click ripple animation
//! - Real 16ms Escape key listener that immediately stops Computerdive and closes the overlay

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fontdue::{Font, FontSettings};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
    HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
    RegisterClassW, ShowWindow, TranslateMessage, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW,
    MSG, PM_REMOVE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::win32;

const BANNER_TEXT: &str = "Press ESC if you want to leave Computerdive";
static GOOGLE_SANS_BYTES: &[u8] = include_bytes!("../assets/fonts/GoogleSans.ttf");
static GOOGLE_SANS_FONT: OnceLock<Option<Font>> = OnceLock::new();

fn get_google_sans() -> Option<&'static Font> {
    GOOGLE_SANS_FONT
        .get_or_init(|| Font::from_bytes(GOOGLE_SANS_BYTES, FontSettings::default()).ok())
        .as_ref()
}

/// Immediate Win32 check for whether Escape is currently pressed.
pub fn is_escape_key_down() -> bool {
    // SAFETY: Pure keyboard state query.
    (unsafe { GetAsyncKeyState(i32::from(VK_ESCAPE.0)) } as u16 & 0x8000) != 0
}

#[derive(Debug)]
struct SharedOverlayState {
    running: AtomicBool,
    escaped: AtomicBool,
    cursor_x: AtomicI32,
    cursor_y: AtomicI32,
    click_x: AtomicI32,
    click_y: AtomicI32,
    pulse_until_ms: AtomicU64,
    activity_until_ms: AtomicU64,
    start_instant: Instant,
}

impl SharedOverlayState {
    fn new() -> Self {
        let (cx, cy) = win32::get_cursor_position();
        Self {
            running: AtomicBool::new(true),
            escaped: AtomicBool::new(false),
            cursor_x: AtomicI32::new(cx),
            cursor_y: AtomicI32::new(cy),
            click_x: AtomicI32::new(cx),
            click_y: AtomicI32::new(cy),
            pulse_until_ms: AtomicU64::new(0),
            activity_until_ms: AtomicU64::new(0),
            start_instant: Instant::now(),
        }
    }

    fn elapsed_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }
}

/// Manages the live OpenAI-style blue border + Google Sans Escape banner + blue cursor ring overlay.
pub struct OverlayHandle {
    state: Arc<SharedOverlayState>,
    thread: Option<JoinHandle<()>>,
}

impl OverlayHandle {
    /// Start the click-through blue HUD overlay on the specified monitor (default 1 = primary).
    pub fn start(monitor_index: usize) -> Self {
        win32::enable_dpi_awareness();
        let monitors = win32::list_monitors();
        let mon = monitors
            .get(monitor_index)
            .or_else(|| monitors.get(1))
            .or_else(|| monitors.first())
            .cloned()
            .unwrap_or(win32::MonitorInfo {
                index: 1,
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
                is_virtual_desktop: false,
            });

        let state = Arc::new(SharedOverlayState::new());
        let thread_state = Arc::clone(&state);

        let handle = thread::Builder::new()
            .name("computerdive-overlay".into())
            .spawn(move || {
                run_overlay_loop(mon.left, mon.top, mon.width, mon.height, thread_state);
            })
            .ok();

        Self {
            state,
            thread: handle,
        }
    }

    /// Returns `true` if the user pressed Escape to leave Computerdive.
    pub fn is_escaped(&self) -> bool {
        if self.state.escaped.load(Ordering::Acquire) {
            return true;
        }
        if is_escape_key_down() {
            self.state.escaped.store(true, Ordering::Release);
            self.state.running.store(false, Ordering::Release);
            return true;
        }
        false
    }

    /// Reset the escaped flag when starting a brand-new user-authorized session.
    pub fn reset_escape(&self) {
        self.state.escaped.store(false, Ordering::Release);
    }

    /// Notify the overlay of a mouse move/click so the OpenAI blue ring pulses and ripples smoothly.
    pub fn notify_cursor(&self, phys_x: i32, phys_y: i32, clicked: bool) {
        self.state.cursor_x.store(phys_x, Ordering::Relaxed);
        self.state.cursor_y.store(phys_y, Ordering::Relaxed);
        let now = self.state.elapsed_ms();
        self.state
            .activity_until_ms
            .store(now.saturating_add(400), Ordering::Relaxed);
        if clicked {
            self.state.click_x.store(phys_x, Ordering::Relaxed);
            self.state.click_y.store(phys_y, Ordering::Relaxed);
            self.state
                .pulse_until_ms
                .store(now.saturating_add(600), Ordering::Relaxed);
        }
    }

    /// Trigger a brief cyan-blue edge energy pulse when Computerdive types or sends hotkeys.
    pub fn notify_activity(&self) {
        let until = self.state.elapsed_ms().saturating_add(400);
        self.state.activity_until_ms.store(until, Ordering::Relaxed);
    }

    /// Cleanly stop the overlay and close the window.
    pub fn stop(&mut self) {
        self.state.running.store(false, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for OverlayHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------
// Win32 Layered Window Thread (isolated unsafe with RAII cleanup)
// ---------------------------------------------------------------------------
struct OwnedHwnd(HWND);
impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            // SAFETY: Destroys the window created on this thread.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

struct OwnedMemDc(HDC);
impl Drop for OwnedMemDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct OwnedDib {
    bitmap: HBITMAP,
    prev: HGDIOBJ,
    dc: HDC,
}
impl Drop for OwnedDib {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_invalid() && !self.prev.is_invalid() {
                let _ = SelectObject(self.dc, self.prev);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
        }
    }
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Standard default window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn run_overlay_loop(left: i32, top: i32, width: i32, height: i32, state: Arc<SharedOverlayState>) {
    if width <= 0 || height <= 0 {
        return;
    }

    let class_name: Vec<u16> = "ComputerdiveHudOverlay\0".encode_utf16().collect();
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None).map(Into::into).unwrap_or_default() };

    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(overlay_wnd_proc),
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let ex_style =
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;

    let hwnd_res = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WS_POPUP,
            left,
            top,
            width,
            height,
            HWND::default(),
            None,
            hinstance,
            None,
        )
    };
    let Ok(hwnd) = hwnd_res else {
        return;
    };
    let _hwnd_guard = OwnedHwnd(hwnd);

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }

    let mem_dc = OwnedMemDc(unsafe { CreateCompatibleDC(HDC::default()) });
    if mem_dc.0.is_invalid() {
        return;
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut c_void = std::ptr::null_mut();
    let dib_res =
        unsafe { CreateDIBSection(mem_dc.0, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) };
    let Ok(bitmap) = dib_res else {
        return;
    };
    if bits_ptr.is_null() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
        return;
    }

    let prev = unsafe { SelectObject(mem_dc.0, HGDIOBJ(bitmap.0)) };
    let _dib_guard = OwnedDib {
        bitmap,
        prev,
        dc: mem_dc.0,
    };

    let pixel_count = (width as usize).saturating_mul(height as usize);
    let mut static_frame = vec![0u8; pixel_count * 4];
    render_static_hud(&mut static_frame, width as u32, height as u32);

    let mut frame = vec![0u8; pixel_count * 4];
    let dst_pt = POINT { x: left, y: top };
    let src_pt = POINT { x: 0, y: 0 };
    let size = SIZE {
        cx: width,
        cy: height,
    };
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };

    let mut frame_idx: u64 = 0;

    while state.running.load(Ordering::Acquire) {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE).as_bool() } {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Instant ESC detection every 16ms
        if is_escape_key_down() {
            state.escaped.store(true, Ordering::Release);
            state.running.store(false, Ordering::Release);
            break;
        }

        let (cx, cy) = win32::get_cursor_position();
        let now_ms = state.elapsed_ms();
        let pulse_until = state.pulse_until_ms.load(Ordering::Relaxed);
        let activity_until = state.activity_until_ms.load(Ordering::Relaxed);
        let pulsing = now_ms < pulse_until;
        let active_flash = now_ms < activity_until;

        // Smooth 30fps breathing/shimmer effect + immediate redraw on cursor/click/keyboard activity
        if frame_idx == 0 || frame_idx % 2 == 0 || pulsing || active_flash {
            frame.copy_from_slice(&static_frame);

            // Subtle animated border energy pulse when Computerdive is actively executing
            let phase = (now_ms as f32 / 1000.0) * 2.8;
            let breath = (phase.sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            if active_flash {
                let boost = ((activity_until - now_ms) as f32 / 400.0).clamp(0.0, 1.0);
                render_active_edge_flash(&mut frame, width as u32, height as u32, boost);
            } else if breath > 0.25 {
                render_active_edge_flash(&mut frame, width as u32, height as u32, breath * 0.35);
            }

            let rel_x = cx - left;
            let rel_y = cy - top;
            let pulse_t = if pulsing {
                1.0 - ((pulse_until - now_ms) as f32 / 600.0).clamp(0.0, 1.0)
            } else {
                0.0
            };
            render_openai_cursor_ring(
                &mut frame,
                width as u32,
                height as u32,
                rel_x,
                rel_y,
                pulsing,
                pulse_t,
            );

            if pulsing {
                let r_cx = state.click_x.load(Ordering::Relaxed) - left;
                let r_cy = state.click_y.load(Ordering::Relaxed) - top;
                render_click_ripple(&mut frame, width as u32, height as u32, r_cx, r_cy, pulse_t);
            }

            // SAFETY: `bits_ptr` points to a valid `pixel_count * 4` byte DIB buffer owned by `_dib_guard`.
            unsafe {
                std::ptr::copy_nonoverlapping(frame.as_ptr(), bits_ptr as *mut u8, frame.len());
                let _ = UpdateLayeredWindow(
                    hwnd,
                    HDC::default(),
                    Some(&dst_pt),
                    Some(&size),
                    mem_dc.0,
                    Some(&src_pt),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
            }
        }
        frame_idx = frame_idx.wrapping_add(1);
        thread::sleep(Duration::from_millis(16));
    }
}

// ---------------------------------------------------------------------------
// Pure Safe Rust 32-bit Premultiplied BGRA Rendering + Anti-Aliased Google Sans
// ---------------------------------------------------------------------------
fn set_pixel_premul(buf: &mut [u8], w: u32, h: u32, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || a == 0 {
        return;
    }
    let idx = ((y as usize) * (w as usize) + (x as usize)) * 4;
    let sa = f32::from(a) / 255.0;
    let da = f32::from(buf[idx + 3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0001 {
        return;
    }
    let sr = f32::from(r) * sa;
    let sg = f32::from(g) * sa;
    let sb = f32::from(b) * sa;

    let inv = 1.0 - sa;
    buf[idx] = (sb + f32::from(buf[idx]) * inv).clamp(0.0, 255.0).round() as u8;
    buf[idx + 1] = (sg + f32::from(buf[idx + 1]) * inv)
        .clamp(0.0, 255.0)
        .round() as u8;
    buf[idx + 2] = (sr + f32::from(buf[idx + 2]) * inv)
        .clamp(0.0, 255.0)
        .round() as u8;
    buf[idx + 3] = (out_a * 255.0).clamp(0.0, 255.0).round() as u8;
}

/// Renders the glowing electric-blue screen border and Google Sans top-center pill banner.
pub fn render_static_hud(buf: &mut [u8], w: u32, h: u32) {
    let wi = w as i32;
    let hi = h as i32;

    // 1. Electric blue glowing frame around all 4 screen edges
    let border_solid = 5i32;
    let glow_width = 20i32;

    for y in 0..hi {
        let dy = y.min(hi - 1 - y);
        let y_in_edge = dy < glow_width;
        for x in 0..wi {
            let dx = x.min(wi - 1 - x);
            let dist = dx.min(dy);
            if dist >= glow_width {
                if !y_in_edge {
                    break;
                }
                continue;
            }
            if dist < border_solid {
                set_pixel_premul(buf, w, h, x, y, 59, 130, 246, 240);
            } else {
                let t = 1.0 - (dist - border_solid) as f32 / (glow_width - border_solid) as f32;
                let alpha = (t * t * 150.0).round() as u8;
                set_pixel_premul(buf, w, h, x, y, 96, 165, 250, alpha);
            }
        }
    }

    for y in glow_width..(hi - glow_width) {
        for x in (wi - glow_width)..wi {
            let dist = wi - 1 - x;
            if dist < border_solid {
                set_pixel_premul(buf, w, h, x, y, 59, 130, 246, 240);
            } else {
                let t = 1.0 - (dist - border_solid) as f32 / (glow_width - border_solid) as f32;
                let alpha = (t * t * 150.0).round() as u8;
                set_pixel_premul(buf, w, h, x, y, 96, 165, 250, alpha);
            }
        }
    }

    // 2. Top-center rounded pill banner rendered in anti-aliased Google Sans
    let font_px = 18.0f32;
    let text_w = measure_google_sans_width(BANNER_TEXT, font_px);
    let pad_x = 22i32;
    let dot_space = 20i32;
    let pill_w = text_w + pad_x * 2 + dot_space;
    let pill_h = 38i32;
    let pill_x = (wi - pill_w) / 2;
    let pill_y = 12i32;
    let radius = pill_h / 2;

    for py in pill_y..(pill_y + pill_h) {
        for px in pill_x..(pill_x + pill_w) {
            if let Some(edge_dist) =
                rounded_rect_edge_dist(px, py, pill_x, pill_y, pill_w, pill_h, radius)
            {
                if edge_dist <= 1.8 {
                    set_pixel_premul(buf, w, h, px, py, 96, 165, 250, 248);
                } else {
                    set_pixel_premul(buf, w, h, px, py, 15, 23, 42, 232);
                }
            }
        }
    }

    // Live cyan/blue indicator dot on left of banner
    let dot_cx = pill_x + pad_x + 4;
    let dot_cy = pill_y + pill_h / 2;
    for dy in -7..=7 {
        for dx in -7..=7 {
            let d2 = dx * dx + dy * dy;
            if d2 <= 18 {
                set_pixel_premul(buf, w, h, dot_cx + dx, dot_cy + dy, 56, 189, 248, 255);
            } else if d2 <= 42 {
                set_pixel_premul(buf, w, h, dot_cx + dx, dot_cy + dy, 59, 130, 246, 115);
            }
        }
    }

    // Crisp anti-aliased Google Sans text
    let text_x = pill_x + pad_x + dot_space;
    let baseline_y = pill_y + (pill_h / 2) + 6;
    draw_google_sans_text(
        buf,
        w,
        h,
        text_x,
        baseline_y,
        font_px,
        BANNER_TEXT,
        248,
        250,
        252,
    );
}

fn measure_google_sans_width(text: &str, px: f32) -> i32 {
    let Some(font) = get_google_sans() else {
        return (text.len() as i32) * 10;
    };
    let mut total = 0.0f32;
    for ch in text.chars() {
        let m = font.metrics(ch, px);
        total += m.advance_width;
    }
    total.ceil() as i32
}

#[allow(clippy::too_many_arguments)]
fn draw_google_sans_text(
    buf: &mut [u8],
    w: u32,
    h: u32,
    start_x: i32,
    baseline_y: i32,
    px: f32,
    text: &str,
    r: u8,
    g: u8,
    b: u8,
) {
    let Some(font) = get_google_sans() else {
        return;
    };
    let mut pen_x = start_x as f32;
    for ch in text.chars() {
        let (metrics, bitmap) = font.rasterize(ch, px);
        let gx0 = (pen_x + metrics.xmin as f32).round() as i32;
        let gy0 = baseline_y - (metrics.height as i32) - metrics.ymin;

        for row in 0..metrics.height {
            for col in 0..metrics.width {
                let cov = bitmap[row * metrics.width + col];
                if cov > 0 {
                    set_pixel_premul(
                        buf,
                        w,
                        h,
                        gx0 + col as i32,
                        gy0 + row as i32,
                        r,
                        g,
                        b,
                        cov,
                    );
                }
            }
        }
        pen_x += metrics.advance_width;
    }
}

fn rounded_rect_edge_dist(
    px: i32,
    py: i32,
    rx: i32,
    ry: i32,
    rw: i32,
    rh: i32,
    r: i32,
) -> Option<f32> {
    let lx = px - rx;
    let ly = py - ry;
    if lx < 0 || ly < 0 || lx >= rw || ly >= rh {
        return None;
    }
    let cx = if lx < r {
        r
    } else if lx >= rw - r {
        rw - r - 1
    } else {
        lx
    };
    let cy = if ly < r {
        r
    } else if ly >= rh - r {
        rh - r - 1
    } else {
        ly
    };

    if cx != lx && cy != ly {
        let dx = (lx - cx) as f32;
        let dy = (ly - cy) as f32;
        let d = (dx * dx + dy * dy).sqrt();
        if d > r as f32 {
            return None;
        }
        Some(r as f32 - d)
    } else {
        let d = lx.min(rw - 1 - lx).min(ly).min(rh - 1 - ly) as f32;
        Some(d)
    }
}

/// Subtle animated cyan-blue edge energy glow while Computerdive is actively working.
fn render_active_edge_flash(buf: &mut [u8], w: u32, h: u32, intensity: f32) {
    let wi = w as i32;
    let hi = h as i32;
    let band = 10i32;
    let max_a = (intensity.clamp(0.0, 1.0) * 95.0).round() as u8;
    if max_a == 0 {
        return;
    }
    for y in 0..band {
        let a = ((1.0 - y as f32 / band as f32) * f32::from(max_a)).round() as u8;
        for x in 0..wi {
            set_pixel_premul(buf, w, h, x, y, 56, 189, 248, a);
            set_pixel_premul(buf, w, h, x, hi - 1 - y, 56, 189, 248, a);
        }
    }
    for y in band..(hi - band) {
        for x in 0..band {
            let a = ((1.0 - x as f32 / band as f32) * f32::from(max_a)).round() as u8;
            set_pixel_premul(buf, w, h, x, y, 56, 189, 248, a);
            set_pixel_premul(buf, w, h, wi - 1 - x, y, 56, 189, 248, a);
        }
    }
}

/// Expanding dual-ring blue click ripple at the exact click location.
fn render_click_ripple(buf: &mut [u8], w: u32, h: u32, cx: i32, cy: i32, t: f32) {
    let r1 = 16.0 + t * 30.0;
    let r2 = 10.0 + (t * 0.75) * 26.0;
    let a1 = ((1.0 - t) * 230.0).round() as u8;
    let a2 = ((1.0 - t) * 165.0).round() as u8;
    let max_r = (r1 as i32) + 4;
    for dy in -max_r..=max_r {
        for dx in -max_r..=max_r {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if (d - r1).abs() <= 2.0 {
                set_pixel_premul(buf, w, h, cx + dx, cy + dy, 56, 189, 248, a1);
            } else if (d - r2).abs() <= 1.5 {
                set_pixel_premul(buf, w, h, cx + dx, cy + dy, 96, 165, 250, a2);
            }
        }
    }
}

/// Renders the always-visible OpenAI-style glowing blue cursor ring + pointer halo.
fn render_openai_cursor_ring(
    buf: &mut [u8],
    w: u32,
    h: u32,
    cx: i32,
    cy: i32,
    pulsing: bool,
    pulse_t: f32,
) {
    let base_r = 15.0f32;
    let max_r = if pulsing { 36 } else { 24 };

    for dy in -max_r..=max_r {
        for dx in -max_r..=max_r {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d >= base_r - 2.0 && d <= base_r + 6.0 {
                let dist = (d - base_r).abs();
                if dist <= 1.8 {
                    set_pixel_premul(buf, w, h, cx + dx, cy + dy, 59, 130, 246, 245);
                } else {
                    let a = ((1.0 - (dist - 1.8) / 4.2).clamp(0.0, 1.0) * 130.0) as u8;
                    set_pixel_premul(buf, w, h, cx + dx, cy + dy, 96, 165, 250, a);
                }
            }
            if (d - (base_r - 2.4)).abs() <= 0.9 {
                set_pixel_premul(buf, w, h, cx + dx, cy + dy, 255, 255, 255, 210);
            }
            if pulsing {
                let ripple_r = base_r + pulse_t * 20.0;
                if (d - ripple_r).abs() <= 2.0 {
                    let a = ((1.0 - pulse_t) * 220.0).round() as u8;
                    set_pixel_premul(buf, w, h, cx + dx, cy + dy, 56, 189, 248, a);
                }
            }
        }
    }
}
