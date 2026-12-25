#![forbid(unsafe_code)]

use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Jpeg,
    Png,
}

impl ImageFormat {
    pub fn from_str_opt(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "jpeg" | "jpg" => Some(Self::Jpeg),
            "png" => Some(Self::Png),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Png => "png",
        }
    }

    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ComputerdiveConfig {
    pub default_max_width: u32,
    pub default_image_format: ImageFormat,
    pub default_jpeg_quality: u8,
    pub default_post_action_delay_ms: u64,
    pub compact_responses: bool,
    pub skip_unchanged_screenshots: bool,
    pub failsafe_enabled: bool,
    pub failsafe_corner_px: i32,
    pub overlay_enabled: bool,
    pub dry_run: bool,
    pub allow_dangerous_hotkeys: bool,
    pub mask_typed_text_in_audit: bool,
    pub audit_log_path: Option<PathBuf>,
    pub max_wait_seconds: f64,
    pub max_batch_actions: usize,
    pub max_type_length: usize,
    pub max_actions_per_minute: usize,
}

impl Default for ComputerdiveConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

impl ComputerdiveConfig {
    pub fn from_env() -> Self {
        let default_image_format = env::var("COMPUTERDIVE_IMAGE_FORMAT")
            .ok()
            .and_then(|v| ImageFormat::from_str_opt(&v))
            .unwrap_or(ImageFormat::Jpeg);

        let delay_secs = env_f64("COMPUTERDIVE_POST_ACTION_DELAY", 0.35).clamp(0.0, 10.0);

        Self {
            default_max_width: env_u32("COMPUTERDIVE_MAX_WIDTH", 1024),
            default_image_format,
            default_jpeg_quality: env_u32("COMPUTERDIVE_JPEG_QUALITY", 75).clamp(1, 95) as u8,
            default_post_action_delay_ms: (delay_secs * 1000.0).round() as u64,
            compact_responses: env_bool("COMPUTERDIVE_COMPACT_RESPONSES", true),
            skip_unchanged_screenshots: env_bool("COMPUTERDIVE_SKIP_UNCHANGED", true),
            failsafe_enabled: env_bool("COMPUTERDIVE_FAILSAFE", true),
            failsafe_corner_px: env_u32("COMPUTERDIVE_FAILSAFE_CORNER_PX", 4).min(50) as i32,
            overlay_enabled: env_bool("COMPUTERDIVE_OVERLAY", true),
            dry_run: env_bool("COMPUTERDIVE_DRY_RUN", false),
            allow_dangerous_hotkeys: env_bool("COMPUTERDIVE_ALLOW_DANGEROUS_HOTKEYS", false),
            mask_typed_text_in_audit: env_bool("COMPUTERDIVE_MASK_AUDIT_TEXT", false),
            audit_log_path: resolve_audit_path(),
            max_wait_seconds: env_f64("COMPUTERDIVE_MAX_WAIT_SECONDS", 30.0).clamp(0.1, 120.0),
            max_batch_actions: env_usize("COMPUTERDIVE_MAX_BATCH_ACTIONS", 20).clamp(1, 100),
            max_type_length: env_usize("COMPUTERDIVE_MAX_TYPE_LENGTH", 4000).clamp(1, 50_000),
            max_actions_per_minute: env_usize("COMPUTERDIVE_MAX_ACTIONS_PER_MINUTE", 300)
                .clamp(10, 10_000),
        }
    }
}

fn env_bool(key: &str, default: bool) -> bool {
    match env::var(key) {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => default,
    }
}

fn env_u32(key: &str, default: u32) -> u32 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(default)
}

fn env_usize(key: &str, default: usize) -> usize {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(default)
}

fn env_f64(key: &str, default: f64) -> f64 {
    env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

fn resolve_audit_path() -> Option<PathBuf> {
    if let Ok(raw) = env::var("COMPUTERDIVE_AUDIT_LOG") {
        let trimmed = raw.trim();
        if matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "none" | "off"
        ) {
            return None;
        }
        return Some(PathBuf::from(trimmed));
    }
    env::var("USERPROFILE")
        .or_else(|_| env::var("HOME"))
        .ok()
        .map(|home| PathBuf::from(home).join(".computerdive").join("audit.jsonl"))
}
