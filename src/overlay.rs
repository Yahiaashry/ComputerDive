//! Cross-platform OpenAI-style transparent click-through HUD overlay for Computerdive:
//! - Electric blue glowing border around the active screen (visible start -> finish)
//! - Top-center translucent pill rendered in anti-aliased Google Sans font:
//!   "Press ESC if you want to leave Computerdive"
//! - Always-visible live OpenAI-style blue cursor ring + click ripple animation
//! - Real 16ms Escape key listener that immediately stops Computerdive and closes the overlay
//!
//! Backends:
//! - Windows: Native Win32 `UpdateLayeredWindow` (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST`)
//! - macOS:   Native AppKit borderless click-through `NSWindow` (`setIgnoresMouseEvents:YES`) on main thread via helper subprocess
//! - Linux:   Native X11 32-bit ARGB override-redirect window with empty XShape input region (100% click-through)

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fontdue::{Font, FontSettings};

use crate::platform::{self, MonitorInfo};

const BANNER_TEXT: &str = "Press ESC if you want to leave Computerdive";
static GOOGLE_SANS_BYTES: &[u8] = include_bytes!("../assets/fonts/GoogleSans.ttf");
static GOOGLE_SANS_FONT: OnceLock<Option<Font>> = OnceLock::new();

fn get_google_sans() -> Option<&'static Font> {
    GOOGLE_SANS_FONT
        .get_or_init(|| Font::from_bytes(GOOGLE_SANS_BYTES, FontSettings::default()).ok())
        .as_ref()
}

/// Immediate OS check for whether Escape is currently pressed.
pub fn is_escape_key_down() -> bool {
    platform::is_escape_key_down()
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
        let (cx, cy) = platform::get_cursor_position();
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
    #[cfg(target_os = "macos")]
    helper_stdin: Option<std::sync::Mutex<std::process::ChildStdin>>,
    #[cfg(target_os = "macos")]
    helper_child: Option<std::process::Child>,
}

