#![forbid(unsafe_code)]

use std::collections::{HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::{json, Value};
use thiserror::Error;

use crate::config::ComputerdiveConfig;
use crate::platform;

#[derive(Debug, Error)]
pub enum SafetyError {
    #[error(
        "Computerdive failsafe triggered: cursor is at ({x}, {y}) in top-left corner. \
         Move the mouse away from (0, 0) to resume automation."
    )]
    FailsafeTriggered { x: i32, y: i32 },

    #[error("User pressed Escape to leave Computerdive. Automation halted.")]
    UserEscaped,

    #[error("rate limit exceeded: {count} actions in the last 60s (max {limit})")]
    RateLimitExceeded { count: usize, limit: usize },

    #[error(
        "blocked dangerous hotkey {keys:?}: {reason}. \
         Set COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS=true to override."
    )]
    BlockedHotkey { keys: Vec<String>, reason: &'static str },

    #[error("text input rejected: {0}")]
    InvalidText(String),

    #[error("hotkey must contain at least one key")]
    EmptyHotkey,

    #[error("invalid key in chord: {0}")]
    InvalidKey(String),

    #[error("batch size {count} exceeds max_batch_actions={limit}")]
    BatchTooLarge { count: usize, limit: usize },
}

pub struct SafetyGuard {
    config: ComputerdiveConfig,
    recent_actions: VecDeque<Instant>,
}

impl SafetyGuard {
    pub fn new(config: ComputerdiveConfig) -> Self {
        Self {
            config,
            recent_actions: VecDeque::new(),
        }
    }

    pub fn config(&self) -> &ComputerdiveConfig {
        &self.config
    }

    /// Check top-left failsafe corner using the supplied physical cursor position.
    pub fn check_failsafe_at(&self, cursor: (i32, i32)) -> Result<(), SafetyError> {
        if !self.config.failsafe_enabled || self.config.dry_run {
            return Ok(());
        }
        let (cx, cy) = cursor;
        let corner = self.config.failsafe_corner_px;
        if cx >= 0 && cx <= corner && cy >= 0 && cy <= corner {
            return Err(SafetyError::FailsafeTriggered { x: cx, y: cy });
        }
        Ok(())
    }

    /// Live failsafe check against the OS cursor position.
    pub fn check_failsafe(&self) -> Result<(), SafetyError> {
        self.check_failsafe_at(platform::get_cursor_position())
    }

    /// Rolling 60-second rate limiter to prevent runaway agent loops.
    pub fn check_and_record_rate(&mut self) -> Result<(), SafetyError> {
        let now = Instant::now();
        let cutoff = now
            .checked_sub(Duration::from_secs(60))
            .unwrap_or(now);
        while let Some(&front) = self.recent_actions.front() {
            if front < cutoff {
                self.recent_actions.pop_front();
            } else {
                break;
            }
        }
        if self.recent_actions.len() >= self.config.max_actions_per_minute {
            return Err(SafetyError::RateLimitExceeded {
                count: self.recent_actions.len(),
                limit: self.config.max_actions_per_minute,
            });
        }
        self.recent_actions.push_back(now);
        Ok(())
    }

    /// Validate a hotkey chord BEFORE sending any key events.
    pub fn validate_hotkey(&self, keys: &[String]) -> Result<(), SafetyError> {
        if keys.is_empty() {
            return Err(SafetyError::EmptyHotkey);
        }

        let mut normalized: HashSet<String> = HashSet::with_capacity(keys.len());
        for key in keys {
            platform::resolve_key(key).map_err(|e| SafetyError::InvalidKey(e.to_string()))?;
            let k = canonical_key_group(key);
            normalized.insert(k);
        }

        if !self.config.allow_dangerous_hotkeys {
            if normalized.contains("ctrl")
                && normalized.contains("alt")
                && normalized.contains("delete")
            {
                return Err(SafetyError::BlockedHotkey {
                    keys: keys.to_vec(),
                    reason: "Ctrl+Alt+Delete is a protected system attention sequence",
                });
            }
            if normalized.contains("win") && normalized.contains("l") {
                return Err(SafetyError::BlockedHotkey {
                    keys: keys.to_vec(),
                    reason: "Win/Super+L locks the desktop session",
                });
            }
            if normalized.contains("ctrl") && normalized.contains("win") && normalized.contains("q") {
                return Err(SafetyError::BlockedHotkey {
                    keys: keys.to_vec(),
                    reason: "Ctrl+Cmd+Q locks the macOS session",
                });
            }
            if normalized.contains("alt") && normalized.contains("f4") {
                return Err(SafetyError::BlockedHotkey {
                    keys: keys.to_vec(),
                    reason: "Alt+F4 forcefully closes the active window or triggers shutdown",
                });
            }
        }

        Ok(())
    }

    /// Validate text before typing.
    pub fn validate_text(&self, text: &str) -> Result<(), SafetyError> {
        if text.contains('\0') {
            return Err(SafetyError::InvalidText(
                "NUL character is not permitted in typed text".into(),
            ));
        }
        let char_len = text.chars().count();
        if char_len > self.config.max_type_length {
            return Err(SafetyError::InvalidText(format!(
                "text length ({char_len} chars) exceeds max_type_length={}; \
                 use computerdive_clipboard + Ctrl+V for large blocks",
                self.config.max_type_length
            )));
        }
        Ok(())
    }

    pub fn validate_batch_size(&self, count: usize) -> Result<(), SafetyError> {
        if count > self.config.max_batch_actions {
            return Err(SafetyError::BatchTooLarge {
                count,
                limit: self.config.max_batch_actions,
            });
        }
        Ok(())
    }

    /// Append a structured JSONL entry to the audit log (best-effort, never panics).
    pub fn audit(&self, action: &str, details: Value) {
        let Some(ref path) = self.config.audit_log_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let entry = json!({
            "ts": Utc::now().to_rfc3339(),
            "action": action,
            "dry_run": self.config.dry_run,
            "details": details,
        });
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{entry}");
        }
    }
}

fn canonical_key_group(key: &str) -> String {
    let norm: String = key
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '_' && *c != ' ')
        .collect();
    match norm.as_str() {
        "control" | "lctrl" | "rctrl" => "ctrl".into(),
        "menu" | "lalt" | "ralt" | "option" | "opt" | "loption" | "roption" => "alt".into(),
        "lshift" | "rshift" => "shift".into(),
        "lwin" | "rwin" | "meta" | "super" | "cmd" | "command" | "rcmd" | "rcommand" => "win".into(),
        "del" => "delete".into(),
        other => other.into(),
    }
}
