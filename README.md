<p align="center">
  <img src="docs/images/banner.jpg" alt="ComputerDive — Cross-Platform Antigravity-Native Computer Use in Rust" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.80%2B-orange?logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Platforms-Windows%20%7C%20macOS%20%7C%20Linux-0078D6" alt="Windows | macOS | Linux" />
  <img src="https://img.shields.io/badge/Antigravity-Native%20Plugin%20%26%20%2Fcomputerdive-3B82F6" alt="Antigravity Plugin" />
  <img src="https://img.shields.io/badge/Core-forbid(unsafe__code)-10B981" alt="Safe Core" />
  <img src="https://img.shields.io/badge/License-MIT-blue" alt="MIT License" />
</p>

<h3 align="center">
  A cross-platform, Antigravity-native Computer Use engine written in Rust for <strong>Windows</strong>, <strong>macOS</strong>, and <strong>Linux</strong> — featuring a live glowing blue HUD, anti-aliased Google Sans <code>ESC</code> kill-switch banner, DPI/Retina-accurate control, strict safety guards, and a token-efficient MCP server.
</h3>

---

## Overview

**ComputerDive** gives AI agents direct, reliable visual control over desktop operating systems through a single lightweight Rust binary and a lean JSON-RPC 2.0 MCP server. Every OS backend uses native system APIs with zero runtime interpreters, strict memory safety across the core (`#![forbid(unsafe_code)]`), and consistent behavior across Windows 10/11, macOS (Apple Silicon & Intel), and Linux (X11 / XWayland / Wayland).

---

## Live HUD Preview

Whenever ComputerDive is active on **Windows**, **macOS**, or **Linux**, a native click-through transparent overlay frames the active monitor with a **glowing electric-blue border**, an animated cyan-blue activity edge glow, a live **blue cursor ring with dual-ring click ripples**, and a top-center **Google Sans** pill reading **`Press ESC if you want to leave Computerdive`**:

<p align="center">
  <img src="docs/images/hud-preview.jpg" alt="ComputerDive Live Blue HUD with Google Sans Press ESC Banner" width="92%" />
</p>

Pressing **`ESC`** at any instant immediately closes the HUD, releases any held mouse buttons, and halts automation (`SafetyError::UserEscaped`).

---

## Platform Support Matrix

Every feature is natively implemented with full parity across all three desktop operating systems:

| Capability | Windows (10 / 11) | macOS (Apple Silicon & Intel) | Linux (X11 / XWayland / Wayland) |
| :--- | :--- | :--- | :--- |
| **Screen Capture** | GDI `BitBlt` (`SRCCOPY \| CAPTUREBLT`) + `GetDIBits` | CoreGraphics `CGWindowListCreateImage` (Retina-aware, `screencapture` fallback) | Pure-Rust `x11rb` `GetImage` (Wayland `grim` fallback) |
| **Display & DPI** | Per-Monitor DPI V2 (`EnumDisplayMonitors`) | CoreGraphics global display points (`CGGetActiveDisplayList`) | XRandR multi-monitor (`randr_get_screen_resources_current`) |
| **Mouse & Drag** | Hardware `SendInput` (`MOUSEEVENTF_VIRTUALDESK`) | `CGEventCreateMouseEvent` (`ClickState`, `MouseDragged`, 2-axis scroll) | XTest `fake_input` (motion, buttons, wheel 4–7, eased drag) |
| **Keyboard & Unicode** | Hardware `SendInput` + `KEYEVENTF_UNICODE` | `CGEventCreateKeyboardEvent` + `CGEventKeyboardSetUnicodeString` | XTest KeySym → live keymap + dynamic Unicode keycode binding |
| **Window Management** | `EnumWindows`, `GetForegroundWindow`, `ShowWindow` | `CGWindowListCopyWindowInfo` + System Events AppleScript | EWMH (`_NET_CLIENT_LIST`, `_NET_ACTIVE_WINDOW`, `_NET_WM_STATE`) |
| **Clipboard** | Native UTF-16 `CF_UNICODETEXT` | Native `pbcopy` / `pbpaste` (UTF-8) | `xclip`, `xsel`, or `wl-copy` / `wl-paste` |
| **Click-Through HUD** | Win32 `UpdateLayeredWindow` (`WS_EX_TRANSPARENT`) | AppKit borderless `NSWindow` (`setIgnoresMouseEvents:YES`) via main-thread helper | X11 32-bit ARGB override-redirect window + empty XShape input region |
| **16ms `ESC` Kill-Switch** | `GetAsyncKeyState(VK_ESCAPE)` | `CGEventSourceKeyState(kVK_Escape)` | X11 `query_keymap` (`XK_Escape`) |

---

## System Architecture

