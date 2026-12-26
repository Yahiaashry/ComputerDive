#![forbid(unsafe_code)]

use std::io::{self, BufRead, Write};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::capture::ScreenshotResult;
use crate::config::{ComputerdiveConfig, ImageFormat};
use crate::controller::{BatchStep, ComputerController, KeyboardParams, MouseParams};
use crate::coordinates::CoordinateSpace;
use crate::VERSION;

pub struct McpServer {
    controller: ComputerController,
}

impl McpServer {
    pub fn new(config: ComputerdiveConfig) -> Self {
        Self {
            controller: ComputerController::new(config),
        }
    }

    pub fn run_stdio(&mut self) -> io::Result<()> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut out = stdout.lock();

        for line_res in stdin.lock().lines() {
            let line = line_res?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let response = match serde_json::from_str::<Value>(trimmed) {
                Ok(msg) => self.handle_message(msg),
                Err(e) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {
                        "code": -32700,
                        "message": format!("Parse error: {e}")
                    }
                })),
            };
            if let Some(resp) = response {
                serde_json::to_writer(&mut out, &resp)?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
        }
        Ok(())
    }

    /// Process a single JSON-RPC 2.0 message. Returns `None` for notifications.
    pub fn handle_message(&mut self, msg: Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        // JSON-RPC 2.0 notifications have no `id` and must not receive a response.
        let req_id = id?;

        let resp = match method {
            "initialize" => {
                let client_ver = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2025-03-26");
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": client_ver,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "computerdive",
                            "version": VERSION
                        },
                        "instructions": "Computerdive (Rust): Cross-platform (Windows, macOS, Linux) Computer Use with glowing blue HUD + Escape exit. Use action_batch and active_window_only to minimize tokens; call computerdive_overlay(action='stop') when finished."
                    }
                })
            }
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": tool_definitions()
                }
            }),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let result = self.dispatch_tool(name, args);
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {method}")
                }
            }),
        };

        Some(resp)
    }

    fn dispatch_tool(&mut self, name: &str, args: Value) -> Value {
        let outcome: Result<(Value, Option<ScreenshotResult>), String> = match name {
            "computerdive_status" => Ok((self.tool_status(), None)),
            "computerdive_screenshot" => self.tool_screenshot(args),
            "computerdive_mouse" => self.tool_mouse(args),
            "computerdive_keyboard" => self.tool_keyboard(args),
            "computerdive_action_batch" => self.tool_batch(args),
            "computerdive_wait" => self.tool_wait(args),
            "computerdive_windows" => self.tool_windows(args).map(|v| (v, None)),
            "computerdive_clipboard" => self.tool_clipboard(args).map(|v| (v, None)),
            "computerdive_overlay" => self.tool_overlay(args).map(|v| (v, None)),
            other => Err(format!("Unknown tool: {other}")),
        };

        match outcome {
            Ok((mut payload, shot_opt)) => {
                let mut content = Vec::with_capacity(2);
                let compact = self.controller.config().compact_responses;
                if let Some(ref shot) = shot_opt {
                    if let Some(obj) = payload.as_object_mut() {
                        if compact {
                            if let Some(meta) = shot.compact_metadata().as_object() {
                                for (k, v) in meta {
                                    obj.insert(k.clone(), v.clone());
                                }
                            }
                        } else {
                            obj.insert("screenshot".into(), shot.metadata());
                        }
                    }
                }
                content.push(json!({
                    "type": "text",
                    "text": serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into())
                }));
                if let Some(shot) = shot_opt {
                    content.push(json!({
                        "type": "image",
                        "data": shot.base64_data(),
                        "mimeType": shot.mime_type
                    }));
                }
                json!({ "content": content, "isError": false })
            }
            Err(err_msg) => json!({
                "content": [{ "type": "text", "text": format!("Error: {err_msg}") }],
                "isError": true
            }),
        }
    }

    fn tool_status(&self) -> Value {
        let cfg = self.controller.config();
        json!({
            "ok": true,
            "engine": "rust",
            "platform": crate::platform::platform_name(),
            "version": VERSION,
            "dpi_mode": self.controller.dpi_mode(),
            "failsafe_enabled": cfg.failsafe_enabled,
            "dry_run": cfg.dry_run,
            "allow_dangerous_hotkeys": cfg.allow_dangerous_hotkeys,
            "default_max_width": cfg.default_max_width,
            "default_image_format": cfg.default_image_format.as_str(),
            "max_batch_actions": cfg.max_batch_actions,
            "max_actions_per_minute": cfg.max_actions_per_minute,
            "monitors": self.controller.list_monitors(),
            "active_window": self.controller.get_active_window(),
        })
    }

    fn tool_screenshot(&mut self, args: Value) -> Result<(Value, Option<ScreenshotResult>), String> {
        #[derive(Deserialize)]
        struct ScreenshotArgs {
            monitor_index: Option<usize>,
            region: Option<[f64; 4]>,
            #[serde(default)]
            region_space: CoordinateSpace,
            #[serde(default)]
            active_window_only: bool,
            #[serde(default = "default_true")]
            force: bool,
            max_width: Option<u32>,
            image_format: Option<String>,
            jpeg_quality: Option<u8>,
            #[serde(default = "default_true")]
            draw_cursor: bool,
            #[serde(default)]
            show_grid: bool,
        }
        fn default_true() -> bool {
            true
        }

        let p: ScreenshotArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
        let fmt = match p.image_format {
            Some(ref s) => Some(
                ImageFormat::from_str_opt(s)
                    .ok_or_else(|| format!("unsupported image_format {s:?} (expected 'jpeg' or 'png')"))?,
            ),
            None => None,
        };
        let shot = self
            .controller
            .screenshot(
                p.monitor_index,
                p.region,
                p.region_space,
                p.active_window_only,
                p.max_width,
                fmt,
                p.jpeg_quality,
                p.draw_cursor,
                p.show_grid,
            )
            .map_err(|e| e.to_string())?;
        let (maybe_shot, unchanged) = self.controller.dedup_screenshot(shot, p.force);
        let mut payload = json!({ "ok": true });
        if unchanged {
            payload["unchanged"] = json!(true);
        }
        Ok((payload, maybe_shot))
    }

    fn tool_mouse(&mut self, args: Value) -> Result<(Value, Option<ScreenshotResult>), String> {
        let p: MouseParams = serde_json::from_value(args).map_err(|e| e.to_string())?;
        self.controller.mouse(p).map_err(|e| e.to_string())
    }

    fn tool_keyboard(&mut self, args: Value) -> Result<(Value, Option<ScreenshotResult>), String> {
        let p: KeyboardParams = serde_json::from_value(args).map_err(|e| e.to_string())?;
        self.controller.keyboard(p).map_err(|e| e.to_string())
    }

    fn tool_batch(&mut self, args: Value) -> Result<(Value, Option<ScreenshotResult>), String> {
        #[derive(Deserialize)]
        struct BatchArgs {
            actions: Vec<BatchStep>,
            #[serde(default = "default_true")]
            post_screenshot: bool,
            post_delay: Option<f64>,
        }
        fn default_true() -> bool {
            true
        }

        let p: BatchArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
        self.controller
            .execute_batch(p.actions, p.post_screenshot, p.post_delay)
            .map_err(|e| e.to_string())
    }

    fn tool_wait(&mut self, args: Value) -> Result<(Value, Option<ScreenshotResult>), String> {
        #[derive(Deserialize)]
        struct WaitArgs {
            #[serde(default = "default_one")]
            seconds: f64,
            #[serde(default = "default_true")]
            post_screenshot: bool,
        }
        fn default_one() -> f64 {
            1.0
        }
        fn default_true() -> bool {
            true
        }

        let p: WaitArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
        self.controller
            .wait(p.seconds, p.post_screenshot)
            .map_err(|e| e.to_string())
    }

    fn tool_windows(&self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct WinArgs {
            action: String,
            hwnd: Option<isize>,
            title_contains: Option<String>,
        }
        let p: WinArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
        match p.action.trim().to_ascii_lowercase().as_str() {
            "list_monitors" => Ok(json!({ "ok": true, "monitors": self.controller.list_monitors() })),
            "list_windows" => Ok(json!({
                "ok": true,
                "windows": self.controller.list_windows(p.title_contains.as_deref())
            })),
            "get_active" => Ok(json!({
                "ok": true,
                "active_window": self.controller.get_active_window()
            })),
            _ => self
                .controller
                .window_action(&p.action, p.hwnd, p.title_contains.as_deref())
                .map_err(|e| e.to_string()),
        }
    }

    fn tool_clipboard(&self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct ClipArgs {
            action: String,
            text: Option<String>,
        }
        let p: ClipArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
        match p.action.trim().to_ascii_lowercase().as_str() {
            "read" => self.controller.clipboard_read().map_err(|e| e.to_string()),
            "write" => {
                let text = p
                    .text
                    .as_deref()
                    .ok_or_else(|| "clipboard write requires 'text'".to_string())?;
                self.controller
                    .clipboard_write(text)
                    .map_err(|e| e.to_string())
            }
            other => Err(format!("unsupported clipboard action {other:?} (expected 'read' or 'write')")),
        }
    }

    fn tool_overlay(&mut self, args: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct OverlayArgs {
            action: String,
            monitor_index: Option<usize>,
        }
        let p: OverlayArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
        match p.action.trim().to_ascii_lowercase().as_str() {
            "start" => Ok(self.controller.start_overlay(p.monitor_index)),
            "stop" => Ok(self.controller.stop_overlay()),
            "status" => Ok(self.controller.overlay_status()),
            other => Err(format!(
                "unsupported overlay action {other:?} (expected 'start', 'stop', or 'status')"
            )),
        }
    }
}

pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "computerdive_status",
            "description": "Get DPI mode, monitors, active window, and safety settings.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "computerdive_screenshot",
            "description": "Capture screen, active window, or zoomed region.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "monitor_index": { "type": "integer" },
                    "region": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
                    "region_space": { "type": "string", "enum": ["image", "normalized", "physical"] },
                    "active_window_only": { "type": "boolean" },
                    "force": { "type": "boolean" },
                    "max_width": { "type": "integer" },
                    "image_format": { "type": "string", "enum": ["jpeg", "png"] },
                    "jpeg_quality": { "type": "integer", "minimum": 1, "maximum": 95 },
                    "draw_cursor": { "type": "boolean" },
                    "show_grid": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "computerdive_mouse",
            "description": "Move, click, drag, or scroll the mouse.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["move", "click", "double_click", "triple_click", "right_click", "middle_click", "down", "up", "drag", "scroll"] },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "end_x": { "type": "number" },
                    "end_y": { "type": "number" },
                    "button": { "type": "string", "enum": ["left", "right", "middle", "wheel"] },
                    "keys": { "type": "array", "items": { "type": "string" } },
                    "scroll_y": { "type": "integer" },
                    "scroll_x": { "type": "integer" },
                    "duration": { "type": "number" },
                    "coordinate_space": { "type": "string", "enum": ["image", "normalized", "physical"] },
                    "post_screenshot": { "type": "boolean" },
                    "post_delay": { "type": "number" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "computerdive_keyboard",
            "description": "Type Unicode text or press keys/hotkeys.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["type", "press", "hotkey", "key_down", "key_up"] },
                    "text": { "type": "string" },
                    "key": { "type": "string" },
                    "keys": { "type": "array", "items": { "type": "string" } },
                    "presses": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "interval": { "type": "number" },
                    "post_screenshot": { "type": "boolean" },
                    "post_delay": { "type": "number" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "computerdive_action_batch",
            "description": "Run multiple mouse/keyboard/wait steps in one call.",
            "inputSchema": {
                "type": "object",
                "required": ["actions"],
                "properties": {
                    "actions": { "type": "array", "items": { "type": "object" } },
                    "post_screenshot": { "type": "boolean" },
                    "post_delay": { "type": "number" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "computerdive_wait",
            "description": "Wait seconds and optionally capture a screenshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "seconds": { "type": "number" },
                    "post_screenshot": { "type": "boolean" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "computerdive_windows",
            "description": "List monitors/windows or focus/minimize/maximize/restore a window.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["list_monitors", "list_windows", "get_active", "focus", "minimize", "maximize", "restore"] },
                    "hwnd": { "type": "integer" },
                    "title_contains": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "computerdive_clipboard",
            "description": "Read or write system clipboard text.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["read", "write"] },
                    "text": { "type": "string" }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "computerdive_overlay",
            "description": "Start, stop, or inspect the blue HUD frame and Escape exit state.",
            "inputSchema": {
                "type": "object",
                "required": ["action"],
                "properties": {
                    "action": { "type": "string", "enum": ["start", "stop", "status"] },
                    "monitor_index": { "type": "integer" }
                },
                "additionalProperties": false
            }
        }),
    ]
}
