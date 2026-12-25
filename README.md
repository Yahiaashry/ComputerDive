<p align="center">
  <img src="docs/images/banner.jpg" alt="ComputerDive — Antigravity-Native Windows Computer Use in Rust" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-1.80%2B-orange?logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D6?logo=windows&logoColor=white" alt="Windows" />
  <img src="https://img.shields.io/badge/Antigravity-Native%20Plugin%20%26%20%2Fcomputerdive-3B82F6" alt="Antigravity Plugin" />
  <img src="https://img.shields.io/badge/Core-forbid(unsafe__code)-10B981" alt="Safe Core" />
  <img src="https://img.shields.io/badge/License-MIT-blue" alt="MIT License" />
</p>

<h3 align="center">
  An Antigravity-native, OpenAI-style Windows Computer Use engine written in pure Rust — featuring a glowing blue live HUD, Google Sans <code>ESC</code> kill-switch banner, Per-Monitor DPI V2 precision, strict safety guards, and a token-efficient MCP server.
</h3>

---

## Live HUD Preview

Whenever ComputerDive is active, a click-through, per-pixel alpha Win32 overlay surrounds your screen with an **OpenAI-style glowing electric-blue frame**, an animated cyan-blue activity edge glow, a live **blue cursor ring with dual-ring click ripples**, and a top-center **Google Sans** pill reading **`Press ESC if you want to leave Computerdive`**:

<p align="center">
  <img src="docs/images/hud-preview.jpg" alt="ComputerDive Live OpenAI-Style Blue HUD with Google Sans Press ESC Banner" width="92%" />
</p>

Pressing **`ESC`** at any instant immediately closes the overlay, releases any held mouse button, and halts automation (`SafetyError::UserEscaped`).

---

## System Architecture

<p align="center">
  <img src="docs/images/architecture.jpg" alt="ComputerDive Rust System Architecture" width="100%" />
</p>

### Module Breakdown

| Module | Safety Guarantee | Responsibility |
| :--- | :--- | :--- |
| [`src/mcp.rs`](src/mcp.rs) | `#![forbid(unsafe_code)]` | Zero-overhead JSON-RPC 2.0 stdio MCP server exposing 9 lean tools + compact JSON & native `image` content blocks. |
| [`src/controller.rs`](src/controller.rs) | `#![forbid(unsafe_code)]` | Orchestrates full-session HUD lifecycle, pre-flight batch validation, duplicate-frame deduplication, mouse/keyboard/window/clipboard ops. |
| [`src/safety.rs`](src/safety.rs) | `#![forbid(unsafe_code)]` | Top-left `(0, 0)` failsafe, `ESC` kill-switch error, blocked dangerous hotkeys (`Ctrl+Alt+Del`, `Win+L`, `Alt+F4`), text/NUL validation, rate limiter, JSONL audit log. |
| [`src/capture.rs`](src/capture.rs) | `#![forbid(unsafe_code)]` | Lanczos3 resizing, OpenAI-style blue cursor pointer + ring overlay, optional `0..1000` coordinate grid, 64-bit FNV-1a perceptual frame hash, JPEG/PNG base64 encoding. |
| [`src/coordinates.rs`](src/coordinates.rs) | `#![forbid(unsafe_code)]` | Bidirectional DPI-aware coordinate mapping across `image` pixels, Gemini-native `0..1000` `normalized` space, `physical` OS pixels, and Win32 `0..65535` virtual-desktop space (including negative secondary monitor offsets). |
| [`src/config.rs`](src/config.rs) | `#![forbid(unsafe_code)]` | Environment-driven runtime configuration with safe defaults and clamping. |
| [`src/win32.rs`](src/win32.rs) | Isolated FFI + RAII `Drop` guards | Official Microsoft `windows` crate (`0.58`): Per-Monitor DPI Awareness V2, GDI `BitBlt` capture, hardware `SendInput` (mouse, scan-code hotkeys, `KEYEVENTF_UNICODE`), window management, UTF-16 clipboard. Zero leaked handles. |
| [`src/overlay.rs`](src/overlay.rs) | Isolated FFI + RAII `Drop` guards | Click-through `UpdateLayeredWindow` HUD, embedded [`GoogleSans.ttf`](assets/fonts/GoogleSans.ttf) anti-aliased rendering via `fontdue`, animated blue edge glow, dual-ring click ripples, and 16ms `ESC` watcher. |

---

## Add `/computerdive` to Your Antigravity (Quick Start)

Anyone on Windows 10/11 can install **ComputerDive** globally in Antigravity and use the `/computerdive` slash command in **every** workspace:

### Prerequisites
- **Windows 10 or 11** (64-bit)
- **Rust toolchain** (`rustup` / `cargo`) + **Visual Studio 2022 C++ Build Tools** (MSVC `link.exe`)
- **Google Antigravity**