<p align="center">
  <img src="docs/images/architecture.jpg" alt="ComputerDive Rust System Architecture" width="100%" />
</p>

### Module Breakdown

| Module | Safety Guarantee | Responsibility |
| :--- | :--- | :--- |
| [`src/mcp.rs`](src/mcp.rs) | `#![forbid(unsafe_code)]` | Zero-overhead JSON-RPC 2.0 stdio MCP server exposing 9 lean tools with compact JSON & native `image` blocks. |
| [`src/controller.rs`](src/controller.rs) | `#![forbid(unsafe_code)]` | Orchestrates HUD lifecycle, pre-flight batch validation, duplicate-frame deduplication, and input/window/clipboard operations. |
| [`src/safety.rs`](src/safety.rs) | `#![forbid(unsafe_code)]` | Top-left `(0, 0)` failsafe, `ESC` kill-switch, blocked dangerous hotkeys (`Ctrl+Alt+Del`, `Win/Super+L`, `Ctrl+Cmd+Q`, `Alt+F4`), text/NUL validation, rate limiter, and JSONL audit log. |
| [`src/capture.rs`](src/capture.rs) | `#![forbid(unsafe_code)]` | Lanczos3 downscaling, glowing blue cursor pointer + ring overlay, optional `0..1000` coordinate grid, 64-bit FNV-1a perceptual frame hash, and JPEG/PNG base64 encoding. |
| [`src/coordinates.rs`](src/coordinates.rs) | `#![forbid(unsafe_code)]` | Bidirectional DPI/Retina-aware coordinate mapping across `image`, `normalized` (`0..1000`), `physical`, and Win32 virtual-desktop (`0..65535`) spaces, including negative multi-monitor offsets. |
| [`src/config.rs`](src/config.rs) | `#![forbid(unsafe_code)]` | Environment-driven runtime configuration with safe defaults and bounds clamping. |
| [`src/platform/mod.rs`](src/platform/mod.rs) | Cross-platform dispatch | Unified OS abstraction (`MonitorInfo`, `WindowInfo`, `CapturedImage`, `PlatformError`) routing to Windows, macOS, or Linux. |
| [`src/platform/windows.rs`](src/platform/windows.rs) | Isolated FFI + RAII `Drop` guards | Official Microsoft `windows` crate (`0.58`) with RAII handle guards for GDI, clipboard, and `SendInput`. |
| [`src/platform/macos.rs`](src/platform/macos.rs) | Isolated FFI + RAII `Drop` guards | Direct Apple CoreGraphics & CoreFoundation framework bindings with RAII `CFRelease` / `CGImageRelease` guards. |
| [`src/platform/linux.rs`](src/platform/linux.rs) | `#![forbid(unsafe_code)]` | 100% pure-Rust `x11rb` backend (XRandR, XTest, EWMH) — requires zero C X11 dev libraries to compile. |
| [`src/overlay.rs`](src/overlay.rs) | Cross-platform HUD engine | Shared safe Rust premultiplied BGRA compositor + embedded [`GoogleSans.ttf`](assets/fonts/GoogleSans.ttf) (`fontdue`) driving native Win32, AppKit, and X11 click-through windows. |

---

## Quick Start — Global Antigravity Install (`/computerdive`)

Install **ComputerDive** once globally so `/computerdive` is available across every Antigravity workspace on your machine.

### Windows (PowerShell)

**Prerequisites:** Rust toolchain (`rustup` / `cargo`) + Visual Studio 2022 C++ Build Tools (auto-located by `build-release.ps1`).

```powershell
git clone https://github.com/Yahiaashry/ComputerDive.git
cd ComputerDive
.\scripts\install-global.ps1
```

To uninstall:
```powershell
.\scripts\uninstall-global.ps1
```

### macOS (Bash / Zsh — Apple Silicon & Intel)

**Prerequisites:** Rust toolchain (`rustup` / `cargo`) + Xcode Command Line Tools (`xcode-select --install`).

```bash
git clone https://github.com/Yahiaashry/ComputerDive.git
cd ComputerDive
./scripts/install-global.sh
```

> **macOS Permissions:** Grant **Screen Recording** and **Accessibility** permissions to your terminal / Antigravity in **System Settings → Privacy & Security**.

To uninstall:
```bash
./scripts/uninstall-global.sh
```

### Linux (Bash / Zsh — X11 / XWayland / Wayland)

**Prerequisites:** Rust toolchain (`rustup` / `cargo`) only — no C X11 development headers required. For clipboard operations, install `xclip` or `xsel` (or `wl-clipboard` + `grim` on pure Wayland).

```bash
git clone https://github.com/Yahiaashry/ComputerDive.git
cd ComputerDive
./scripts/install-global.sh
```

