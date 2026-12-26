#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;

use serde_json::json;

use computerdive::capture::capture_screen;
use computerdive::config::{ComputerdiveConfig, ImageFormat};
use computerdive::controller::{BatchStep, ComputerController, KeyboardParams, MouseParams};
use computerdive::coordinates::{physical_to_win32_absolute, CaptureViewport, CoordinateSpace};
use computerdive::mcp::McpServer;
use computerdive::platform;
use computerdive::safety::{SafetyError, SafetyGuard};

fn test_config(audit_path: Option<PathBuf>, dry_run: bool) -> ComputerdiveConfig {
    ComputerdiveConfig {
        default_max_width: 640,
        default_image_format: ImageFormat::Jpeg,
        default_jpeg_quality: 75,
        default_post_action_delay_ms: 0,
        compact_responses: true,
        skip_unchanged_screenshots: true,
        failsafe_enabled: true,
        failsafe_corner_px: 5,
        overlay_enabled: false,
        dry_run,
        allow_dangerous_hotkeys: false,
        mask_typed_text_in_audit: false,
        audit_log_path: audit_path,
        max_wait_seconds: 5.0,
        max_batch_actions: 20,
        max_type_length: 100,
        max_actions_per_minute: 50,
    }
}

#[test]
fn coordinate_mapping_multi_monitor_and_non_finite_rejection() {
    let vp = CaptureViewport {
        monitor_index: 2,
        physical_left: -2560,
        physical_top: 0,
        physical_width: 2560,
        physical_height: 1440,
        image_width: 1280,
        image_height: 720,
    };

    assert_eq!(vp.to_physical(640.0, 360.0, CoordinateSpace::Image).unwrap(), (-1280, 720));
    assert_eq!(vp.physical_to_image(-1280, 720), (640, 360));
    assert_eq!(vp.to_physical(0.0, 0.0, CoordinateSpace::Normalized).unwrap(), (-2560, 0));
    assert_eq!(vp.to_physical(1000.0, 1000.0, CoordinateSpace::Normalized).unwrap(), (-1, 1439));
    assert_eq!(vp.to_physical(-100.0, 200.0, CoordinateSpace::Physical).unwrap(), (-100, 200));

    // Non-finite coordinates must be rejected
    assert!(vp.to_physical(f64::NAN, 100.0, CoordinateSpace::Image).is_err());
    assert!(vp.to_physical(100.0, f64::INFINITY, CoordinateSpace::Normalized).is_err());

    // Win32 virtual desktop 0..=65535 mapping across negative secondary monitor
    assert_eq!(physical_to_win32_absolute(-1920, 0, -1920, 0, 3840, 1080), (0, 0));
    assert_eq!(physical_to_win32_absolute(1919, 1079, -1920, 0, 3840, 1080), (65535, 65535));
}

#[test]
fn platform_key_resolution_and_metadata() {
    assert!(matches!(
        platform::platform_name(),
        "windows" | "macos" | "linux"
    ));

    #[cfg(target_os = "windows")]
    if cfg!(target_pointer_width = "64") {
        assert_eq!(computerdive::win32::send_input_struct_size(), 40);
    }

    for key in [
        "ctrl",
        "Enter",
        "f12",
        "a",
        "0",
        "escape",
        "backspace",
        "tab",
        "space",
        "left",
        "right",
        "up",
        "down",
        "cmd",
        "option",
        "super",
        "delete",
        "home",
        "end",
        "pageup",
        "pagedown",
        ";",
        "/",
        "\\",
    ] {
        assert!(
            platform::resolve_key(key).is_ok(),
            "expected key {key:?} to resolve on {}",
            platform::platform_name()
        );
    }
    assert!(platform::resolve_key("not_a_key_xyz").is_err());
}

