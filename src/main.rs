#![forbid(unsafe_code)]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::json;

use computerdive::config::{ComputerdiveConfig, ImageFormat};
use computerdive::controller::ComputerController;
use computerdive::coordinates::CoordinateSpace;
use computerdive::mcp::McpServer;
use computerdive::VERSION;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("serve");

    match cmd {
        "serve" => {
            let mut server = McpServer::new(ComputerdiveConfig::from_env());
            if let Err(e) = server.run_stdio() {
                eprintln!("computerdive stdio error: {e}");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        "check" => {
            let ctrl = ComputerController::new(ComputerdiveConfig::from_env());
            let payload = json!({
                "engine": "rust",
                "platform": computerdive::platform::platform_name(),
                "version": VERSION,
                "dpi_mode": ctrl.dpi_mode(),
                "failsafe_enabled": ctrl.config().failsafe_enabled,
                "dry_run": ctrl.config().dry_run,
                "allow_dangerous_hotkeys": ctrl.config().allow_dangerous_hotkeys,
                "monitors": ctrl.list_monitors(),
                "active_window": ctrl.get_active_window(),
                "visible_windows_count": ctrl.list_windows(None).len(),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
            );
            ExitCode::SUCCESS
        }
        "screenshot" => run_screenshot_cli(&args[1..]),
        "overlay" => run_overlay_cli(&args[1..]),
        "__overlay-hud" => run_overlay_hud_helper(&args[1..]),
        "-h" | "--help" | "help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "-V" | "--version" => {
            println!("computerdive {VERSION} (rust)");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("Unknown command: {other}\n");
            print_help();
            ExitCode::FAILURE
        }
    }
}

fn run_screenshot_cli(args: &[String]) -> ExitCode {
    let mut output = PathBuf::from("computerdive_test.jpg");
    let mut monitor: usize = 1;
    let mut max_width: u32 = 1280;
    let mut fmt = ImageFormat::Jpeg;
    let mut show_grid = false;
    let mut draw_cursor = true;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    output = PathBuf::from(v);
                }
            }
            "-m" | "--monitor" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    monitor = v;
                }
            }
            "--max-width" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    max_width = v;
                }
            }
            "--format" => {
                i += 1;
                if let Some(f) = args.get(i).and_then(|s| ImageFormat::from_str_opt(s)) {
                    fmt = f;
                }
            }
            "--grid" => show_grid = true,
            "--no-cursor" => draw_cursor = false,
            _ => {}
        }
        i += 1;
    }

    let mut ctrl = ComputerController::new(ComputerdiveConfig::from_env());
    match ctrl.screenshot(
        Some(monitor),
        None,
        CoordinateSpace::Image,
        false,
        Some(max_width),
        Some(fmt),
        None,
        draw_cursor,
        show_grid,
    ) {
        Ok(shot) => {
            if let Some(parent) = output.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            if let Err(e) = fs::write(&output, &shot.image_bytes) {
                eprintln!("Failed to save screenshot: {e}");
                return ExitCode::FAILURE;
            }
            let out = json!({
                "saved_to": output.to_string_lossy(),
                "metadata": shot.metadata(),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into())
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Screenshot failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_overlay_cli(args: &[String]) -> ExitCode {
    let mut seconds: u64 = 10;
    let mut monitor: usize = 1;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-s" | "--seconds" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    seconds = v;
                }
            }
            "-m" | "--monitor" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    monitor = v;
                }
            }
            _ => {}
        }
        i += 1;
    }

    let mut ov = computerdive::overlay::OverlayHandle::start(monitor);
    println!("Computerdive blue HUD overlay active. Press Escape to leave Computerdive...");
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < seconds {
        if ov.is_escaped() {
            println!("Escape pressed — left Computerdive cleanly.");
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    ov.stop();
    ExitCode::SUCCESS
}

fn run_overlay_hud_helper(args: &[String]) -> ExitCode {
    let mut left: i32 = 0;
    let mut top: i32 = 0;
    let mut width: i32 = 1920;
    let mut height: i32 = 1080;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--left" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    left = v;
                }
            }
            "--top" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    top = v;
                }
            }
            "--width" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    width = v;
                }
            }
            "--height" => {
                i += 1;
                if let Some(v) = args.get(i).and_then(|s| s.parse().ok()) {
                    height = v;
                }
            }
            _ => {}
        }
        i += 1;
    }
    computerdive::overlay::run_overlay_hud_subprocess(left, top, width, height);
    ExitCode::SUCCESS
}

fn print_help() {
    println!(
        "computerdive {VERSION} (Rust) — Antigravity-native Cross-Platform Computer Use (Windows, macOS, Linux)\n\n\
         USAGE:\n\
           computerdive serve                 Run the MCP stdio server (default)\n\
           computerdive check                 Inspect platform, DPI mode, monitors, windows, and safety config\n\
           computerdive screenshot [OPTIONS]  Capture a test screenshot to disk\n\
           computerdive overlay [OPTIONS]     Preview the live blue HUD + Google Sans ESC banner\n\n\
         SCREENSHOT OPTIONS:\n\
           -o, --output <PATH>      Output path (default: computerdive_test.jpg)\n\
           -m, --monitor <INDEX>    Monitor index (1=primary, 0=all)\n\
               --max-width <PX>     Max width in pixels (default: 1280, 0=native)\n\
               --format <jpeg|png>  Image format (default: jpeg)\n\
               --grid               Overlay 0..1000 coordinate grid\n\
               --no-cursor          Disable cursor crosshair overlay"
    );
}