### 1-Command Global Install (Recommended)

```powershell
git clone https://github.com/Yahiaashry/ComputerDive.git
cd ComputerDive
.\scripts\install-global.ps1
```

What `install-global.ps1` does automatically:
1. Compiles the optimized LTO release binary (`target\release\computerdive.exe`, auto-locating VS 2022 `vcvars64.bat` if needed).
2. Copies the Antigravity plugin bundle (`plugin.json`, `logo.svg`, `skills/computerdive/SKILL.md`, `rules/AGENTS.md`) and the standalone `computerdive.exe` into `%USERPROFILE%\.gemini\config\plugins\computerdive\`.
3. Generates a portable `mcp_config.json` wired to your machine's exact installed binary path.

### Use It in Antigravity
1. Open **Antigravity → Plugins / Customizations** and confirm **Computerdive** is enabled (refresh or restart Antigravity once if it was just installed).
2. In any chat, invoke the slash command:
   ```text
   /computerdive search Google Images for a cute cat photo and save it to my Downloads folder
   ```
   ```text
   /computerdive open Notepad, type a quick checklist, and save it to my Desktop
   ```

### Uninstall Global Plugin
```powershell
.\scripts\uninstall-global.ps1
```

---

## Token-Efficiency Engine

ComputerDive is engineered from the ground up to use the **minimum possible AI tokens** without reducing mouse or keyboard precision:

| Optimization | How It Works | Token Savings |
| :--- | :--- | :--- |
| **64-bit Frame Deduplication** | Computes a fast FNV-1a visual fingerprint on every capture; if a `wait` or `post_screenshot` frame is unchanged, skips the duplicate image and returns `{"ok":true,"unchanged":true}`. | **~100%** on unchanged frames |
| **Compact JSON Responses** | Returns `{"cur":[512,288],"img":[1024,576],"ok":true,"win":"..."}` and `{"ok":true,"n":5}` instead of verbose nested payloads. | **~88%** fewer response text tokens |
| **Smart Default Resolution** | Defaults to `1024px` wide JPEG (quality `75`) — crisp UI readability with far fewer vision tiles, plus `region` zoom for tiny elements. | **~35–50%** fewer vision tokens |
| **Active-Window Cropping** | `active_window_only: true` captures only the foreground app instead of the whole desktop while keeping click coordinates exact. | **~40–70%** fewer pixels |
| **Atomic Action Batching** | `computerdive_action_batch` executes multi-step UI sequences (click → select-all → type → Enter) in a single turn with one final screenshot. | **3×–5×** fewer LLM round-trips |
| **Lean MCP Tool Schemas** | Concise schema descriptions reduce per-turn tool-definition overhead across every turn of a conversation. | **~60%** smaller schema payload |

---

## Safety by Construction

- **Memory Safety**: `#![forbid(unsafe_code)]` across all core modules; isolated Win32 FFI with RAII `Drop` guards (`ScreenDc`, `MemDc`, `OwnedBitmap`, `SelectedObject`, `ClipboardGuard`, `GlobalLockGuard`, `OwnedHwnd`, `OwnedDib`).
- **Instant `ESC` Kill-Switch**: Press **`ESC`** at any time to immediately close the HUD, release held buttons, and abort execution.
- **Top-Left `(0, 0)` Failsafe**: Moving the physical mouse into the top-left corner immediately aborts mouse/keyboard injection (including mid-drag).
- **Pre-Flight Batch Validation**: Validates every step in `computerdive_action_batch` before step 0 runs so an invalid later step never causes partial side effects.
- **Blocked Dangerous Hotkeys**: Blocks `Ctrl+Alt+Delete`, `Win+L`, and `Alt+F4` by default (`COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS=false`).
- **Rate Limiter, Input Guards & Audit Log**: Rejects `NaN`/infinite coordinates, NUL bytes, oversized typing payloads (`max_type_length=4000`), and runaway loops (`max_actions_per_minute=300`), while logging every action to `~/.computerdive/audit.jsonl`.

---

## MCP Tools Reference

| Tool | Purpose |
| :--- | :--- |
| `computerdive_screenshot` | Capture monitor, `active_window_only`, or zoomed `region=[x,y,w,h]` with blue cursor & optional `0..1000` grid |
| `computerdive_mouse` | `move`, `click`, `double_click`, `triple_click`, `right_click`, `middle_click`, `down`, `up`, `drag`, `scroll` + OpenAI-style `wheel` button & modifier `keys` |
| `computerdive_keyboard` | `type` (full Unicode via `KEYEVENTF_UNICODE`), `press`, `hotkey`, `key_down`, `key_up` |
| `computerdive_action_batch` | Pre-flight validated atomic sequence of `mouse`, `keyboard`, and `wait` steps + final screenshot |
| `computerdive_wait` | Interruptible wait (ESC-aware) + deduplicated post-screenshot |
| `computerdive_windows` | `list_monitors`, `list_windows`, `get_active`, `focus`, `minimize`, `maximize`, `restore` |
| `computerdive_clipboard` | `read` / `write` UTF-16 Unicode text on the Windows clipboard |
| `computerdive_overlay` | `start`, `stop`, or check `status` of the blue HUD frame & ESC state |
| `computerdive_status` | Inspect Rust version, DPI mode, monitors, active window, and safety configuration |

