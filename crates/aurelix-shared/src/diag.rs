use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static ENABLED: AtomicBool = AtomicBool::new(cfg!(debug_assertions));
static ENV_OVERRIDE: OnceLock<Option<bool>> = OnceLock::new();

pub fn default_enabled() -> bool {
    cfg!(debug_assertions)
}

fn parse_env_override() -> Option<bool> {
    let raw = std::env::var("AURELIX_DEBUG_LOG").ok()?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

pub fn env_override() -> Option<bool> {
    *ENV_OVERRIDE.get_or_init(parse_env_override)
}

pub fn is_enabled() -> bool {
    env_override().unwrap_or_else(|| ENABLED.load(Ordering::Relaxed))
}

pub fn set_enabled(enabled: bool) {
    let prev = ENABLED.swap(enabled, Ordering::Relaxed);
    if prev != enabled && env_override().is_none() {
        if enabled {
            emit("INFO", "diag", format_args!("diagnostic logging enabled"));
        } else {
            // Emit one final line before going silent
            write_line("INFO", "diag", format_args!("diagnostic logging disabled"));
        }
    }
}

fn write_line(level: &str, scope: &str, args: fmt::Arguments<'_>) {
    let ms_total = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let ms = ms_total % 1000;
    let secs = (ms_total / 1000) % 86_400;
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    eprintln!("[{hours:02}:{minutes:02}:{seconds:02}.{ms:03}][{level}][{scope}] {args}");
}

pub fn emit(level: &str, scope: &str, args: fmt::Arguments<'_>) {
    if is_enabled() {
        write_line(level, scope, args);
    }
}

#[macro_export]
macro_rules! diag_info {
    ($scope:expr, $($arg:tt)+) => {
        $crate::diag::emit("INFO", $scope, format_args!($($arg)+))
    };
}

#[macro_export]
macro_rules! diag_warn {
    ($scope:expr, $($arg:tt)+) => {
        $crate::diag::emit("WARN", $scope, format_args!($($arg)+))
    };
}

#[macro_export]
macro_rules! diag_error {
    ($scope:expr, $($arg:tt)+) => {
        $crate::diag::emit("ERROR", $scope, format_args!($($arg)+))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_updates_state_when_no_env_override() {
        if env_override().is_none() {
            let initial = is_enabled();
            set_enabled(!initial);
            assert_eq!(is_enabled(), !initial);
            set_enabled(initial);
            assert_eq!(is_enabled(), initial);
        }
    }
}
