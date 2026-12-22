//! INI configuration persistence and CLI argument parsing.

use std::fs;
use std::path::{Path, PathBuf};

pub const MIN_INTERVAL_MS: u64 = 250;
pub const DEFAULT_INTERVAL_MS: u64 = 1500;
pub const DEFAULT_BRIGHTNESS: u32 = 100;
pub const DEFAULT_DIM_BRIGHTNESS: u32 = 20;

/// Returns the default per-user application data directory (`%LOCALAPPDATA%\r15-minitela`).
pub fn default_app_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("r15-minitela")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedConfig {
    pub port: String,
    pub interval_ms: u64,
    pub brightness: u32,
    pub dim_brightness: u32,
    pub disk: String,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            port: "auto".to_string(),
            interval_ms: DEFAULT_INTERVAL_MS,
            brightness: DEFAULT_BRIGHTNESS,
            dim_brightness: DEFAULT_DIM_BRIGHTNESS,
            disk: "C:\\".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub port: String,
    pub interval_ms: u64,
    pub brightness: u32,
    pub dim_brightness: u32,
    pub disk: String,
    pub log_file: PathBuf,
    pub config_file: PathBuf,
    pub console: bool,
    pub once: bool,
    pub no_auto_flash: bool,
    pub force_flash: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        let app_dir = default_app_dir();
        let persisted = PersistedConfig::default();
        Self {
            port: persisted.port,
            interval_ms: persisted.interval_ms,
            brightness: persisted.brightness,
            dim_brightness: persisted.dim_brightness,
            disk: persisted.disk,
            log_file: app_dir.join("daemon.log"),
            config_file: app_dir.join("config.ini"),
            console: false,
            once: false,
            no_auto_flash: false,
            force_flash: false,
        }
    }
}

impl AppConfig {
    pub fn to_persisted(&self) -> PersistedConfig {
        PersistedConfig {
            port: self.port.clone(),
            interval_ms: self.interval_ms.max(MIN_INTERVAL_MS),
            brightness: self.brightness.min(100),
            dim_brightness: self.dim_brightness.min(100),
            disk: self.disk.clone(),
        }
    }

    pub fn apply_persisted(&mut self, p: &PersistedConfig) {
        self.port = p.port.clone();
        self.interval_ms = p.interval_ms.max(MIN_INTERVAL_MS);
        self.brightness = p.brightness.min(100);
        self.dim_brightness = p.dim_brightness.min(100);
        self.disk = p.disk.clone();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    Help,
    Run(AppConfig),
}

pub fn usage_text() -> &'static str {
    "\
Usage: r15-minitela [OPTIONS]

Options:
  --port <auto|COMx>         Serial port selection (default: auto)
  --interval-ms <u64>        Metrics update interval in ms, min 250 (default: 1500)
  --brightness <0..100>      Display brightness percentage (default: 100)
  --dim-brightness <0..100>  Brightness when laptop display dims (default: 20)
  --disk <path>              Disk path for usage metric (default: C:\\)
  --log-file <path>          Path to rotating log file
  --console                  Log messages to stdout/stderr
  --once                     Connect, push one metric frame, and exit
  --no-auto-flash            Skip automatic layout signature check/flash
  --flash-layout             Flash embedded layout to device and exit
  -h, --help                 Show this help message and exit"
}

pub fn parse_ini(content: &str) -> PersistedConfig {
    let mut cfg = PersistedConfig::default();

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with('#')
            || line.starts_with(';')
            || line.starts_with('[')
        {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        let val = raw_val.trim();

        match key {
            "port" if !val.is_empty() => cfg.port = val.to_string(),
            "interval_ms" => {
                if let Ok(parsed) = val.parse::<u64>() {
                    cfg.interval_ms = parsed.max(MIN_INTERVAL_MS);
                }
            }
            "brightness" => {
                if let Ok(parsed) = val.parse::<u32>() {
                    cfg.brightness = parsed.min(100);
                }
            }
            "dim_brightness" => {
                if let Ok(parsed) = val.parse::<u32>() {
                    cfg.dim_brightness = parsed.min(100);
                }
            }
            "disk" if !val.is_empty() => cfg.disk = val.to_string(),
            _ => {}
        }
    }

    cfg
}