impl OverlayHandle {
    /// Start the click-through blue HUD overlay on the specified monitor (default 1 = primary).
    pub fn start(monitor_index: usize) -> Self {
        platform::enable_dpi_awareness();
        let monitors = platform::list_monitors();
        let mon = monitors
            .get(monitor_index)
            .or_else(|| monitors.get(1))
            .or_else(|| monitors.first())
            .cloned()
            .unwrap_or(MonitorInfo {
                index: 1,
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
                is_virtual_desktop: false,
            });

        let state = Arc::new(SharedOverlayState::new());

        #[cfg(target_os = "macos")]
        {
            Self::start_macos(mon, state)
        }

        #[cfg(not(target_os = "macos"))]
        {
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
    }

    #[cfg(target_os = "macos")]
    fn start_macos(mon: MonitorInfo, state: Arc<SharedOverlayState>) -> Self {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let mut helper_child = None;
        let mut helper_stdin = None;
        let mut helper_stdout = None;

        if let Ok(exe) = std::env::current_exe() {
            if let Ok(mut child) = Command::new(exe)
                .args([
                    "__overlay-hud",
                    "--left",
                    &mon.left.to_string(),
                    "--top",
                    &mon.top.to_string(),
                    "--width",
                    &mon.width.to_string(),
                    "--height",
                    &mon.height.to_string(),
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            {
                helper_stdin = child.stdin.take().map(std::sync::Mutex::new);
                helper_stdout = child.stdout.take();
                helper_child = Some(child);
            }
        }

        let watch_state = Arc::clone(&state);
        let handle = thread::Builder::new()
            .name("computerdive-overlay-watch".into())
            .spawn(move || {
                if let Some(stdout) = helper_stdout {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().map_while(Result::ok) {
                        if line.trim() == "escaped" {
                            watch_state.escaped.store(true, Ordering::Release);
                            watch_state.running.store(false, Ordering::Release);
                            break;
                        }
                    }
                } else {
                    while watch_state.running.load(Ordering::Acquire) {
                        if is_escape_key_down() {
                            watch_state.escaped.store(true, Ordering::Release);
                            watch_state.running.store(false, Ordering::Release);
                            break;
                        }
                        thread::sleep(Duration::from_millis(16));
                    }
                }
            })
            .ok();

        Self {
            state,
            thread: handle,
            helper_stdin,
            helper_child,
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

        #[cfg(target_os = "macos")]
        if let Some(ref mtx) = self.helper_stdin {
            use std::io::Write;
            if let Ok(mut stdin) = mtx.lock() {
                let c = if clicked { 1 } else { 0 };
                let _ = writeln!(stdin, "cursor {phys_x} {phys_y} {c}");
                let _ = stdin.flush();
            }
        }
    }

    /// Trigger a brief cyan-blue edge energy pulse when Computerdive types or sends hotkeys.
    pub fn notify_activity(&self) {
        let until = self.state.elapsed_ms().saturating_add(400);
        self.state.activity_until_ms.store(until, Ordering::Relaxed);

        #[cfg(target_os = "macos")]
        if let Some(ref mtx) = self.helper_stdin {
            use std::io::Write;
            if let Ok(mut stdin) = mtx.lock() {
                let _ = writeln!(stdin, "activity");
                let _ = stdin.flush();
            }
        }
    }

    /// Cleanly stop the overlay and close the window.
    pub fn stop(&mut self) {
        self.state.running.store(false, Ordering::Release);

        #[cfg(target_os = "macos")]
        {
            if let Some(mtx) = self.helper_stdin.take() {
                use std::io::Write;
                if let Ok(mut stdin) = mtx.lock() {
                    let _ = writeln!(stdin, "stop");
                    let _ = stdin.flush();
                }
            }
            if let Some(mut child) = self.helper_child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }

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

/// Entrypoint for the internal `__overlay-hud` helper subprocess (used on macOS so AppKit runs on main thread).
pub fn run_overlay_hud_subprocess(left: i32, top: i32, width: i32, height: i32) {
    #[cfg(target_os = "macos")]
    {
        macos_overlay::run_macos_hud_main_thread(left, top, width, height);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let state = Arc::new(SharedOverlayState::new());
        run_overlay_loop(left, top, width, height, state);
    }
}

/// Shared dynamic frame compositor: copies static border+banner, then composites breathing glow,
/// glowing blue cursor ring, and expanding click ripple into `frame` (premultiplied BGRA).
#[allow(clippy::too_many_arguments)]
fn compose_dynamic_frame(
    static_frame: &[u8],
    frame: &mut [u8],
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    cx: i32,
    cy: i32,
    now_ms: u64,
    pulse_until: u64,
    activity_until: u64,
    click_x: i32,
    click_y: i32,
) {
    let pulsing = now_ms < pulse_until;
    let active_flash = now_ms < activity_until;

    frame.copy_from_slice(static_frame);

    let phase = (now_ms as f32 / 1000.0) * 2.8;
    let breath = (phase.sin() * 0.5 + 0.5).clamp(0.0, 1.0);
    if active_flash {
        let boost = ((activity_until - now_ms) as f32 / 400.0).clamp(0.0, 1.0);
        render_active_edge_flash(frame, width, height, boost);
    } else if breath > 0.25 {
        render_active_edge_flash(frame, width, height, breath * 0.35);
    }

    let rel_x = cx - left;
    let rel_y = cy - top;
    let pulse_t = if pulsing {
        1.0 - ((pulse_until - now_ms) as f32 / 600.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    render_openai_cursor_ring(frame, width, height, rel_x, rel_y, pulsing, pulse_t);

    if pulsing {
        let r_cx = click_x - left;
        let r_cy = click_y - top;
        render_click_ripple(frame, width, height, r_cx, r_cy, pulse_t);
    }
}

// ===========================================================================
// WINDOWS BACKEND: Win32 UpdateLayeredWindow (isolated unsafe with RAII)
// ===========================================================================
#[cfg(target_os = "windows")]
fn run_overlay_loop(left: i32, top: i32, width: i32, height: i32, state: Arc<SharedOverlayState>) {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
        AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
        HDC, HGDIOBJ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
        RegisterClassW, ShowWindow, TranslateMessage, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW,
        MSG, PM_REMOVE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    struct OwnedHwnd(HWND);
    impl Drop for OwnedHwnd {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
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
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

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

        if is_escape_key_down() {
            state.escaped.store(true, Ordering::Release);
            state.running.store(false, Ordering::Release);
            break;
        }

        let (cx, cy) = platform::get_cursor_position();
        let now_ms = state.elapsed_ms();
        let pulse_until = state.pulse_until_ms.load(Ordering::Relaxed);
        let activity_until = state.activity_until_ms.load(Ordering::Relaxed);
        let pulsing = now_ms < pulse_until;
        let active_flash = now_ms < activity_until;

        if frame_idx.is_multiple_of(2) || pulsing || active_flash {
            compose_dynamic_frame(
                &static_frame,
                &mut frame,
                left,
                top,
                width as u32,
                height as u32,
                cx,
                cy,
                now_ms,
                pulse_until,
                activity_until,
                state.click_x.load(Ordering::Relaxed),
                state.click_y.load(Ordering::Relaxed),
            );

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

// ===========================================================================
// LINUX BACKEND: Pure-Rust X11 32-bit ARGB Click-Through Window (XShape)
// ===========================================================================
#[cfg(target_os = "linux")]
fn run_overlay_loop(left: i32, top: i32, width: i32, height: i32, state: Arc<SharedOverlayState>) {
    use x11rb::connection::Connection;
    use x11rb::protocol::shape::{self, ConnectionExt as ShapeExt};
    use x11rb::protocol::xproto::{
        ColormapAlloc, ConnectionExt as XprotoExt, CreateGCAux, CreateWindowAux, ImageFormat,
        VisualClass, WindowClass,
    };

    if width <= 0 || height <= 0 {
        return;
    }

    // Attempt to create a 32-bit ARGB click-through overlay window; if running on a headless
    // Xvfb or non-composited server without 32-bit visuals, fall back to ESC-only polling.
    let Ok((conn, screen_num)) = x11rb::connect(None) else {
        run_escape_only_loop(state);
        return;
    };

    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;

    let argb_visual = screen
        .allowed_depths
        .iter()
        .find(|d| d.depth == 32)
        .and_then(|d| {
            d.visuals
                .iter()
                .find(|v| v.class == VisualClass::TRUE_COLOR)
                .map(|v| v.visual_id)
        });

    let Some(visual_id) = argb_visual else {
        run_escape_only_loop(state);
        return;
    };

    let Ok(colormap) = conn.generate_id() else {
        run_escape_only_loop(state);
        return;
    };
    let Ok(win) = conn.generate_id() else {
        run_escape_only_loop(state);
        return;
    };
    let Ok(gc) = conn.generate_id() else {
        run_escape_only_loop(state);
        return;
    };

    if conn
        .create_colormap(ColormapAlloc::NONE, colormap, root, visual_id)
        .is_err()
    {
        run_escape_only_loop(state);
        return;
    }

    let win_aux = CreateWindowAux::new()
        .background_pixel(0)
        .border_pixel(0)
        .override_redirect(1)
        .colormap(colormap);

    if conn
        .create_window(
            32,
            win,
            root,
            left as i16,
            top as i16,
            width as u16,
            height as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            visual_id,
            &win_aux,
        )
        .is_err()
    {
        let _ = conn.free_colormap(colormap);
        run_escape_only_loop(state);
        return;
    }

    // Empty input shape -> 100% click-through on X11!
    let _ = conn.shape_rectangles(
        shape::SO::SET,
        shape::SK::INPUT,
        x11rb::protocol::xproto::ClipOrdering::UNSORTED,
        win,
        0,
        0,
        &[],
    );

    let _ = conn.create_gc(gc, win, &CreateGCAux::new());
    let _ = conn.map_window(win);
    let _ = conn.flush();

    let pixel_count = (width as usize).saturating_mul(height as usize);
    let mut static_frame = vec![0u8; pixel_count * 4];
    render_static_hud(&mut static_frame, width as u32, height as u32);
    let mut frame = vec![0u8; pixel_count * 4];

    let row_bytes = (width as usize) * 4;
    // Send in horizontal strips of up to 32 rows so PutImage never exceeds X11 max request size.
    let strip_rows: usize = 32;
    let mut frame_idx: u64 = 0;

    while state.running.load(Ordering::Acquire) {
        if is_escape_key_down() {
            state.escaped.store(true, Ordering::Release);
            state.running.store(false, Ordering::Release);
            break;
        }

        let (cx, cy) = platform::get_cursor_position();
        let now_ms = state.elapsed_ms();
        let pulse_until = state.pulse_until_ms.load(Ordering::Relaxed);
        let activity_until = state.activity_until_ms.load(Ordering::Relaxed);
        let pulsing = now_ms < pulse_until;
        let active_flash = now_ms < activity_until;

        if frame_idx.is_multiple_of(2) || pulsing || active_flash {
            compose_dynamic_frame(
                &static_frame,
                &mut frame,
                left,
                top,
                width as u32,
                height as u32,
                cx,
                cy,
                now_ms,
                pulse_until,
                activity_until,
                state.click_x.load(Ordering::Relaxed),
                state.click_y.load(Ordering::Relaxed),
            );

            let mut y = 0usize;
            while y < height as usize {
                let h_chunk = strip_rows.min((height as usize) - y);
                let start = y * row_bytes;
                let end = (y + h_chunk) * row_bytes;
                let _ = conn.put_image(
                    ImageFormat::Z_PIXMAP,
                    win,
                    gc,
                    width as u16,
                    h_chunk as u16,
                    0,
                    y as i16,
                    0,
                    32,
                    &frame[start..end],
                );
                y += h_chunk;
            }
            let _ = conn.flush();
        }
        frame_idx = frame_idx.wrapping_add(1);
        thread::sleep(Duration::from_millis(16));
    }

    let _ = conn.free_gc(gc);
    let _ = conn.destroy_window(win);
    let _ = conn.free_colormap(colormap);
    let _ = conn.flush();
}

#[cfg(target_os = "linux")]
fn run_escape_only_loop(state: Arc<SharedOverlayState>) {
    while state.running.load(Ordering::Acquire) {
        if is_escape_key_down() {
            state.escaped.store(true, Ordering::Release);
            state.running.store(false, Ordering::Release);
            break;
        }
        thread::sleep(Duration::from_millis(16));
    }
}

// ===========================================================================
// MACOS BACKEND: Native AppKit Click-Through NSWindow on Helper Main Thread
// ===========================================================================
#[cfg(target_os = "macos")]
mod macos_overlay {
    use std::ffi::{c_char, c_void, CString};
    use std::io::{self, BufRead, Write};
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use std::thread;
    use std::time::Duration;

    use crate::platform;
    use crate::platform::macos::{CGPoint, CGRect, CGSize};

    use super::{compose_dynamic_frame, is_escape_key_down, render_static_hud, SharedOverlayState};

    type Id = *mut c_void;
    type Sel = *mut c_void;
    type CGColorSpaceRef = *const c_void;
    type CGDataProviderRef = *const c_void;
    type CGImageRef = *const c_void;

    // Premultiplied BGRA in little-endian memory:
    // kCGImageAlphaPremultipliedFirst (2) | kCGBitmapByteOrder32Little (2 << 12)
    const BITMAP_INFO_BGRA_PREMUL: u32 = 2 | (2 << 12);

    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
    }

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        fn CGColorSpaceRelease(space: CGColorSpaceRef);
        fn CGDataProviderCreateWithData(
            info: *mut c_void,
            data: *const c_void,
            size: usize,
            release_data: Option<extern "C" fn(*mut c_void, *const c_void, usize)>,
        ) -> CGDataProviderRef;
        fn CGDataProviderRelease(provider: CGDataProviderRef);
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: CGColorSpaceRef,
            bitmap_info: u32,
            provider: CGDataProviderRef,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> CGImageRef;
        fn CGImageRelease(image: CGImageRef);
    }

    unsafe fn cls(name: &str) -> Id {
        let cs = CString::new(name).expect("valid class name");
        unsafe { objc_getClass(cs.as_ptr()) }
    }

    unsafe fn sel(name: &str) -> Sel {
        let cs = CString::new(name).expect("valid selector");
        unsafe { sel_registerName(cs.as_ptr()) }
    }

    // Typed objc_msgSend wrappers (strictly ABI-safe on both aarch64 and x86_64 macOS)
    unsafe fn msg0(obj: Id, s: Sel) -> Id {
        let f: extern "C" fn(Id, Sel) -> Id = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        f(obj, s)
    }

    unsafe fn msg1_bool(obj: Id, s: Sel, v: bool) {
        let f: extern "C" fn(Id, Sel, i8) = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        f(obj, s, if v { 1 } else { 0 });
    }

    unsafe fn msg1_isize(obj: Id, s: Sel, v: isize) {
        let f: extern "C" fn(Id, Sel, isize) = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        f(obj, s, v);
    }

    unsafe fn msg1_usize(obj: Id, s: Sel, v: usize) {
        let f: extern "C" fn(Id, Sel, usize) = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        f(obj, s, v);
    }

    unsafe fn msg1_id(obj: Id, s: Sel, v: Id) {
        let f: extern "C" fn(Id, Sel, Id) = unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        f(obj, s, v);
    }

    unsafe fn msg_init_window(obj: Id, s: Sel, rect: CGRect, style: usize, backing: usize, defer: i8) -> Id {
        let f: extern "C" fn(Id, Sel, CGRect, usize, usize, i8) -> Id =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        f(obj, s, rect, style, backing, defer)
    }

    unsafe fn msg_next_event(obj: Id, s: Sel, mask: u64, date: Id, mode: Id, deq: i8) -> Id {
        let f: extern "C" fn(Id, Sel, u64, Id, Id, i8) -> Id =
            unsafe { std::mem::transmute(objc_msgSend as *const ()) };
        f(obj, s, mask, date, mode, deq)
    }

    pub fn run_macos_hud_main_thread(left: i32, top: i32, width: i32, height: i32) {
        if width <= 0 || height <= 0 {
            return;
        }

        let state = Arc::new(SharedOverlayState::new());
        let stdin_state = Arc::clone(&state);

        // Background thread reads cursor/activity/stop commands from parent stdin; exits on EOF.
        let _stdin_thread = thread::spawn(move || {
            let stdin = io::stdin();
            for line in stdin.lock().lines().map_while(Result::ok) {
                let mut parts = line.split_whitespace();
                match parts.next() {
                    Some("cursor") => {
                        if let (Some(x), Some(y), Some(c)) = (
                            parts.next().and_then(|s| s.parse::<i32>().ok()),
                            parts.next().and_then(|s| s.parse::<i32>().ok()),
                            parts.next().and_then(|s| s.parse::<u8>().ok()),
                        ) {
                            stdin_state.cursor_x.store(x, Ordering::Relaxed);
                            stdin_state.cursor_y.store(y, Ordering::Relaxed);
                            let now = stdin_state.elapsed_ms();
                            stdin_state
                                .activity_until_ms
                                .store(now.saturating_add(400), Ordering::Relaxed);
                            if c != 0 {
                                stdin_state.click_x.store(x, Ordering::Relaxed);
                                stdin_state.click_y.store(y, Ordering::Relaxed);
                                stdin_state
                                    .pulse_until_ms
                                    .store(now.saturating_add(600), Ordering::Relaxed);
                            }
                        }
                    }
                    Some("activity") => {
                        let until = stdin_state.elapsed_ms().saturating_add(400);
                        stdin_state
                            .activity_until_ms
                            .store(until, Ordering::Relaxed);
                    }
                    Some("stop") => {
                        stdin_state.running.store(false, Ordering::Release);
                        break;
                    }
                    _ => {}
                }
            }
            stdin_state.running.store(false, Ordering::Release);
        });

        unsafe {
            let pool = msg0(msg0(cls("NSAutoreleasePool"), sel("alloc")), sel("init"));

            let app = msg0(cls("NSApplication"), sel("sharedApplication"));
            // NSApplicationActivationPolicyAccessory = 1 (no Dock icon, no menu bar takeover)
            msg1_isize(app, sel("setActivationPolicy:"), 1);

            // Convert CG top-left origin to Cocoa bottom-left origin using primary display height
            let main_bounds = CGDisplayBounds(CGMainDisplayID());
            let cocoa_y = main_bounds.size.height - (f64::from(top) + f64::from(height));
            let frame_rect = CGRect {
                origin: CGPoint {
                    x: f64::from(left),
                    y: cocoa_y,
                },
                size: CGSize {
                    width: f64::from(width),
                    height: f64::from(height),
                },
            };

            let win_alloc = msg0(cls("NSWindow"), sel("alloc"));
            // styleMask = 0 (NSWindowStyleMaskBorderless), backing = 2 (NSBackingStoreBuffered)
            let win = msg_init_window(
                win_alloc,
                sel("initWithContentRect:styleMask:backing:defer:"),
                frame_rect,
                0,
                2,
                0,
            );
            if win.is_null() {
                let _ = msg0(pool, sel("drain"));
                return;
            }

            let clear_color = msg0(cls("NSColor"), sel("clearColor"));
            msg1_bool(win, sel("setOpaque:"), false);
            msg1_id(win, sel("setBackgroundColor:"), clear_color);
            msg1_bool(win, sel("setHasShadow:"), false);
            msg1_bool(win, sel("setIgnoresMouseEvents:"), true);
            // kCGScreenSaverWindowLevel = 1000
            msg1_isize(win, sel("setLevel:"), 1000);
            // CanJoinAllSpaces (1<<0) | Stationary (1<<4) | IgnoresCycle (1<<6) | FullScreenAuxiliary (1<<8)
            msg1_usize(
                win,
                sel("setCollectionBehavior:"),
                (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8),
            );

            let content_view = msg0(win, sel("contentView"));
            msg1_bool(content_view, sel("setWantsLayer:"), true);
            let layer = msg0(content_view, sel("layer"));
            let _ = msg0(win, sel("orderFrontRegardless"));

            let cs = CGColorSpaceCreateDeviceRGB();
            let pixel_count = (width as usize).saturating_mul(height as usize);
            let mut static_frame = vec![0u8; pixel_count * 4];
            render_static_hud(&mut static_frame, width as u32, height as u32);
            let mut frame = vec![0u8; pixel_count * 4];

            let ns_default_mode = msg0(cls("NSString"), sel("alloc"));
            let mode_str_c = CString::new("kCFRunLoopDefaultMode").unwrap();
            let init_utf8: extern "C" fn(Id, Sel, *const c_char) -> Id =
                std::mem::transmute(objc_msgSend as *const ());
            let run_loop_mode = init_utf8(
                ns_default_mode,
                sel("initWithUTF8String:"),
                mode_str_c.as_ptr(),
            );
            let distant_past = msg0(cls("NSDate"), sel("distantPast"));

            let mut frame_idx: u64 = 0;

            while state.running.load(Ordering::Acquire) {
                if is_escape_key_down() {
                    state.escaped.store(true, Ordering::Release);
                    state.running.store(false, Ordering::Release);
                    let mut out = io::stdout().lock();
                    let _ = writeln!(out, "escaped");
                    let _ = out.flush();
                    break;
                }

                // Drain pending AppKit events non-blockingly
                loop {
                    let ev = msg_next_event(
                        app,
                        sel("nextEventMatchingMask:untilDate:inMode:dequeue:"),
                        u64::MAX,
                        distant_past,
                        run_loop_mode,
                        1,
                    );
                    if ev.is_null() {
                        break;
                    }
                    msg1_id(app, sel("sendEvent:"), ev);
                }

                let (cx, cy) = platform::get_cursor_position();
                let now_ms = state.elapsed_ms();
                let pulse_until = state.pulse_until_ms.load(Ordering::Relaxed);
                let activity_until = state.activity_until_ms.load(Ordering::Relaxed);
                let pulsing = now_ms < pulse_until;
                let active_flash = now_ms < activity_until;

                if !layer.is_null() && (frame_idx.is_multiple_of(2) || pulsing || active_flash)
                {
                    compose_dynamic_frame(
                        &static_frame,
                        &mut frame,
                        left,
                        top,
                        width as u32,
                        height as u32,
                        cx,
                        cy,
                        now_ms,
                        pulse_until,
                        activity_until,
                        state.click_x.load(Ordering::Relaxed),
                        state.click_y.load(Ordering::Relaxed),
                    );

                    let provider = CGDataProviderCreateWithData(
                        std::ptr::null_mut(),
                        frame.as_ptr() as *const c_void,
                        frame.len(),
                        None,
                    );
                    if !provider.is_null() {
                        let cg_img = CGImageCreate(
                            width as usize,
                            height as usize,
                            8,
                            32,
                            (width as usize) * 4,
                            cs,
                            BITMAP_INFO_BGRA_PREMUL,
                            provider,
                            std::ptr::null(),
                            false,
                            0,
                        );
                        if !cg_img.is_null() {
                            msg1_id(layer, sel("setContents:"), cg_img as Id);
                            CGImageRelease(cg_img);
                        }
                        CGDataProviderRelease(provider);
                    }
                }

                frame_idx = frame_idx.wrapping_add(1);
                thread::sleep(Duration::from_millis(16));
            }

            if !cs.is_null() {
                CGColorSpaceRelease(cs);
            }
            let _ = msg0(win, sel("close"));
            let _ = msg0(pool, sel("drain"));
        }
    }
}

// ===========================================================================
// PURE SAFE RUST 32-bit Premultiplied BGRA Rendering + Anti-Aliased Google Sans
// (Shared identically across Windows, macOS, and Linux!)
// ===========================================================================
#[allow(clippy::too_many_arguments)]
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