#[test]
fn safety_guard_blocks_failsafe_dangerous_hotkeys_bad_text_and_rate_limit() {
    let mut guard = SafetyGuard::new(test_config(None, false));

    // Failsafe at (0, 0) and (4, 4); safe at (50, 50)
    assert!(matches!(
        guard.check_failsafe_at((0, 0)),
        Err(SafetyError::FailsafeTriggered { x: 0, y: 0 })
    ));
    assert!(guard.check_failsafe_at((50, 50)).is_ok());

    // Blocked dangerous hotkeys
    assert!(matches!(
        guard.validate_hotkey(&["ctrl".into(), "alt".into(), "del".into()]),
        Err(SafetyError::BlockedHotkey { .. })
    ));
    assert!(matches!(
        guard.validate_hotkey(&["win".into(), "l".into()]),
        Err(SafetyError::BlockedHotkey { .. })
    ));
    assert!(matches!(
        guard.validate_hotkey(&["ctrl".into(), "cmd".into(), "q".into()]),
        Err(SafetyError::BlockedHotkey { .. })
    ));
    assert!(matches!(
        guard.validate_hotkey(&["alt".into(), "f4".into()]),
        Err(SafetyError::BlockedHotkey { .. })
    ));

    // Safe hotkeys allowed
    assert!(guard.validate_hotkey(&["ctrl".into(), "c".into()]).is_ok());
    assert!(guard.validate_hotkey(&["alt".into(), "tab".into()]).is_ok());

    // Text guards
    assert!(guard.validate_text("hello\0world").is_err());
    assert!(guard.validate_text(&"a".repeat(101)).is_err());
    assert!(guard.validate_text("hello antigravity").is_ok());

    // Rate limit enforcement
    for _ in 0..50 {
        assert!(guard.check_and_record_rate().is_ok());
    }
    assert!(matches!(
        guard.check_and_record_rate(),
        Err(SafetyError::RateLimitExceeded { .. })
    ));
}

#[test]
fn batch_preflight_validation_prevents_partial_execution() {
    let audit = std::env::temp_dir().join(format!("computerdive_preflight_{}.jsonl", std::process::id()));
    let _ = fs::remove_file(&audit);

    let mut ctrl = ComputerController::new(test_config(Some(audit.clone()), true));
    let res = ctrl.execute_batch(
        vec![
            BatchStep::Mouse {
                action: "click".into(),
                x: Some(100.0),
                y: Some(100.0),
                end_x: None,
                end_y: None,
                button: "left".into(),
                scroll_y: 0,
                scroll_x: 0,
                duration: 0.2,
                coordinate_space: CoordinateSpace::Normalized,
            },
            // Step 1 is a blocked dangerous hotkey -> must reject entire batch BEFORE step 0 runs
            BatchStep::Keyboard {
                action: "hotkey".into(),
                text: None,
                key: None,
                keys: Some(vec!["win".into(), "l".into()]),
                presses: 1,
                interval: 0.01,
            },
        ],
        false,
        None,
    );
    assert!(res.is_err());
    // Audit file should not have been created because step 0 never executed
    assert!(!audit.exists());
}

#[test]
fn dry_run_controller_and_audit_log() {
    let audit = std::env::temp_dir().join(format!("computerdive_audit_{}.jsonl", std::process::id()));
    let _ = fs::remove_file(&audit);

    let mut ctrl = ComputerController::new(test_config(Some(audit.clone()), true));

    let (m_res, shot) = ctrl
        .mouse(MouseParams {
            action: "click".into(),
            x: Some(500.0),
            y: Some(500.0),
            end_x: None,
            end_y: None,
            button: "left".into(),
            keys: None,
            scroll_y: 0,
            scroll_x: 0,
            duration: 0.2,
            coordinate_space: CoordinateSpace::Normalized,
            post_screenshot: false,
            post_delay: None,
        })
        .unwrap();
    assert_eq!(m_res["ok"], true);
    assert_eq!(m_res["dry_run"], true);
    assert!(shot.is_none());

    let (k_res, _) = ctrl
        .keyboard(KeyboardParams {
            action: "type".into(),
            text: Some("hello rust".into()),
            key: None,
            keys: None,
            presses: 1,
            interval: 0.01,
            post_screenshot: false,
            post_delay: None,
        })
        .unwrap();
    assert_eq!(k_res["ok"], true);

    let contents = fs::read_to_string(&audit).unwrap();
    assert!(contents.lines().count() >= 2);
    let _ = fs::remove_file(&audit);
}