---

## CLI & Configuration

```powershell
# Build optimized release binary (auto-finds VS 2022 vcvars64.bat)
.\scripts\build-release.ps1

# Run full integration test suite
cargo test

# Diagnostics: DPI mode, monitors, active window, safety config
.\target\release\computerdive.exe check

# Preview the live OpenAI-style blue HUD + Google Sans ESC banner (press ESC to exit)
.\target\release\computerdive.exe overlay --seconds 15

# Capture a test screenshot with a 0..1000 coordinate grid
.\target\release\computerdive.exe screenshot -o test.jpg --grid

# Start the MCP stdio server
.\target\release\computerdive.exe serve
```

### Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `COMPUTERDIVE_OVERLAY` | `true` | Auto-show the glowing blue HUD & Google Sans ESC banner during sessions |
| `COMPUTERDIVE_MAX_WIDTH` | `1024` | Max screenshot width in pixels (`0` = native unscaled) |
| `COMPUTERDIVE_IMAGE_FORMAT` | `jpeg` | `jpeg` or `png` |
| `COMPUTERDIVE_JPEG_QUALITY` | `75` | JPEG quality (`1..95`) |
| `COMPUTERDIVE_COMPACT_RESPONSES` | `true` | Ultra-compact JSON responses to minimize LLM token usage |
| `COMPUTERDIVE_SKIP_UNCHANGED` | `true` | Skip duplicate unchanged screenshots (`unchanged: true`) |
| `COMPUTERDIVE_FAILSAFE` | `true` | Abort input if physical cursor is at top-left `(0, 0)` |
| `COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS` | `false` | Allow `Ctrl+Alt+Del`, `Win+L`, `Alt+F4` |
| `COMPUTERDIVE_DRY_RUN` | `false` | Simulate all actions without injecting Win32 input |
| `COMPUTERDIVE_AUDIT_LOG` | `~/.computerdive/audit.jsonl` | JSONL audit log path (`off` to disable) |
| `COMPUTERDIVE_MASK_AUDIT_TEXT` | `false` | Mask typed text in audit logs |

---

## Repository Structure

```text
ComputerDive/
├── Cargo.toml
├── LICENSE
├── README.md
├── assets/
│   └── fonts/
│       └── GoogleSans.ttf                 # Embedded Google Sans Flex TrueType font
├── docs/
│   └── images/
│       ├── banner.jpg                     # GitHub hero banner & logo
│       ├── architecture.jpg               # Visual system architecture diagram
│       └── hud-preview.jpg                # Real live HUD screenshot
├── src/
│   ├── lib.rs                             # Crate root
│   ├── main.rs                            # CLI (serve, check, screenshot, overlay)
│   ├── config.rs                          # Environment config (#![forbid(unsafe_code)])
│   ├── coordinates.rs                     # DPI & multi-space mapper (#![forbid(unsafe_code)])
│   ├── safety.rs                          # Failsafe, hotkeys, rate limit, audit (#![forbid(unsafe_code)])
│   ├── capture.rs                         # Resize, blue cursor, grid, frame hash (#![forbid(unsafe_code)])
│   ├── controller.rs                      # Orchestrator & pre-flight batch (#![forbid(unsafe_code)])
│   ├── mcp.rs                             # Lean JSON-RPC 2.0 stdio MCP server (#![forbid(unsafe_code)])
│   ├── win32.rs                           # Isolated Win32 FFI with RAII Drop guards
│   └── overlay.rs                         # OpenAI-style blue HUD + Google Sans + ESC watcher
├── tests/
│   └── integration.rs                     # 8 integration & safety tests
├── .agents/plugins/computerdive/          # Antigravity plugin bundle (/computerdive)
│   ├── plugin.json
│   ├── mcp_config.json
│   ├── assets/logo.svg
│   ├── skills/computerdive/SKILL.md
│   └── rules/AGENTS.md
└── scripts/
    ├── build-release.ps1                  # One-click MSVC release builder
    ├── install-global.ps1                 # Portable global Antigravity plugin installer
    └── uninstall-global.ps1               # Clean global uninstaller
```

---

## License

Released under the [MIT License](LICENSE). Built for [Google Antigravity](https://github.com/Yahiaashry/ComputerDive).