To uninstall:
```bash
./scripts/uninstall-global.sh
```

### Using `/computerdive` in Antigravity

1. Open **Antigravity → Plugins / Customizations** and confirm **Computerdive** is enabled (refresh or restart Antigravity once after installing).
2. In any chat, invoke `/computerdive`:
   ```text
   /computerdive search Google Images for a cute cat photo and save it to my Downloads folder
   ```
   ```text
   /computerdive open a text editor, write a quick project checklist, and save it to my Desktop
   ```

---

## Token-Efficiency Engine

ComputerDive is engineered to minimize multimodal AI token usage without compromising click or typing precision:

| Optimization | Mechanism | Token Savings |
| :--- | :--- | :--- |
| **64-bit Frame Deduplication** | Computes a fast quantized FNV-1a perceptual hash on every capture; unchanged frames return `{"ok":true,"unchanged":true}` instead of re-sending identical images. | **~100%** on unchanged frames |
| **Compact JSON Responses** | Emits minimal payloads like `{"cur":[512,288],"img":[1024,576],"ok":true,"win":"..."}` and `{"ok":true,"n":5}`. | **~88%** fewer response text tokens |
| **Smart Default Resolution** | Defaults to `1024px` wide JPEG (quality `75`) with `region=[x,y,w,h]` zoom for fine UI controls. | **~35–50%** fewer vision tokens |
| **Active-Window Cropping** | `active_window_only: true` captures only the foreground window while keeping click coordinates exact. | **~40–70%** fewer pixels |
| **Atomic Action Batching** | `computerdive_action_batch` executes multi-step sequences (click → select → type → Enter) in a single tool call with one post-action screenshot. | **3×–5×** fewer LLM round-trips |
| **Lean MCP Tool Schemas** | Concise JSON schemas reduce fixed per-turn context overhead across long sessions. | **~60%** smaller schema payload |

---

## Safety by Construction

- **Memory Safety:** `#![forbid(unsafe_code)]` across all core modules and the entire Linux backend; isolated Windows and macOS FFI layers enforce RAII `Drop` guards to prevent handle and memory leaks.
- **Instant `ESC` Kill-Switch:** Pressing **`ESC`** at any moment immediately closes the HUD, releases any held mouse buttons, and aborts automation.
- **Top-Left `(0, 0)` Failsafe:** Moving the cursor into the top-left corner immediately aborts input injection (including mid-drag).
- **Pre-Flight Batch Validation:** Every step in `computerdive_action_batch` is validated before step `0` executes, preventing partial side effects from malformed or blocked later steps.
- **Blocked Dangerous Hotkeys:** Blocks `Ctrl+Alt+Delete`, `Win/Super+L`, `Ctrl+Cmd+Q`, and `Alt+F4` by default (`COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS=false`).
- **Input Guards, Rate Limiting & Audit Log:** Rejects `NaN`/infinite coordinates, NUL bytes, oversized typing payloads (`max_type_length=4000`), and runaway loops (`max_actions_per_minute=300`), while appending structured JSONL entries to `~/.computerdive/audit.jsonl`.

---

## MCP Tools Reference

| Tool | Description |
| :--- | :--- |
| `computerdive_screenshot` | Capture monitor, `active_window_only`, or zoomed `region=[x,y,w,h]` with blue cursor & optional `0..1000` grid |
| `computerdive_mouse` | `move`, `click`, `double_click`, `triple_click`, `right_click`, `middle_click`, `down`, `up`, `drag`, `scroll` + `wheel` alias & modifier `keys` |
| `computerdive_keyboard` | `type` (full native Unicode), `press`, `hotkey`, `key_down`, `key_up` |
| `computerdive_action_batch` | Pre-flight validated atomic sequence of `mouse`, `keyboard`, and `wait` steps + optional final screenshot |
| `computerdive_wait` | Interruptible (`ESC`-aware) wait + deduplicated post-screenshot |
| `computerdive_windows` | `list_monitors`, `list_windows`, `get_active`, `focus`, `minimize`, `maximize`, `restore` |
| `computerdive_clipboard` | `read` / `write` UTF-8 / Unicode text on the system clipboard |
| `computerdive_overlay` | `start`, `stop`, or check `status` of the live blue HUD frame & `ESC` exit state |
| `computerdive_status` | Inspect platform, Rust version, DPI mode, monitors, active window, and safety configuration |

---

## CLI & Configuration

### Building & Running Locally

**Windows (PowerShell):**
```powershell
.\scripts\build-release.ps1
cargo test
.\target\release\computerdive.exe check
.\target\release\computerdive.exe overlay --seconds 15
.\target\release\computerdive.exe screenshot -o test.jpg --grid
.\target\release\computerdive.exe serve
```

