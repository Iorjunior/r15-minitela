#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use r15_minitela::power::DisplayPowerEvent;
use r15_minitela::{autostart, config, device, metrics, protocol, tray, upload};

const MAX_LOG_BYTES: u64 = 256 * 1024;
const RECONNECT_MIN: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(10);
const LOOP_WAIT_CAP: Duration = Duration::from_millis(250);
const RESUME_USB_DELAY_MS: u64 = 1500;
const REBOOT_INITIAL_WAIT: Duration = Duration::from_secs(6);
const REBOOT_MAX_ATTEMPTS: usize = 14;
const REBOOT_RETRY_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayState {
    On,
    Dimmed,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PowerTransition {
    NoChange,
    TurnOff,
    SetDimmed { pause_metrics: bool },
    WakeRestore { delay_ms: u64 },
}

fn apply_power_event(
    current: DisplayState,
    event: DisplayPowerEvent,
    dim_brightness: u32,
) -> (DisplayState, PowerTransition) {
    match event {
        DisplayPowerEvent::Off | DisplayPowerEvent::Suspend => {
            if current == DisplayState::Off {
                (DisplayState::Off, PowerTransition::NoChange)
            } else {
                (DisplayState::Off, PowerTransition::TurnOff)
            }
        }
        DisplayPowerEvent::Dimmed => {
            if current == DisplayState::Dimmed {
                (DisplayState::Dimmed, PowerTransition::NoChange)
            } else {
                (
                    DisplayState::Dimmed,
                    PowerTransition::SetDimmed {
                        pause_metrics: dim_brightness == 0,
                    },
                )
            }
        }
        DisplayPowerEvent::On => {
            if current == DisplayState::On {
                (DisplayState::On, PowerTransition::NoChange)
            } else {
                (
                    DisplayState::On,
                    PowerTransition::WakeRestore { delay_ms: 0 },
                )
            }
        }
        DisplayPowerEvent::Resume => (
            DisplayState::On,
            PowerTransition::WakeRestore {
                delay_ms: RESUME_USB_DELAY_MS,
            },
        ),
    }
}

fn compute_effective_brightness(
    display_state: DisplayState,
    user_brightness: u32,
    dim_brightness: u32,
) -> u32 {
    match display_state {
        DisplayState::Off => 0,
        DisplayState::Dimmed => dim_brightness.min(user_brightness),
        DisplayState::On => user_brightness,
    }
}

/// Computes the next `(user_brightness, last_nonzero_brightness)` pair when toggling the screen
/// on/off via the dedicated `MiniTela` hardware key (`VK_F16`).
fn toggle_brightness(current: u32, last_nonzero: u32) -> (u32, u32) {
    if current > 0 {
        (0, current.min(100))
    } else {
        let restored = if last_nonzero > 0 {
            last_nonzero.min(100)
        } else {
            config::DEFAULT_BRIGHTNESS
        };
        (restored, restored)
    }
}

struct Logger {
    path: PathBuf,
    console: bool,
    file: Option<File>,
}

impl Logger {
    fn new(path: PathBuf, console: bool) -> Self {
        let mut logger = Self {
            path,
            console,
            file: None,
        };
        logger.ensure_open_and_rotate();
        logger
    }

    fn rotated_path(path: &Path) -> PathBuf {
        let mut os = path.as_os_str().to_os_string();
        os.push(".old");
        PathBuf::from(os)
    }

    fn ensure_parent_dir(&self) -> Result<(), std::io::Error> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        Ok(())
    }

    fn rotate_if_needed(&mut self) {
        let Ok(meta) = fs::metadata(&self.path) else {
            return;
        };
        if meta.len() <= MAX_LOG_BYTES {
            return;
        }

        // Release active file handle before renaming on Windows.
        self.file = None;
        let old_path = Self::rotated_path(&self.path);
        if old_path.exists() {
            if let Err(e) = fs::remove_file(&old_path) {
                eprintln!(
                    "[Logger] Failed to remove previous rotated log '{}': {}",
                    old_path.display(),
                    e
                );
            }
        }
        if let Err(e) = fs::rename(&self.path, &old_path) {
            eprintln!(
                "[Logger] Failed to rotate log '{}' -> '{}': {}",
                self.path.display(),
                old_path.display(),
                e
            );
        }
    }

    fn ensure_open_and_rotate(&mut self) {
        self.rotate_if_needed();
        if self.file.is_some() {
            return;
        }
        if let Err(e) = self.ensure_parent_dir() {
            eprintln!(
                "[Logger] Failed to create log directory for '{}': {}",
                self.path.display(),
                e
            );
            return;
        }
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            Ok(f) => self.file = Some(f),
            Err(e) => {
                eprintln!(
                    "[Logger] Failed to open log file '{}': {}",
                    self.path.display(),
                    e
                );
            }
        }
    }

    fn log(&mut self, level: &str, msg: &str) {
        let epoch_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = format!("[{}] [{}] {}", epoch_secs, level, msg);

        if self.console || cfg!(debug_assertions) {
            if level == "ERROR" || level == "WARN" {
                eprintln!("{}", line);
            } else {
                println!("{}", line);
            }
        }

        self.ensure_open_and_rotate();
        if let Some(f) = self.file.as_mut() {
            if let Err(e) = writeln!(f, "{}", line).and_then(|_| f.flush()) {
                eprintln!(
                    "[Logger] Failed writing to '{}': {}",
                    self.path.display(),
                    e
                );
                self.file = None;
            }
        } else if !(self.console || cfg!(debug_assertions)) {
            eprintln!("{}", line);
        }
    }

    fn info(&mut self, msg: &str) {
        self.log("INFO", msg);
    }

    fn warn(&mut self, msg: &str) {
        self.log("WARN", msg);
    }

    fn error(&mut self, msg: &str) {
        self.log("ERROR", msg);
    }
}

