---
name: computerdive
description: >-
  Control the desktop (Windows, macOS, Linux) visually with Computerdive (Antigravity-native Computer Use):
  glowing blue HUD frame + Google Sans ESC exit banner, DPI/Retina-aware screenshots,
  mouse/keyboard control, window management, and clipboard.
---

# Computerdive — Token-Efficient Desktop Control

1. **Session HUD (Start → Finish)**:
   - The glowing blue screen border, Google Sans **"Press ESC if you want to leave Computerdive"** banner, and glowing blue mouse ring start automatically on your first Computerdive call and stay visible until the task is complete.
   - When the task finishes, call `computerdive_overlay(action="stop")` to close the blue frame cleanly.
   - If the user presses **Escape**, stop immediately (`UserEscaped`) and wait for user instructions.

2. **Minimize Tokens Without Losing Precision**:
   - **Batch predictable steps** with `computerdive_action_batch` (e.g., click → type → press Enter → single final screenshot) instead of separate tool calls.
   - **Use `post_screenshot=true`** on the last action of a step instead of a separate `computerdive_screenshot` call.
   - **Use `active_window_only=true`** when working inside a single app, or `region=[x,y,w,h]` to zoom into small controls.
   - **Prefer shortcuts & clipboard** (`ctrl+l`, `ctrl+s`, `computerdive_clipboard` + `ctrl+v`) over repeated clicking/typing.
   - Duplicate unchanged frames are skipped automatically (`unchanged: true`).

3. **Safety**: Confirm with the user before destructive, financial, authentication, or external-communication actions.