**macOS & Linux (Bash / Zsh):**
```bash
./scripts/build-release.sh
cargo test
./target/release/computerdive check
./target/release/computerdive overlay --seconds 15
./target/release/computerdive screenshot -o test.jpg --grid
./target/release/computerdive serve
```

### Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `COMPUTERDIVE_OVERLAY` | `true` | Automatically display the glowing blue HUD & Google Sans `ESC` banner during sessions |
| `COMPUTERDIVE_MAX_WIDTH` | `1024` | Max screenshot width in pixels (`0` = native unscaled resolution) |
| `COMPUTERDIVE_IMAGE_FORMAT` | `jpeg` | Output image format (`jpeg` or `png`) |
| `COMPUTERDIVE_JPEG_QUALITY` | `75` | JPEG compression quality (`1..95`) |
| `COMPUTERDIVE_COMPACT_RESPONSES` | `true` | Emit compact JSON responses to minimize LLM token consumption |
| `COMPUTERDIVE_SKIP_UNCHANGED` | `true` | Omit duplicate unchanged screenshots (`unchanged: true`) |
| `COMPUTERDIVE_FAILSAFE` | `true` | Abort input if the physical cursor is in the top-left `(0, 0)` corner |
| `COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS` | `false` | Permit `Ctrl+Alt+Del`, `Win/Super+L`, `Ctrl+Cmd+Q`, and `Alt+F4` |
| `COMPUTERDIVE_DRY_RUN` | `false` | Simulate all actions without injecting OS mouse/keyboard input |
| `COMPUTERDIVE_AUDIT_LOG` | `~/.computerdive/audit.jsonl` | Path to JSONL audit log (`off` to disable) |
| `COMPUTERDIVE_MASK_AUDIT_TEXT` | `false` | Redact typed text payloads in audit log entries |

---

## Repository Structure

```text
ComputerDive/
├── Cargo.toml
├── LICENSE
├── README.md
├── .github/
│   └── workflows/
│       └── ci.yml                         # Multi-OS CI matrix (Windows, macOS, Linux + Xvfb)
├── assets/
│   └── fonts/
│       └── GoogleSans.ttf                 # Embedded Google Sans TrueType font
├── docs/
│   └── images/
│       ├── banner.jpg                     # Hero banner & logo
│       ├── architecture.jpg               # System architecture diagram
│       └── hud-preview.jpg                # Live HUD preview
├── src/
│   ├── lib.rs                             # Crate root
│   ├── main.rs                            # CLI (serve, check, screenshot, overlay)
│   ├── config.rs                          # Environment config (#![forbid(unsafe_code)])
│   ├── coordinates.rs                     # DPI/Retina coordinate mapper (#![forbid(unsafe_code)])
│   ├── safety.rs                          # Failsafe, hotkeys, rate limit, audit (#![forbid(unsafe_code)])
│   ├── capture.rs                         # Resize, cursor ring, grid, frame hash (#![forbid(unsafe_code)])
│   ├── controller.rs                      # Orchestrator & pre-flight batch (#![forbid(unsafe_code)])
│   ├── mcp.rs                             # JSON-RPC 2.0 stdio MCP server (#![forbid(unsafe_code)])
│   ├── overlay.rs                         # Cross-platform click-through blue HUD + ESC watcher
│   └── platform/
│       ├── mod.rs                         # Cross-platform OS abstraction & dispatch
│       ├── windows.rs                     # Win32 GDI, SendInput, HWND, UTF-16 clipboard
│       ├── macos.rs                       # CoreGraphics, CoreFoundation, CGEvent, pbcopy/pbpaste
│       └── linux.rs                       # Pure-Rust x11rb (XRandR, XTest, EWMH, Wayland fallbacks)
├── tests/
│   └── integration.rs                     # Cross-platform integration & safety test suite
├── .agents/plugins/computerdive/          # Antigravity plugin bundle (/computerdive)
│   ├── plugin.json
│   ├── mcp_config.json
│   ├── assets/logo.svg
│   ├── skills/computerdive/SKILL.md
│   └── rules/AGENTS.md
└── scripts/
    ├── build-release.ps1                  # Windows MSVC release builder
    ├── install-global.ps1                 # Windows global Antigravity installer
    ├── uninstall-global.ps1               # Windows global uninstaller
    ├── build-release.sh                   # macOS / Linux release builder
    ├── install-global.sh                  # macOS / Linux global Antigravity installer
    └── uninstall-global.sh                # macOS / Linux global uninstaller
```

---

## License

Released under the [MIT License](LICENSE). Built for [Google Antigravity](https://github.com/Yahiaashry/ComputerDive).