#[cfg(windows)]
mod single_instance {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    pub struct SingleInstanceGuard(HANDLE);

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub enum AcquireOutcome {
        Acquired(SingleInstanceGuard),
        AlreadyRunning,
    }

    pub fn acquire() -> Result<AcquireOutcome, String> {
        let wide_name: Vec<u16> = "Local\\r15_minitela_tray\0".encode_utf16().collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide_name.as_ptr()) };
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            return Err(format!("CreateMutexW failed with error {}", err));
        }

        let guard = SingleInstanceGuard(handle);
        let last_err = unsafe { GetLastError() };
        if last_err == ERROR_ALREADY_EXISTS {
            drop(guard);
            return Ok(AcquireOutcome::AlreadyRunning);
        }

        Ok(AcquireOutcome::Acquired(guard))
    }
}

fn connect_raw(port_cfg: &str) -> Result<device::Device, String> {
    if port_cfg.eq_ignore_ascii_case("auto") {
        device::auto_connect()
    } else {
        device::connect_port(port_cfg)
    }
}

#[cfg(windows)]
fn run_once(cfg: &config::AppConfig, logger: &mut Logger) -> Result<(), String> {
    logger.info(&format!(
        "Running single-shot metrics push (port={}, disk={}, brightness={}%)",
        cfg.port, cfg.disk, cfg.brightness
    ));

    let mut collector = metrics::MetricsCollector::new(&cfg.disk);
    collector.collect()?;
    std::thread::sleep(Duration::from_millis(250));

    let mut dev = connect_raw(&cfg.port)?;
    dev.show_page(1)?;
    dev.set_brightness(cfg.brightness)?;
    logger.info(&format!("Connected to minitela on {}", dev.port_name()));

    let m = collector.collect()?;
    let payload = m.to_payload();
    dev.sync_page1(&payload, None)?;
    logger.info(&format!(
        "Pushed Page 1 metrics (CPU {}%, RAM {}%, NET {}, DISK {}%)",
        m.cpu_percent, m.ram_percent, m.net_label, m.disk_percent
    ));

    Ok(())
}

#[cfg(not(windows))]
fn run_once(_cfg: &config::AppConfig, _logger: &mut Logger) -> Result<(), String> {
    Err("r15-minitela is only supported on Windows".to_string())
}

#[cfg(windows)]
fn run_flash_layout(cfg: &config::AppConfig, logger: &mut Logger) -> Result<(), String> {
    logger.info(&format!(
        "Flashing embedded Texture.acf ({} bytes) on port={}",
        upload::EMBEDDED_TEXTURE_ACF.len(),
        cfg.port
    ));

    let mut dev = connect_raw(&cfg.port)?;
    let outcome = upload::upload_texture(
        &mut dev,
        upload::EMBEDDED_TEXTURE_ACF,
        protocol::ADDR_TEXTURE,
        |sent, total| {
            let pct = (sent * 100) / total.max(1);
            logger.info(&format!("Upload progress: {}% ({}/{})", pct, sent, total));
        },
    )?;

    let mut reconnected = match outcome {
        upload::UploadOutcome::Flashed => {
            logger.info("Upload finished; waiting for device reboot...");
            drop(dev);
            upload::reconnect_after_reboot(
                &cfg.port,
                REBOOT_INITIAL_WAIT,
                REBOOT_MAX_ATTEMPTS,
                REBOOT_RETRY_INTERVAL,
            )?
        }
        upload::UploadOutcome::AlreadyPresent => {
            logger.info("Embedded Texture.acf MD5 already present on device.");
            dev
        }
    };

    if !reconnected.has_layout_signature(protocol::LAYOUT_SIGNATURE_CURRENT)? {
        return Err("Layout signature verification failed after flash".to_string());
    }

    reconnected.show_page(1)?;
    reconnected.set_brightness(cfg.brightness)?;
    logger.info("Layout signature verified and Page 1 restored.");
    Ok(())
}