pub fn serialize_ini(cfg: &PersistedConfig) -> String {
    format!(
        "port={}\ninterval_ms={}\nbrightness={}\ndim_brightness={}\ndisk={}\n",
        cfg.port,
        cfg.interval_ms.max(MIN_INTERVAL_MS),
        cfg.brightness.min(100),
        cfg.dim_brightness.min(100),
        cfg.disk,
    )
}

pub fn load_ini(path: &Path) -> Result<PersistedConfig, String> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(parse_ini(&content)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PersistedConfig::default()),
        Err(e) => Err(format!("Failed to read config {}: {}", path.display(), e)),
    }
}

pub fn save_ini(path: &Path, cfg: &PersistedConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create config directory {}: {}",
                    parent.display(),
                    e
                )
            })?;
        }
    }
    let body = serialize_ini(cfg);
    fs::write(path, body).map_err(|e| format!("Failed to write config {}: {}", path.display(), e))
}

fn next_value(
    flag: &str,
    iter: &mut std::iter::Peekable<impl Iterator<Item = String>>,
) -> Result<String, String> {
    iter.next()
        .ok_or_else(|| format!("Missing value for {}", flag))
}

pub fn parse_args_with_base<I, S>(args: I, mut base: AppConfig) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter().map(|s| s.as_ref().to_string()).peekable();

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliAction::Help),
            "--port" => {
                let val = next_value("--port", &mut iter)?;
                if val.trim().is_empty() {
                    return Err("--port value cannot be empty".to_string());
                }
                base.port = val;
            }
            "--interval-ms" => {
                let val = next_value("--interval-ms", &mut iter)?;
                let parsed = val
                    .parse::<u64>()
                    .map_err(|_| format!("Invalid --interval-ms value: {}", val))?;
                base.interval_ms = parsed.max(MIN_INTERVAL_MS);
            }
            "--brightness" => {
                let val = next_value("--brightness", &mut iter)?;
                let parsed = val
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid --brightness value: {}", val))?;
                base.brightness = parsed.min(100);
            }
            "--dim-brightness" => {
                let val = next_value("--dim-brightness", &mut iter)?;
                let parsed = val
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid --dim-brightness value: {}", val))?;
                base.dim_brightness = parsed.min(100);
            }
            "--disk" => {
                let val = next_value("--disk", &mut iter)?;
                if val.trim().is_empty() {
                    return Err("--disk value cannot be empty".to_string());
                }
                base.disk = val;
            }
            "--log-file" => {
                let val = next_value("--log-file", &mut iter)?;
                if val.trim().is_empty() {
                    return Err("--log-file value cannot be empty".to_string());
                }
                base.log_file = PathBuf::from(val);
            }
            "--console" => base.console = true,
            "--once" => base.once = true,
            "--no-auto-flash" => base.no_auto_flash = true,
            "--flash-layout" => base.force_flash = true,
            other => return Err(format!("Unknown argument: {}", other)),
        }
    }

    Ok(CliAction::Run(base))
}