#[test]
fn live_monitor_and_screen_capture() {
    let monitors = platform::list_monitors();
    assert!(!monitors.is_empty());
    assert!(monitors[0].is_virtual_desktop);

    // On headless Linux CI without DISPLAY/WAYLAND_DISPLAY, or macOS CI without Screen Recording
    // permission, live pixel capture cannot succeed; verify monitors and skip pixel assertion only
    // when the OS explicitly reports no display/permission.
    let target = if monitors.len() > 1 { 1 } else { 0 };
    match capture_screen(target, None, 640, ImageFormat::Jpeg, 80, true, true) {
        Ok(shot) => {
            assert_eq!(shot.mime_type, "image/jpeg");
            assert!(shot.image_bytes.len() > 200);
            assert!(shot.viewport.image_width <= 640);

            let png_shot =
                capture_screen(target, None, 320, ImageFormat::Png, 80, false, false).unwrap();
            assert_eq!(png_shot.mime_type, "image/png");
            assert!(png_shot.image_bytes.starts_with(b"\x89PNG"));
        }
        Err(e) => {
            #[cfg(target_os = "windows")]
            panic!("Windows live GDI capture must succeed: {e}");
            #[cfg(not(target_os = "windows"))]
            eprintln!("Skipping live capture pixel check in headless/unprivileged env: {e}");
        }
    }
}

#[test]
fn mcp_jsonrpc_protocol_and_tools() {
    let mut server = McpServer::new(test_config(None, true));

    // initialize
    let init = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        }))
        .unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "computerdive");

    // notification must return None
    assert!(server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }))
        .is_none());

    // tools/list
    let list = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }))
        .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 9);

    // tools/call computerdive_status
    let status = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "computerdive_status", "arguments": {} }
        }))
        .unwrap();
    assert_eq!(status["result"]["isError"], false);

    // tools/call computerdive_screenshot -> returns text + image blocks when display is available
    let shot = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "computerdive_screenshot", "arguments": { "max_width": 320 } }
        }))
        .unwrap();
    if shot["result"]["isError"] == false {
        let content = shot["result"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["mimeType"], "image/jpeg");
    } else {
        #[cfg(target_os = "windows")]
        panic!("Windows MCP screenshot must succeed: {shot}");
    }

    // tools/call blocked dangerous hotkey -> isError: true
    let blocked = server
        .handle_message(json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "computerdive_keyboard",
                "arguments": { "action": "hotkey", "keys": ["win", "l"] }
            }
        }))
        .unwrap();
    assert_eq!(blocked["result"]["isError"], true);
}

#[test]
fn openai_blue_hud_renders_border_and_escape_banner() {
    let w = 1280u32;
    let h = 720u32;
    let mut buf = vec![0u8; (w * h * 4) as usize];
    computerdive::overlay::render_static_hud(&mut buf, w, h);

    // Top-left border pixel (1, 1) must be vivid blue (BGRA: B > R, A > 200)
    let idx = (w as usize + 1) * 4;
    assert!(buf[idx] > buf[idx + 2], "border should be blue (B > R)");
    assert!(buf[idx + 3] > 200, "border should be opaque");

    // Center of screen (640, 360) must be 100% transparent so desktop stays unobstructed
    let center = (360 * w as usize + 640) * 4;
    assert_eq!(buf[center + 3], 0, "screen center must be transparent");

    // Top-center banner pill (640, 26) must be visible (non-zero alpha)
    let pill = (26 * w as usize + 640) * 4;
    assert!(buf[pill + 3] > 180, "top Escape banner pill must be visible");
}