#[cfg(not(windows))]
fn run_flash_layout(_cfg: &config::AppConfig, _logger: &mut Logger) -> Result<(), String> {
    Err("r15-minitela is only supported on Windows".to_string())
}

#[cfg(windows)]
fn make_snapshot(
    dev: Option<&device::Device>,
    metrics_summary: Option<&str>,
    cfg: &config::AppConfig,
    display_state: DisplayState,
    autostart_enabled: bool,
    is_flashing: bool,
) -> tray::TrayStatusSnapshot {
    let (status_line, tooltip) = match dev {
        Some(d) => {
            let port = d.port_name();
            let line = if is_flashing {
                "Atualizando layout...".to_string()
            } else if display_state == DisplayState::Off {
                format!("Conectado ({}) — Tela desligada", port)
            } else if cfg.brightness == 0 {
                format!("Conectado ({}) — Brilho 0%", port)
            } else if let Some(summary) = metrics_summary {
                format!("Conectado ({}) — {}", port, summary)
            } else {
                format!("Conectado ({})", port)
            };
            (line, format!("R15 Minitela — Conectado ({})", port))
        }
        None => (
            "Desconectado (procurando...)".to_string(),
            "R15 Minitela — Desconectado".to_string(),
        ),
    };

    tray::TrayStatusSnapshot {
        status_line,
        tooltip,
        brightness: cfg.brightness,
        autostart_enabled,
        is_flashing,
    }
}

