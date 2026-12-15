//! Persisted Purple Studio settings (window, QEMU, AI defaults).
//!
//! Everything the old code hardcoded — window size 1500×950, QEMU display
//! "gtk", memory "256M", log caps — now lives here: loaded from a simple
//! `key=value` file at startup, editable in the Window settings panel,
//! saved on apply/project-change/exit-hook. Auto-detection fills the
//! QEMU defaults when the user leaves them empty (see `runner`).
//!
//! Path resolution is dynamic: `$PURPLE_STUDIO_CONFIG`, else
//! `$XDG_CONFIG_HOME/purple-studio/config.txt`, else `~/.config/...`,
//! else the OS temp dir. No absolute paths anywhere.

use std::path::PathBuf;

pub const DEFAULT_WINDOW_WIDTH: f32 = 1500.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 950.0;
pub const MIN_WINDOW_WIDTH: f32 = 640.0;
pub const MIN_WINDOW_HEIGHT: f32 = 420.0;
pub const DEFAULT_MAX_LINES: usize = 2000;

#[derive(Clone, Debug)]
pub struct Settings {
    pub window_width: f32,
    pub window_height: f32,
    pub maximized: bool,
    pub zoom: f32,
    /// Empty = auto-detect at startup (runner::choose_display_backend).
    pub display: String,
    /// Empty = auto-detect from this machine's memory (detect_memory_label).
    pub memory: String,
    pub project_dir: PathBuf,
    pub ai_mode: String,
    pub ai_cmd: String,
    pub ai_model: String,
    pub ai_endpoint: String,
    pub max_lines: usize,
    pub show_consoles: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            window_width: DEFAULT_WINDOW_WIDTH,
            window_height: DEFAULT_WINDOW_HEIGHT,
            maximized: false,
            zoom: 1.0,
            display: String::new(),
            memory: String::new(),
            project_dir: PathBuf::new(),
            ai_mode: "opencode".to_string(),
            ai_cmd: "opencode".to_string(),
            ai_model: String::new(),
            ai_endpoint: String::new(),
            max_lines: DEFAULT_MAX_LINES,
            show_consoles: true,
        }
    }
}

pub fn config_path() -> PathBuf {
    if let Ok(p) = std::env::var("PURPLE_STUDIO_CONFIG") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("purple-studio/config.txt");
        }
    }
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h).join(".config/purple-studio/config.txt");
        }
    }
    std::env::temp_dir().join("purple-studio/config.txt")
}

impl Settings {
    pub fn load() -> Self {
        // Unit tests construct many StudioApps; never touch the real user
        // config from tests.
        if cfg!(test) {
            return Self::default();
        }
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        let path = config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, self.serialize());
    }

    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "window_width" => {
                    if let Ok(n) = v.parse::<f32>() {
                        s.window_width = n.clamp(MIN_WINDOW_WIDTH, 7680.0);
                    }
                }
                "window_height" => {
                    if let Ok(n) = v.parse::<f32>() {
                        s.window_height = n.clamp(MIN_WINDOW_HEIGHT, 4320.0);
                    }
                }
                "maximized" => s.maximized = v == "true" || v == "1",
                "zoom" => {
                    if let Ok(n) = v.parse::<f32>() {
                        s.zoom = n.clamp(0.5, 3.0);
                    }
                }
                "display" => s.display = v.to_string(),
                "memory" => s.memory = v.to_string(),
                "project_dir" => s.project_dir = PathBuf::from(v),
                "ai_mode" => s.ai_mode = v.to_string(),
                "ai_cmd" => s.ai_cmd = v.to_string(),
                "ai_model" => s.ai_model = v.to_string(),
                "ai_endpoint" => s.ai_endpoint = v.to_string(),
                "max_lines" => {
                    if let Ok(n) = v.parse::<usize>() {
                        s.max_lines = n.clamp(100, 100_000);
                    }
                }
                "show_consoles" => {
                    s.show_consoles = !matches!(v, "false" | "0");
                }
                _ => {}
            }
        }
        s
    }

    pub fn serialize(&self) -> String {
        format!(
            "# Purple Studio settings (written by the app; edit freely)\n\
             window_width={}\nwindow_height={}\nmaximized={}\nzoom={}\n\
             display={}\nmemory={}\nproject_dir={}\n\
             ai_mode={}\nai_cmd={}\nai_model={}\nai_endpoint={}\nmax_lines={}\nshow_consoles={}\n",
            self.window_width, self.window_height, self.maximized, self.zoom,
            self.display, self.memory, self.project_dir.display(),
            self.ai_mode, self.ai_cmd, self.ai_model, self.ai_endpoint, self.max_lines, self.show_consoles,
        )
    }
}

/// Total RAM label for QEMU `-m`, picked from this machine instead of a
/// hardcoded "256M": generous machines get 256M, small ones scale down.
pub fn detect_memory_label() -> String {
    let total_mb = std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|t| parse_memtotal_kb(&t))
        .map(|kb| kb / 1024)
        .unwrap_or(2048);
    format!("{}M", choose_memory_mb(total_mb))
}

pub fn parse_memtotal_kb(meminfo: &str) -> Option<u64> {
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb);
        }
    }
    None
}

pub fn choose_memory_mb(total_mb: u64) -> u64 {
    if total_mb >= 2048 {
        256
    } else if total_mb >= 1024 {
        192
    } else if total_mb >= 512 {
        128
    } else {
        64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip() {
        let mut s = Settings::default();
        s.window_width = 1920.0;
        s.window_height = 1080.0;
        s.maximized = true;
        s.zoom = 1.25;
        s.display = "sdl".into();
        s.memory = "512M".into();
        s.project_dir = PathBuf::from("/home/u/proj");
        s.ai_mode = "http".into();
        s.ai_cmd = "opencode".into();
        s.ai_model = "m1".into();
        s.ai_endpoint = "https://example.invalid/v1".into();
        s.max_lines = 5000;
        s.show_consoles = false;
        let back = Settings::parse(&s.serialize());
        assert_eq!(back.window_width, 1920.0);
        assert_eq!(back.window_height, 1080.0);
        assert!(back.maximized);
        assert_eq!(back.zoom, 1.25);
        assert_eq!(back.display, "sdl");
        assert_eq!(back.memory, "512M");
        assert_eq!(back.project_dir, PathBuf::from("/home/u/proj"));
        assert_eq!(back.ai_mode, "http");
        assert_eq!(back.ai_endpoint, "https://example.invalid/v1");
        assert_eq!(back.max_lines, 5000);
        assert!(!back.show_consoles);
    }

    #[test]
    fn parse_clamps_and_ignores_junk() {
        let s = Settings::parse("window_width=10\nzoom=99\nbogus=1\n# comment\nnoeq\nmax_lines=5\n");
        assert_eq!(s.window_width, MIN_WINDOW_WIDTH);
        assert_eq!(s.zoom, 3.0);
        assert_eq!(s.max_lines, 100);
        assert_eq!(s.display, "");
    }

    #[test]
    fn meminfo_parsing_and_sizing() {
        assert_eq!(parse_memtotal_kb("MemFree: 1 kB\nMemTotal:       16384000 kB\n"), Some(16384000));
        assert_eq!(parse_memtotal_kb("nothing here"), None);
        assert_eq!(choose_memory_mb(16384), 256);
        assert_eq!(choose_memory_mb(1536), 192);
        assert_eq!(choose_memory_mb(768), 128);
        assert_eq!(choose_memory_mb(256), 64);
    }
}