pub fn parse_args<I, S>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    parse_args_with_base(args, AppConfig::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ini_roundtrip() {
        let cfg = PersistedConfig {
            port: "COM7".to_string(),
            interval_ms: 500,
            brightness: 75,
            dim_brightness: 15,
            disk: "D:\\".to_string(),
        };
        let ini = serialize_ini(&cfg);
        let parsed = parse_ini(&ini);
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn test_ini_malformed_and_clamping() {
        let raw = "\
# comment line
; another comment

[section]
unknown_key = foo
line_without_equals
port = COM4
interval_ms = 50
brightness = 250
dim_brightness = not_a_number
disk =
";
        let parsed = parse_ini(raw);
        assert_eq!(parsed.port, "COM4");
        assert_eq!(parsed.interval_ms, MIN_INTERVAL_MS);
        assert_eq!(parsed.brightness, 100);
        assert_eq!(parsed.dim_brightness, DEFAULT_DIM_BRIGHTNESS);
        assert_eq!(parsed.disk, "C:\\");
    }

    #[test]
    fn test_save_and_load_ini_file() {
        let unique = format!(
            "r15_minitela_cfg_test_{}_{}.ini",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let temp_dir =
            std::env::temp_dir().join(format!("r15_minitela_dir_{}", std::process::id()));
        let path = temp_dir.join(unique);

        let missing = load_ini(&path).expect("missing file should return defaults");
        assert_eq!(missing, PersistedConfig::default());

        let cfg = PersistedConfig {
            port: "COM9".to_string(),
            interval_ms: 2000,
            brightness: 60,
            dim_brightness: 10,
            disk: "E:\\".to_string(),
        };
        save_ini(&path, &cfg).expect("save_ini should succeed");
        let loaded = load_ini(&path).expect("load_ini should succeed");
        assert_eq!(loaded, cfg);

        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(&temp_dir);
    }

    #[test]
    fn test_app_config_persisted_conversion() {
        let mut app = AppConfig::default();
        let persisted = PersistedConfig {
            port: "COM5".to_string(),
            interval_ms: 100, // should clamp on apply
            brightness: 150,  // should clamp on apply
            dim_brightness: 30,
            disk: "D:\\".to_string(),
        };
        app.apply_persisted(&persisted);
        assert_eq!(app.port, "COM5");
        assert_eq!(app.interval_ms, MIN_INTERVAL_MS);
        assert_eq!(app.brightness, 100);
        assert_eq!(app.dim_brightness, 30);
        assert_eq!(app.disk, "D:\\");

        let back = app.to_persisted();
        assert_eq!(back.interval_ms, MIN_INTERVAL_MS);
        assert_eq!(back.brightness, 100);
    }

    #[test]
    fn test_parse_args_overrides_and_flags() {
        let mut base = AppConfig::default();
        base.apply_persisted(&PersistedConfig {
            port: "COM3".to_string(),
            interval_ms: 1000,
            brightness: 80,
            dim_brightness: 25,
            disk: "C:\\".to_string(),
        });

        let action = parse_args_with_base(
            [
                "--port",
                "COM8",
                "--interval-ms",
                "100",
                "--brightness",
                "140",
                "--dim-brightness",
                "5",
                "--disk",
                "F:\\",
                "--log-file",
                "custom.log",
                "--console",
                "--once",
                "--no-auto-flash",
                "--flash-layout",
            ],
            base,
        )
        .expect("parse_args_with_base should succeed");

        let CliAction::Run(cfg) = action else {
            panic!("expected CliAction::Run");
        };
        assert_eq!(cfg.port, "COM8");
        assert_eq!(cfg.interval_ms, MIN_INTERVAL_MS);
        assert_eq!(cfg.brightness, 100);
        assert_eq!(cfg.dim_brightness, 5);
        assert_eq!(cfg.disk, "F:\\");
        assert_eq!(cfg.log_file, PathBuf::from("custom.log"));
        assert!(cfg.console);
        assert!(cfg.once);
        assert!(cfg.no_auto_flash);
        assert!(cfg.force_flash);
    }

    #[test]
    fn test_parse_args_help_and_errors() {
        assert_eq!(parse_args(["--help"]), Ok(CliAction::Help));
        assert_eq!(parse_args(["-h"]), Ok(CliAction::Help));

        assert!(parse_args(["--unknown"]).is_err());
        assert!(parse_args(["--port"]).is_err());
        assert!(parse_args(["--interval-ms", "abc"]).is_err());
        assert!(parse_args(["--brightness", "-1"]).is_err());
        assert!(parse_args(["--dim-brightness", "xyz"]).is_err());
    }

    #[test]
    fn test_usage_text_lists_all_flags() {
        let usage = usage_text();
        for flag in [
            "--port",
            "--interval-ms",
            "--brightness",
            "--dim-brightness",
            "--disk",
            "--log-file",
            "--console",
            "--once",
            "--no-auto-flash",
            "--flash-layout",
            "--help",
        ] {
            assert!(usage.contains(flag), "usage missing {}", flag);
        }
    }
}