#[cfg(windows)]
fn flash_and_verify(
    cfg: &config::AppConfig,
    mut dev: device::Device,
    tray_handle: &tray::TrayHandle,
    autostart_enabled: bool,
    initial_balloon: &str,
    logger: &mut Logger,
) -> Result<device::Device, String> {
    tray_handle.update_status(tray::TrayStatusSnapshot {
        status_line: "Atualizando telinha (0%)...".to_string(),
        tooltip: "R15 Minitela — Atualizando telinha (0%)...".to_string(),
        brightness: cfg.brightness,
        autostart_enabled,
        is_flashing: true,
    });
    tray_handle.notify_balloon("R15 Minitela", initial_balloon, false);

    let outcome = upload::upload_texture(
        &mut dev,
        upload::EMBEDDED_TEXTURE_ACF,
        protocol::ADDR_TEXTURE,
        |sent, total| {
            let pct = (sent * 100) / total.max(1);
            logger.info(&format!("Flash progress: {}% ({}/{})", pct, sent, total));
            tray_handle.update_status(tray::TrayStatusSnapshot {
                status_line: format!("Atualizando telinha ({}%)...", pct),
                tooltip: format!("R15 Minitela — Atualizando telinha ({}%)...", pct),
                brightness: cfg.brightness,
                autostart_enabled,
                is_flashing: true,
            });
        },
    )?;

    let mut reconnected = match outcome {
        upload::UploadOutcome::Flashed => {
            logger.info("Texture upload complete; waiting for device reboot...");
            tray_handle.update_status(tray::TrayStatusSnapshot {
                status_line: "Reiniciando telinha...".to_string(),
                tooltip: "R15 Minitela — Reiniciando telinha...".to_string(),
                brightness: cfg.brightness,
                autostart_enabled,
                is_flashing: true,
            });
            drop(dev);
            upload::reconnect_after_reboot(
                &cfg.port,
                REBOOT_INITIAL_WAIT,
                REBOOT_MAX_ATTEMPTS,
                REBOOT_RETRY_INTERVAL,
            )?
        }
        upload::UploadOutcome::AlreadyPresent => {
            logger.info("Device flash already matches embedded Texture.acf MD5.");
            dev
        }
    };

    match reconnected.has_layout_signature(protocol::LAYOUT_SIGNATURE_CURRENT) {
        Ok(true) => {
            logger.info(&format!(
                "Verified layout signature 0x{:08X} after flash.",
                protocol::LAYOUT_SIGNATURE_CURRENT
            ));
            tray_handle.notify_balloon(
                "R15 Minitela",
                "Layout da minitela configurado com sucesso!",
                false,
            );
            Ok(reconnected)
        }
        Ok(false) => Err(format!(
            "Layout signature mismatch after flash (expected 0x{:08X})",
            protocol::LAYOUT_SIGNATURE_CURRENT
        )),
        Err(e) => Err(format!(
            "Failed to verify layout signature after flash: {}",
            e
        )),
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn handle_power_transition(
    transition: PowerTransition,
    cfg: &config::AppConfig,
    logger: &mut Logger,
    dev: &mut Option<device::Device>,
    last_payload: &mut Option<device::Page1Payload>,
    reconnect_backoff: &mut Duration,
    next_connect_at: &mut Instant,
    next_metrics_at: &mut Instant,
) {
    match transition {
        PowerTransition::NoChange => {}
        PowerTransition::TurnOff => {
            logger.info("Display off/suspend event; setting brightness to 0 and pausing metrics.");
            if let Some(d) = dev.as_mut() {
                if let Err(e) = d.set_brightness(0) {
                    logger.warn(&format!(
                        "Failed to turn off brightness on {}: {}; dropping handle.",
                        d.port_name(),
                        e
                    ));
                    *dev = None;
                }
            }
            *last_payload = None;
        }
        PowerTransition::SetDimmed { pause_metrics } => {
            let effective = compute_effective_brightness(
                DisplayState::Dimmed,
                cfg.brightness,
                cfg.dim_brightness,
            );
            logger.info(&format!(
                "Display dimmed; setting brightness to {}% (pause_metrics={}).",
                effective,
                pause_metrics || effective == 0
            ));
            if let Some(d) = dev.as_mut() {
                if let Err(e) = d.set_brightness(effective) {
                    logger.warn(&format!(
                        "Failed to dim brightness on {}: {}; dropping handle.",
                        d.port_name(),
                        e
                    ));
                    *dev = None;
                    *last_payload = None;
                }
            }
            if effective > 0 && !pause_metrics {
                *next_metrics_at = Instant::now();
            }
        }
        PowerTransition::WakeRestore { delay_ms } => {
            let effective =
                compute_effective_brightness(DisplayState::On, cfg.brightness, cfg.dim_brightness);
            logger.info(&format!(
                "Display wake/resume event (delay_ms={}); restoring Page 1 and brightness {}%.",
                delay_ms, effective
            ));
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
                // Drop existing handle after OS suspend so USB CDC re-enumerates cleanly.
                *dev = None;
            } else if let Some(d) = dev.as_mut() {
                if let Err(e) = d.show_page(1).and_then(|_| d.set_brightness(effective)) {
                    logger.warn(&format!(
                        "Wake restore failed on {}: {}; forcing reconnect.",
                        d.port_name(),
                        e
                    ));
                    *dev = None;
                }
            }
            *last_payload = None;
            *reconnect_backoff = RECONNECT_MIN;
            let now = Instant::now();
            *next_connect_at = now;
            *next_metrics_at = now;
        }
    }
}

#[cfg(windows)]
fn connect_and_provision(
    cfg: &mut config::AppConfig,
    display_state: DisplayState,
    auto_flash_attempted: &mut bool,
    tray_handle: &tray::TrayHandle,
    autostart_enabled: bool,
    logger: &mut Logger,
) -> Result<device::Device, String> {
    let mut connected = connect_raw(&cfg.port)?;
    logger.info(&format!(
        "Connected to minitela on port {}",
        connected.port_name()
    ));

    if !cfg.no_auto_flash && !*auto_flash_attempted {
        match connected.has_layout_signature(protocol::LAYOUT_SIGNATURE_CURRENT) {
            Ok(true) => {
                logger.info(&format!(
                    "Layout signature 0x{:08X} verified; skipping flash.",
                    protocol::LAYOUT_SIGNATURE_CURRENT
                ));
            }
            Ok(false) => {
                logger.info(
                    "Layout signature missing/outdated; starting automatic Texture.acf provisioning.",
                );
                *auto_flash_attempted = true;
                match flash_and_verify(
                    cfg,
                    connected,
                    tray_handle,
                    autostart_enabled,
                    "Configurando a minitela pela primeira vez... aguarde alguns segundos.",
                    logger,
                ) {
                    Ok(reconnected) => connected = reconnected,
                    Err(e) => {
                        tray_handle.notify_balloon(
                            "R15 Minitela — Erro",
                            format!("Falha ao configurar o layout da minitela: {}", e),
                            true,
                        );
                        return Err(e);
                    }
                }
            }
            Err(e) => {
                logger.warn(&format!(
                    "Failed to read layout signature (skipping auto-flash on transient read error): {}",
                    e
                ));
            }
        }
    }

    let effective = compute_effective_brightness(display_state, cfg.brightness, cfg.dim_brightness);
    connected.show_page(1)?;
    connected.set_brightness(effective)?;
    Ok(connected)
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn apply_user_brightness(
    level: u32,
    source: &str,
    cfg: &mut config::AppConfig,
    last_nonzero_brightness: &mut u32,
    display_state: DisplayState,
    logger: &mut Logger,
    dev: &mut Option<device::Device>,
    last_payload: &mut Option<device::Page1Payload>,
    next_connect_at: &mut Instant,
    next_metrics_at: &mut Instant,
) {
    let prev_effective =
        compute_effective_brightness(display_state, cfg.brightness, cfg.dim_brightness);
    cfg.brightness = level.min(100);
    if cfg.brightness > 0 {
        *last_nonzero_brightness = cfg.brightness;
    }
    if let Err(e) = config::save_ini(&cfg.config_file, &cfg.to_persisted()) {
        logger.warn(&format!("Failed to save config.ini: {}", e));
    }

    let new_effective =
        compute_effective_brightness(display_state, cfg.brightness, cfg.dim_brightness);
    logger.info(&format!(
        "{} set brightness to {}% (effective {}%)",
        source, cfg.brightness, new_effective
    ));

    if let Some(d) = dev.as_mut() {
        let apply_res = if prev_effective == 0 && new_effective > 0 {
            *last_payload = None;
            *next_metrics_at = Instant::now();
            d.show_page(1).and_then(|_| d.set_brightness(new_effective))
        } else {
            d.set_brightness(new_effective)
        };
        if let Err(e) = apply_res {
            logger.warn(&format!(
                "Failed to apply brightness on {}: {}; dropping handle.",
                d.port_name(),
                e
            ));
            *dev = None;
            *last_payload = None;
            *next_connect_at = Instant::now();
        }
    }
}

#[cfg(windows)]
fn run_daemon(mut cfg: config::AppConfig, logger: &mut Logger) -> Result<(), String> {
    let _instance_guard = match single_instance::acquire()? {
        single_instance::AcquireOutcome::Acquired(guard) => guard,
        single_instance::AcquireOutcome::AlreadyRunning => {
            logger.info("Another r15-minitela instance is already running; exiting.");
            return Ok(());
        }
    };

    let mut autostart_enabled = match autostart::is_enabled() {
        Ok(enabled) => enabled,
        Err(e) => {
            logger.warn(&format!("Failed to query autostart state: {}", e));
            false
        }
    };

    let mut display_state = DisplayState::On;
    let initial_snapshot = make_snapshot(None, None, &cfg, display_state, autostart_enabled, false);
    let (event_tx, event_rx) = mpsc::channel();
    let mut tray_handle = tray::start_tray_host(event_tx, initial_snapshot)?;

    logger.info(&format!(
        "Started r15-minitela (port={}, interval_ms={}, brightness={}%, dim_brightness={}%, disk={}, no_auto_flash={})",
        cfg.port, cfg.interval_ms, cfg.brightness, cfg.dim_brightness, cfg.disk, cfg.no_auto_flash
    ));

    let mut collector = metrics::MetricsCollector::new(&cfg.disk);
    if let Err(e) = collector.collect() {
        logger.warn(&format!("Initial metrics warm-up failed: {}", e));
    }

    let mut dev: Option<device::Device> = None;
    let mut last_payload: Option<device::Page1Payload> = None;
    let mut last_metrics_summary: Option<String> = None;
    let mut last_nonzero_brightness = if cfg.brightness > 0 {
        cfg.brightness
    } else {
        config::DEFAULT_BRIGHTNESS
    };
    let mut auto_flash_attempted = false;
    let mut reconnect_backoff = RECONNECT_MIN;
    let mut next_connect_at = Instant::now();
    let mut next_metrics_at = Instant::now();
    let mut should_exit = false;

    while !should_exit {
        let effective_brightness =
            compute_effective_brightness(display_state, cfg.brightness, cfg.dim_brightness);
        let is_active = effective_brightness > 0;
        let needs_connect = dev.is_none() && display_state != DisplayState::Off;
        let now = Instant::now();
        let wait_duration = if needs_connect {
            next_connect_at
                .saturating_duration_since(now)
                .min(LOOP_WAIT_CAP)
        } else if is_active && dev.is_some() {
            next_metrics_at
                .saturating_duration_since(now)
                .min(LOOP_WAIT_CAP)
        } else {
            LOOP_WAIT_CAP
        };

        let mut pending_events = Vec::new();
        match event_rx.recv_timeout(wait_duration) {
            Ok(first_event) => {
                pending_events.push(first_event);
                while let Ok(ev) = event_rx.try_recv() {
                    pending_events.push(ev);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Tray event channel disconnected unexpectedly".to_string());
            }
        }

        for ev in pending_events {
            match ev {
                tray::AppEvent::Power(power_ev) => {
                    let (next_state, transition) =
                        apply_power_event(display_state, power_ev, cfg.dim_brightness);
                    display_state = next_state;
                    handle_power_transition(
                        transition,
                        &cfg,
                        logger,
                        &mut dev,
                        &mut last_payload,
                        &mut reconnect_backoff,
                        &mut next_connect_at,
                        &mut next_metrics_at,
                    );
                    tray_handle.update_status(make_snapshot(
                        dev.as_ref(),
                        last_metrics_summary.as_deref(),
                        &cfg,
                        display_state,
                        autostart_enabled,
                        false,
                    ));
                }
                tray::AppEvent::Tray(tray::TrayCommand::SetBrightness(level)) => {
                    apply_user_brightness(
                        level,
                        "Tray menu",
                        &mut cfg,
                        &mut last_nonzero_brightness,
                        display_state,
                        logger,
                        &mut dev,
                        &mut last_payload,
                        &mut next_connect_at,
                        &mut next_metrics_at,
                    );
                    tray_handle.update_status(make_snapshot(
                        dev.as_ref(),
                        last_metrics_summary.as_deref(),
                        &cfg,
                        display_state,
                        autostart_enabled,
                        false,
                    ));
                }
                tray::AppEvent::Tray(tray::TrayCommand::ToggleScreen) => {
                    let (next_level, next_last_nonzero) =
                        toggle_brightness(cfg.brightness, last_nonzero_brightness);
                    last_nonzero_brightness = next_last_nonzero;
                    apply_user_brightness(
                        next_level,
                        "MiniTela key (F16)",
                        &mut cfg,
                        &mut last_nonzero_brightness,
                        display_state,
                        logger,
                        &mut dev,
                        &mut last_payload,
                        &mut next_connect_at,
                        &mut next_metrics_at,
                    );
                    tray_handle.update_status(make_snapshot(
                        dev.as_ref(),
                        last_metrics_summary.as_deref(),
                        &cfg,
                        display_state,
                        autostart_enabled,
                        false,
                    ));
                }
                tray::AppEvent::Tray(tray::TrayCommand::ToggleAutostart) => {
                    let res = if autostart_enabled {
                        autostart::disable()
                    } else {
                        autostart::enable_for_current_exe()
                    };
                    match res {
                        Ok(()) => {
                            autostart_enabled = !autostart_enabled;
                            logger.info(&format!("Autostart toggled: {}", autostart_enabled));
                        }
                        Err(e) => {
                            logger.error(&format!("Failed to toggle autostart: {}", e));
                            tray_handle.notify_balloon(
                                "R15 Minitela — Erro",
                                format!("Falha ao alterar inicialização automática: {}", e),
                                true,
                            );
                        }
                    }
                    tray_handle.update_status(make_snapshot(
                        dev.as_ref(),
                        last_metrics_summary.as_deref(),
                        &cfg,
                        display_state,
                        autostart_enabled,
                        false,
                    ));
                }
                tray::AppEvent::Tray(tray::TrayCommand::ReflashLayout) => {
                    logger.info("Manual layout re-flash requested from tray menu.");
                    let target_dev = match dev.take() {
                        Some(d) => Ok(d),
                        None => connect_raw(&cfg.port),
                    };

                    match target_dev {
                        Ok(d) => {
                            match flash_and_verify(
                                &cfg,
                                d,
                                &tray_handle,
                                autostart_enabled,
                                "Reinstalando o layout na minitela... aguarde alguns segundos.",
                                logger,
                            ) {
                                Ok(mut reconnected) => {
                                    auto_flash_attempted = true;
                                    let effective = compute_effective_brightness(
                                        display_state,
                                        cfg.brightness,
                                        cfg.dim_brightness,
                                    );
                                    if let Err(e) = reconnected
                                        .show_page(1)
                                        .and_then(|_| reconnected.set_brightness(effective))
                                    {
                                        logger.warn(&format!(
                                            "Post-flash restore failed on {}: {}",
                                            reconnected.port_name(),
                                            e
                                        ));
                                        dev = None;
                                    } else {
                                        dev = Some(reconnected);
                                        last_payload = None;
                                        next_metrics_at = Instant::now();
                                    }
                                }
                                Err(e) => {
                                    logger.error(&format!("Manual layout flash failed: {}", e));
                                    tray_handle.notify_balloon(
                                        "R15 Minitela — Erro",
                                        format!("Falha ao reinstalar o layout: {}", e),
                                        true,
                                    );
                                    dev = None;
                                    last_payload = None;
                                    next_connect_at = Instant::now() + RECONNECT_MIN;
                                }
                            }
                        }
                        Err(e) => {
                            logger.error(&format!(
                                "Cannot re-flash layout while device is disconnected: {}",
                                e
                            ));
                            tray_handle.notify_balloon(
                                "R15 Minitela — Erro",
                                format!("Minitela não encontrada para reinstalar layout: {}", e),
                                true,
                            );
                        }
                    }

                    tray_handle.update_status(make_snapshot(
                        dev.as_ref(),
                        last_metrics_summary.as_deref(),
                        &cfg,
                        display_state,
                        autostart_enabled,
                        false,
                    ));
                }
                tray::AppEvent::Tray(tray::TrayCommand::OpenLogsFolder) => {
                    let log_dir = cfg
                        .log_file
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."));
                    if let Err(e) = tray::open_folder_in_explorer(log_dir) {
                        logger.warn(&format!("Failed to open logs folder: {}", e));
                        tray_handle.notify_balloon(
                            "R15 Minitela — Erro",
                            format!("Não foi possível abrir a pasta de logs: {}", e),
                            true,
                        );
                    }
                }
                tray::AppEvent::Tray(tray::TrayCommand::Exit) => {
                    logger.info("Exit requested; shutting down daemon.");
                    should_exit = true;
                    break;
                }
            }
        }

        if should_exit {
            break;
        }

        if dev.is_none() && display_state != DisplayState::Off && Instant::now() >= next_connect_at
        {
            match connect_and_provision(
                &mut cfg,
                display_state,
                &mut auto_flash_attempted,
                &tray_handle,
                autostart_enabled,
                logger,
            ) {
                Ok(connected) => {
                    dev = Some(connected);
                    reconnect_backoff = RECONNECT_MIN;
                    last_payload = None;
                    last_metrics_summary = None;
                    next_metrics_at = Instant::now();
                    tray_handle.update_status(make_snapshot(
                        dev.as_ref(),
                        last_metrics_summary.as_deref(),
                        &cfg,
                        display_state,
                        autostart_enabled,
                        false,
                    ));
                }
                Err(e) => {
                    logger.warn(&format!(
                        "Connection failed ({}); retrying in {}s",
                        e,
                        reconnect_backoff.as_secs()
                    ));
                    tray_handle.update_status(make_snapshot(
                        None,
                        None,
                        &cfg,
                        display_state,
                        autostart_enabled,
                        false,
                    ));
                    next_connect_at = Instant::now() + reconnect_backoff;
                    reconnect_backoff = (reconnect_backoff * 2).min(RECONNECT_MAX);
                }
            }
        }

        let is_active =
            compute_effective_brightness(display_state, cfg.brightness, cfg.dim_brightness) > 0;
        if !is_active {
            continue;
        }

        if let Some(d) = dev.as_mut() {
            if Instant::now() >= next_metrics_at {
                match collector.collect() {
                    Ok(m) => {
                        let payload = m.to_payload();
                        match d.sync_page1(&payload, last_payload.as_ref()) {
                            Ok(()) => {
                                let summary =
                                    format!("CPU {}% | RAM {}%", m.cpu_percent, m.ram_percent);
                                last_metrics_summary = Some(summary);
                                last_payload = Some(payload);
                                next_metrics_at =
                                    Instant::now() + Duration::from_millis(cfg.interval_ms);
                                tray_handle.update_status(make_snapshot(
                                    dev.as_ref(),
                                    last_metrics_summary.as_deref(),
                                    &cfg,
                                    display_state,
                                    autostart_enabled,
                                    false,
                                ));
                            }
                            Err(e) => {
                                logger.warn(&format!(
                                    "Serial sync failed on {} ({}); dropping device",
                                    d.port_name(),
                                    e
                                ));
                                dev = None;
                                last_payload = None;
                                last_metrics_summary = None;
                                next_connect_at = Instant::now();
                                tray_handle.update_status(make_snapshot(
                                    None,
                                    None,
                                    &cfg,
                                    display_state,
                                    autostart_enabled,
                                    false,
                                ));
                            }
                        }
                    }
                    Err(e) => {
                        logger.warn(&format!("Metrics collection failed: {}", e));
                        next_metrics_at = Instant::now() + Duration::from_millis(cfg.interval_ms);
                    }
                }
            }
        }
    }

    tray_handle.stop();
    logger.info("r15-minitela stopped cleanly.");
    Ok(())
}

#[cfg(not(windows))]
fn run_daemon(_cfg: config::AppConfig, _logger: &mut Logger) -> Result<(), String> {
    Err("r15-minitela is only supported on Windows".to_string())
}

fn main() {
    let mut base = config::AppConfig::default();
    match config::load_ini(&base.config_file) {
        Ok(persisted) => base.apply_persisted(&persisted),
        Err(e) => eprintln!("Warning: {}", e),
    }

    let action = match config::parse_args_with_base(std::env::args().skip(1), base) {
        Ok(action) => action,
        Err(e) => {
            eprintln!("Error: {}\n\n{}", e, config::usage_text());
            std::process::exit(2);
        }
    };

    let cfg = match action {
        config::CliAction::Help => {
            println!("{}", config::usage_text());
            return;
        }
        config::CliAction::Run(cfg) => cfg,
    };

    let mut logger = Logger::new(cfg.log_file.clone(), cfg.console);

    let result = if cfg.force_flash {
        run_flash_layout(&cfg, &mut logger)
    } else if cfg.once {
        run_once(&cfg, &mut logger)
    } else {
        run_daemon(cfg, &mut logger)
    };

    if let Err(e) = result {
        logger.error(&e);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apply_power_event_transitions() {
        assert_eq!(
            apply_power_event(DisplayState::On, DisplayPowerEvent::Off, 20),
            (DisplayState::Off, PowerTransition::TurnOff)
        );
        assert_eq!(
            apply_power_event(DisplayState::Off, DisplayPowerEvent::Off, 20),
            (DisplayState::Off, PowerTransition::NoChange)
        );
        assert_eq!(
            apply_power_event(DisplayState::Off, DisplayPowerEvent::On, 20),
            (
                DisplayState::On,
                PowerTransition::WakeRestore { delay_ms: 0 }
            )
        );
        assert_eq!(
            apply_power_event(DisplayState::On, DisplayPowerEvent::On, 20),
            (DisplayState::On, PowerTransition::NoChange)
        );
        assert_eq!(
            apply_power_event(DisplayState::On, DisplayPowerEvent::Dimmed, 20),
            (
                DisplayState::Dimmed,
                PowerTransition::SetDimmed {
                    pause_metrics: false
                }
            )
        );
        assert_eq!(
            apply_power_event(DisplayState::On, DisplayPowerEvent::Dimmed, 0),
            (
                DisplayState::Dimmed,
                PowerTransition::SetDimmed {
                    pause_metrics: true
                }
            )
        );
        assert_eq!(
            apply_power_event(DisplayState::On, DisplayPowerEvent::Suspend, 20),
            (DisplayState::Off, PowerTransition::TurnOff)
        );
        assert_eq!(
            apply_power_event(DisplayState::Off, DisplayPowerEvent::Resume, 20),
            (
                DisplayState::On,
                PowerTransition::WakeRestore {
                    delay_ms: RESUME_USB_DELAY_MS
                }
            )
        );
        assert_eq!(
            apply_power_event(DisplayState::On, DisplayPowerEvent::Resume, 20),
            (
                DisplayState::On,
                PowerTransition::WakeRestore {
                    delay_ms: RESUME_USB_DELAY_MS
                }
            )
        );
    }

    #[test]
    fn test_compute_effective_brightness() {
        assert_eq!(compute_effective_brightness(DisplayState::Off, 100, 20), 0);
        assert_eq!(compute_effective_brightness(DisplayState::Off, 50, 20), 0);
        assert_eq!(
            compute_effective_brightness(DisplayState::Dimmed, 100, 20),
            20
        );
        assert_eq!(
            compute_effective_brightness(DisplayState::Dimmed, 10, 20),
            10
        );
        assert_eq!(compute_effective_brightness(DisplayState::Dimmed, 0, 20), 0);
        assert_eq!(compute_effective_brightness(DisplayState::On, 75, 20), 75);
        assert_eq!(compute_effective_brightness(DisplayState::On, 0, 20), 0);
    }

    #[test]
    fn test_toggle_brightness() {
        assert_eq!(toggle_brightness(75, 100), (0, 75));
        assert_eq!(toggle_brightness(0, 75), (75, 75));
        assert_eq!(toggle_brightness(0, 0), (100, 100));
        assert_eq!(toggle_brightness(100, 100), (0, 100));
    }
}
