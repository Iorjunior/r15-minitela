//! Unified native Win32 System Tray + Power Monitor host window.

use crate::power::DisplayPowerEvent;

pub const HOST_WINDOW_CLASS: &str = "r15_minitela_host";

pub const ID_BRIGHTNESS_100: u16 = 1001;
pub const ID_BRIGHTNESS_75: u16 = 1002;
pub const ID_BRIGHTNESS_50: u16 = 1003;
pub const ID_BRIGHTNESS_25: u16 = 1004;
pub const ID_BRIGHTNESS_0: u16 = 1005;
pub const ID_TOGGLE_AUTOSTART: u16 = 1010;
pub const ID_REFLASH_LAYOUT: u16 = 1011;
pub const ID_OPEN_LOGS: u16 = 1012;
pub const ID_EXIT: u16 = 1099;

/// User-triggered actions dispatched from the system tray popup menu or dedicated hardware hotkey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    SetBrightness(u32),
    ToggleScreen,
    ToggleAutostart,
    ReflashLayout,
    OpenLogsFolder,
    Exit,
}

/// Unified event stream forwarded from the hidden Win32 host window to the daemon worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEvent {
    Power(DisplayPowerEvent),
    Tray(TrayCommand),
}

/// Latest status snapshot rendered in the tray tooltip and context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayStatusSnapshot {
    pub status_line: String,
    pub tooltip: String,
    pub brightness: u32,
    pub autostart_enabled: bool,
    pub is_flashing: bool,
}

/// Copies `text` as UTF-16 into `dest`, filling up to `N - 1` code units without splitting
/// surrogate pairs and zeroing all remaining slots so `dest` is always NUL-terminated.
pub fn copy_utf16_truncated<const N: usize>(dest: &mut [u16; N], text: &str) {
    dest.fill(0);
    if N <= 1 {
        return;
    }

    let mut pos = 0;
    let mut buf = [0u16; 2];
    for ch in text.chars() {
        let units = ch.encode_utf16(&mut buf);
        if pos + units.len() >= N {
            break;
        }
        dest[pos..pos + units.len()].copy_from_slice(units);
        pos += units.len();
    }
}

/// Maps a Win32 menu item command ID into a [`TrayCommand`].
pub fn menu_id_to_command(cmd_id: u16) -> Option<TrayCommand> {
    match cmd_id {
        ID_BRIGHTNESS_100 => Some(TrayCommand::SetBrightness(100)),
        ID_BRIGHTNESS_75 => Some(TrayCommand::SetBrightness(75)),
        ID_BRIGHTNESS_50 => Some(TrayCommand::SetBrightness(50)),
        ID_BRIGHTNESS_25 => Some(TrayCommand::SetBrightness(25)),
        ID_BRIGHTNESS_0 => Some(TrayCommand::SetBrightness(0)),
        ID_TOGGLE_AUTOSTART => Some(TrayCommand::ToggleAutostart),
        ID_REFLASH_LAYOUT => Some(TrayCommand::ReflashLayout),
        ID_OPEN_LOGS => Some(TrayCommand::OpenLogsFolder),
        ID_EXIT => Some(TrayCommand::Exit),
        _ => None,
    }
}

#[cfg(windows)]
mod win_tray {
    use std::collections::VecDeque;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Power::{
        RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
    };
    use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_NOREPEAT, VK_F16,
    };
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR,
        NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
        DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, LoadIconW,
        LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
        SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu, TranslateMessage, UnregisterClassW,
        DEVICE_NOTIFY_WINDOW_HANDLE, GWLP_USERDATA, HICON, HMENU, IDI_APPLICATION, IMAGE_ICON,
        LR_DEFAULTSIZE, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG,
        SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP, WM_CLOSE,
        WM_COMMAND, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_NULL, WM_POWERBROADCAST, WM_RBUTTONUP,
        WNDCLASSW, WS_OVERLAPPED,
    };

    use super::{
        copy_utf16_truncated, menu_id_to_command, AppEvent, TrayCommand, TrayStatusSnapshot,
        HOST_WINDOW_CLASS, ID_BRIGHTNESS_0, ID_BRIGHTNESS_100, ID_BRIGHTNESS_25, ID_BRIGHTNESS_50,
        ID_BRIGHTNESS_75, ID_EXIT, ID_OPEN_LOGS, ID_REFLASH_LAYOUT, ID_TOGGLE_AUTOSTART,
    };

    const TRAY_ICON_UID: u32 = 1;
    const HOTKEY_MINITELA_ID: i32 = 1;
    const HOTKEY_DEBOUNCE: Duration = Duration::from_millis(250);
    const WM_TRAYICON: u32 = WM_APP + 1;
    const WM_APP_UPDATE_TRAY: u32 = WM_APP + 2;
    const WM_APP_NOTIFY: u32 = WM_APP + 3;

    struct BalloonNotification {
        title: String,
        body: String,
        is_error: bool,
    }

    struct TraySharedState {
        snapshot: TrayStatusSnapshot,
        pending_balloons: VecDeque<BalloonNotification>,
    }

    struct WndContext {
        tx: mpsc::Sender<AppEvent>,
        shared: Arc<Mutex<TraySharedState>>,
        hicon: HICON,
        owns_icon: bool,
        tray_added: bool,
        hotkey_registered: bool,
        last_hotkey_at: Option<Instant>,
        taskbar_created_msg: u32,
    }

    /// RAII handle for the dedicated Win32 tray and power-monitor host thread.
    pub struct TrayHandle {
        hwnd: AtomicUsize,
        shared: Arc<Mutex<TraySharedState>>,
        thread: Option<JoinHandle<()>>,
    }

    impl TrayHandle {
        /// Updates the shared tray snapshot; posts a tooltip refresh only when `tooltip` changes.
        pub fn update_status(&self, snapshot: TrayStatusSnapshot) {
            let tooltip_changed = match self.shared.lock() {
                Ok(mut guard) => {
                    let changed = guard.snapshot.tooltip != snapshot.tooltip;
                    guard.snapshot = snapshot;
                    changed
                }
                Err(poisoned) => {
                    let mut guard = poisoned.into_inner();
                    let changed = guard.snapshot.tooltip != snapshot.tooltip;
                    guard.snapshot = snapshot;
                    changed
                }
            };

            if tooltip_changed {
                let hwnd = self.hwnd.load(Ordering::SeqCst);
                if hwnd != 0 {
                    unsafe {
                        PostMessageW(hwnd as HWND, WM_APP_UPDATE_TRAY, 0, 0);
                    }
                }
            }
        }

        /// Enqueues a Windows tray balloon notification to be displayed by the UI thread.
        pub fn notify_balloon(
            &self,
            title: impl Into<String>,
            body: impl Into<String>,
            is_error: bool,
        ) {
            let notification = BalloonNotification {
                title: title.into(),
                body: body.into(),
                is_error,
            };
            match self.shared.lock() {
                Ok(mut guard) => guard.pending_balloons.push_back(notification),
                Err(poisoned) => poisoned
                    .into_inner()
                    .pending_balloons
                    .push_back(notification),
            }

            let hwnd = self.hwnd.load(Ordering::SeqCst);
            if hwnd != 0 {
                unsafe {
                    PostMessageW(hwnd as HWND, WM_APP_NOTIFY, 0, 0);
                }
            }
        }

        /// Closes the hidden host window cleanly and joins the UI thread (idempotent).
        pub fn stop(&mut self) {
            let hwnd = self.hwnd.swap(0, Ordering::SeqCst);
            if hwnd != 0 {
                unsafe {
                    if PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0) == 0 {
                        let err = GetLastError();
                        eprintln!("[Tray] PostMessageW(WM_CLOSE) failed with error {}", err);
                    }
                }
            }
            if let Some(handle) = self.thread.take() {
                if let Err(err) = handle.join() {
                    eprintln!("[Tray] UI thread panicked during shutdown: {:?}", err);
                }
            }
        }
    }

    impl Drop for TrayHandle {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn to_wide_nul(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_UID;
        nid
    }

    unsafe fn add_tray_icon(hwnd: HWND, hicon: HICON, tooltip: &str) -> bool {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = hicon;
        let mut tip = [0u16; 128];
        copy_utf16_truncated(&mut tip, tooltip);
        nid.szTip = tip;
        Shell_NotifyIconW(NIM_ADD, &nid) != 0
    }

    unsafe fn update_tray_tooltip(hwnd: HWND, tooltip: &str) {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_TIP;
        let mut tip = [0u16; 128];
        copy_utf16_truncated(&mut tip, tooltip);
        nid.szTip = tip;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }

    unsafe fn send_balloon(hwnd: HWND, notif: &BalloonNotification) {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = if notif.is_error {
            NIIF_ERROR
        } else {
            NIIF_INFO
        };
        let mut title = [0u16; 64];
        copy_utf16_truncated(&mut title, &notif.title);
        nid.szInfoTitle = title;
        let mut body = [0u16; 256];
        copy_utf16_truncated(&mut body, &notif.body);
        nid.szInfo = body;
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }

    unsafe fn remove_tray_icon(hwnd: HWND) {
        let nid = base_nid(hwnd);
        Shell_NotifyIconW(NIM_DELETE, &nid);
    }

    fn current_snapshot(shared: &Arc<Mutex<TraySharedState>>) -> TrayStatusSnapshot {
        match shared.lock() {
            Ok(guard) => guard.snapshot.clone(),
            Err(poisoned) => poisoned.into_inner().snapshot.clone(),
        }
    }

    unsafe fn show_context_menu(hwnd: HWND, snapshot: &TrayStatusSnapshot) {
        let menu: HMENU = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let brightness_menu: HMENU = CreatePopupMenu();
        if brightness_menu.is_null() {
            DestroyMenu(menu);
            return;
        }

        let brightness_options = [
            (100u32, ID_BRIGHTNESS_100, "100%"),
            (75, ID_BRIGHTNESS_75, "75%"),
            (50, ID_BRIGHTNESS_50, "50%"),
            (25, ID_BRIGHTNESS_25, "25%"),
            (0, ID_BRIGHTNESS_0, "Desligar (0%)"),
        ];
        for (level, id, label) in brightness_options {
            let flags = MF_STRING
                | if snapshot.brightness == level {
                    MF_CHECKED
                } else {
                    0
                };
            let wide = to_wide_nul(label);
            AppendMenuW(brightness_menu, flags, id as usize, wide.as_ptr());
        }

        let status_label = to_wide_nul(&format!("Status: {}", snapshot.status_line));
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, status_label.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

        let brilho_label = to_wide_nul("Brilho");
        if AppendMenuW(
            menu,
            MF_POPUP,
            brightness_menu as usize,
            brilho_label.as_ptr(),
        ) == 0
        {
            DestroyMenu(brightness_menu);
        }

        let autostart_flags = MF_STRING
            | if snapshot.autostart_enabled {
                MF_CHECKED
            } else {
                0
            };
        let autostart_label = to_wide_nul("Iniciar com o Windows");
        AppendMenuW(
            menu,
            autostart_flags,
            ID_TOGGLE_AUTOSTART as usize,
            autostart_label.as_ptr(),
        );

        let reflash_flags = MF_STRING | if snapshot.is_flashing { MF_GRAYED } else { 0 };
        let reflash_label = to_wide_nul("Reinstalar layout na telinha");
        AppendMenuW(
            menu,
            reflash_flags,
            ID_REFLASH_LAYOUT as usize,
            reflash_label.as_ptr(),
        );

        let logs_label = to_wide_nul("Abrir pasta de logs");
        AppendMenuW(menu, MF_STRING, ID_OPEN_LOGS as usize, logs_label.as_ptr());

        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

        let exit_label = to_wide_nul("Sair");
        AppendMenuW(menu, MF_STRING, ID_EXIT as usize, exit_label.as_ptr());

        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WndContext;

        match msg {
            WM_POWERBROADCAST => {
                if !ctx_ptr.is_null() {
                    if let Some(ev) = crate::power::decode_power_broadcast(wparam, lparam) {
                        let _ = (*ctx_ptr).tx.send(AppEvent::Power(ev));
                    }
                }
                1
            }
            WM_TRAYICON => {
                let mouse_msg = lparam as u32;
                if !ctx_ptr.is_null() && (mouse_msg == WM_RBUTTONUP || mouse_msg == WM_LBUTTONUP) {
                    let snapshot = current_snapshot(&(*ctx_ptr).shared);
                    show_context_menu(hwnd, &snapshot);
                }
                0
            }
            WM_COMMAND => {
                if !ctx_ptr.is_null() {
                    let id = (wparam & 0xFFFF) as u16;
                    if let Some(cmd) = menu_id_to_command(id) {
                        let _ = (*ctx_ptr).tx.send(AppEvent::Tray(cmd));
                    }
                }
                0
            }
            WM_HOTKEY => {
                if !ctx_ptr.is_null() && wparam == HOTKEY_MINITELA_ID as usize {
                    let now = Instant::now();
                    let debounced = (*ctx_ptr)
                        .last_hotkey_at
                        .is_some_and(|last| now.saturating_duration_since(last) < HOTKEY_DEBOUNCE);
                    if !debounced {
                        (*ctx_ptr).last_hotkey_at = Some(now);
                        let _ = (*ctx_ptr)
                            .tx
                            .send(AppEvent::Tray(TrayCommand::ToggleScreen));
                    }
                }
                0
            }
            WM_APP_UPDATE_TRAY => {
                if !ctx_ptr.is_null() {
                    let snapshot = current_snapshot(&(*ctx_ptr).shared);
                    update_tray_tooltip(hwnd, &snapshot.tooltip);
                }
                0
            }
            WM_APP_NOTIFY => {
                if !ctx_ptr.is_null() {
                    let balloons: Vec<BalloonNotification> = match (*ctx_ptr).shared.lock() {
                        Ok(mut guard) => guard.pending_balloons.drain(..).collect(),
                        Err(poisoned) => poisoned.into_inner().pending_balloons.drain(..).collect(),
                    };
                    for notif in &balloons {
                        send_balloon(hwnd, notif);
                    }
                }
                0
            }
            WM_CLOSE => {
                if !ctx_ptr.is_null() {
                    let _ = (*ctx_ptr).tx.send(AppEvent::Tray(TrayCommand::Exit));
                }
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                if !ctx_ptr.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let ctx = Box::from_raw(ctx_ptr);
                    if ctx.hotkey_registered {
                        UnregisterHotKey(hwnd, HOTKEY_MINITELA_ID);
                    }
                    if ctx.tray_added {
                        remove_tray_icon(hwnd);
                    }
                    if ctx.owns_icon && !ctx.hicon.is_null() {
                        DestroyIcon(ctx.hicon);
                    }
                }
                PostQuitMessage(0);
                0
            }
            _ => {
                if !ctx_ptr.is_null()
                    && (*ctx_ptr).taskbar_created_msg != 0
                    && msg == (*ctx_ptr).taskbar_created_msg
                {
                    let snapshot = current_snapshot(&(*ctx_ptr).shared);
                    (*ctx_ptr).tray_added =
                        add_tray_icon(hwnd, (*ctx_ptr).hicon, &snapshot.tooltip);
                    return 0;
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }

    pub(super) fn start_tray_host_with_class(
        class_name: &str,
        tx: mpsc::Sender<AppEvent>,
        initial: TrayStatusSnapshot,
    ) -> Result<TrayHandle, String> {
        let shared = Arc::new(Mutex::new(TraySharedState {
            snapshot: initial.clone(),
            pending_balloons: VecDeque::new(),
        }));
        let thread_shared = Arc::clone(&shared);
        let class_owned = class_name.to_string();
        let (startup_tx, startup_rx) = mpsc::channel::<Result<usize, String>>();

        let thread = std::thread::Builder::new()
            .name("r15-minitela-tray".to_string())
            .spawn(move || unsafe {
                let class_wide = to_wide_nul(&class_owned);
                let title_wide = to_wide_nul("R15 Minitela");
                let h_inst = GetModuleHandleW(std::ptr::null());

                let wc = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(wnd_proc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: h_inst,
                    hIcon: std::ptr::null_mut(),
                    hCursor: std::ptr::null_mut(),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: class_wide.as_ptr(),
                };

                if RegisterClassW(&wc) == 0 {
                    let err = GetLastError();
                    let _ =
                        startup_tx.send(Err(format!("RegisterClassW failed with error {}", err)));
                    return;
                }

                // Hidden top-level window receives both WM_POWERBROADCAST and tray messages.
                let hwnd = CreateWindowExW(
                    0,
                    class_wide.as_ptr(),
                    title_wide.as_ptr(),
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    h_inst,
                    std::ptr::null(),
                );

                if hwnd.is_null() {
                    let err = GetLastError();
                    UnregisterClassW(class_wide.as_ptr(), h_inst);
                    let _ =
                        startup_tx.send(Err(format!("CreateWindowExW failed with error {}", err)));
                    return;
                }

                let loaded = LoadImageW(
                    h_inst,
                    std::ptr::without_provenance::<u16>(1),
                    IMAGE_ICON,
                    0,
                    0,
                    LR_DEFAULTSIZE,
                );
                let (hicon, owns_icon) = if !loaded.is_null() {
                    (loaded as HICON, true)
                } else {
                    (LoadIconW(std::ptr::null_mut(), IDI_APPLICATION), false)
                };

                let taskbar_msg_name = to_wide_nul("TaskbarCreated");
                let taskbar_created_msg = RegisterWindowMessageW(taskbar_msg_name.as_ptr());

                let ctx_ptr = Box::into_raw(Box::new(WndContext {
                    tx,
                    shared: thread_shared,
                    hicon,
                    owns_icon,
                    tray_added: false,
                    hotkey_registered: false,
                    last_hotkey_at: None,
                    taskbar_created_msg,
                }));
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

                let notify_handle = RegisterPowerSettingNotification(
                    hwnd,
                    &GUID_CONSOLE_DISPLAY_STATE,
                    DEVICE_NOTIFY_WINDOW_HANDLE,
                );
                if notify_handle == 0 {
                    let err = GetLastError();
                    DestroyWindow(hwnd);
                    UnregisterClassW(class_wide.as_ptr(), h_inst);
                    let _ = startup_tx.send(Err(format!(
                        "RegisterPowerSettingNotification failed with error {}",
                        err
                    )));
                    return;
                }

                // Register dedicated physical MiniTela key (VK_F16 = 0x7F); non-fatal if already
                // claimed by another process so the tray app still starts normally.
                if RegisterHotKey(hwnd, HOTKEY_MINITELA_ID, MOD_NOREPEAT, VK_F16 as u32) != 0 {
                    (*ctx_ptr).hotkey_registered = true;
                } else {
                    let err = GetLastError();
                    eprintln!(
                        "[Tray] RegisterHotKey(VK_F16) returned error {} (key may be claimed by another app)",
                        err
                    );
                }

                (*ctx_ptr).tray_added = add_tray_icon(hwnd, hicon, &initial.tooltip);

                if startup_tx.send(Ok(hwnd as usize)).is_err() {
                    UnregisterPowerSettingNotification(notify_handle);
                    DestroyWindow(hwnd);
                    UnregisterClassW(class_wide.as_ptr(), h_inst);
                    return;
                }

                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if UnregisterPowerSettingNotification(notify_handle) == 0 {
                    let err = GetLastError();
                    eprintln!(
                        "[Tray] UnregisterPowerSettingNotification failed with error {}",
                        err
                    );
                }
                if UnregisterClassW(class_wide.as_ptr(), h_inst) == 0 {
                    let err = GetLastError();
                    eprintln!("[Tray] UnregisterClassW failed with error {}", err);
                }
            })
            .map_err(|err| format!("Failed to spawn tray thread: {}", err))?;

        match startup_rx.recv() {
            Ok(Ok(hwnd)) => Ok(TrayHandle {
                hwnd: AtomicUsize::new(hwnd),
                shared,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(err) => {
                let _ = thread.join();
                Err(format!(
                    "Tray UI thread exited before completing initialization: {}",
                    err
                ))
            }
        }
    }

    pub fn start_tray_host(
        tx: mpsc::Sender<AppEvent>,
        initial: TrayStatusSnapshot,
    ) -> Result<TrayHandle, String> {
        start_tray_host_with_class(HOST_WINDOW_CLASS, tx, initial)
    }

    /// Ensures `dir` exists and opens it in Windows Explorer.
    pub fn open_folder_in_explorer(dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create directory {}: {}", dir.display(), e))?;

        let wide_op = to_wide_nul("open");
        let wide_dir = to_wide_nul(&dir.to_string_lossy());
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                wide_op.as_ptr(),
                wide_dir.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        } as isize;

        if rc <= 32 {
            return Err(format!("ShellExecuteW failed with code {}", rc));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn start_tray_host_for_test(
        class_name: &str,
        tx: mpsc::Sender<AppEvent>,
        initial: TrayStatusSnapshot,
    ) -> Result<TrayHandle, String> {
        start_tray_host_with_class(class_name, tx, initial)
    }
}

#[cfg(windows)]
pub use win_tray::{open_folder_in_explorer, start_tray_host, TrayHandle};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_copy_utf16_truncated_ascii_and_surrogates() {
        let mut exact = [0xFFFFu16; 6];
        copy_utf16_truncated(&mut exact, "hello");
        assert_eq!(
            exact,
            [
                b'h' as u16,
                b'e' as u16,
                b'l' as u16,
                b'l' as u16,
                b'o' as u16,
                0
            ]
        );

        let mut truncated = [0xFFFFu16; 5];
        copy_utf16_truncated(&mut truncated, "abcdef");
        assert_eq!(
            truncated,
            [b'a' as u16, b'b' as u16, b'c' as u16, b'd' as u16, 0]
        );

        // '🚀' encodes to a 2-unit UTF-16 surrogate pair; buffer of 4 can only hold "ab" + NUL.
        let mut surrogate_buf = [0xFFFFu16; 4];
        copy_utf16_truncated(&mut surrogate_buf, "ab🚀z");
        assert_eq!(surrogate_buf, [b'a' as u16, b'b' as u16, 0, 0]);

        // Buffer of 5 fits "ab" + 2-unit surrogate pair + NUL.
        let mut surrogate_fit = [0xFFFFu16; 5];
        copy_utf16_truncated(&mut surrogate_fit, "ab🚀z");
        assert_eq!(surrogate_fit, [b'a' as u16, b'b' as u16, 0xD83D, 0xDE80, 0]);
    }

    #[test]
    fn test_menu_id_to_command() {
        assert_eq!(
            menu_id_to_command(ID_BRIGHTNESS_100),
            Some(TrayCommand::SetBrightness(100))
        );
        assert_eq!(
            menu_id_to_command(ID_BRIGHTNESS_75),
            Some(TrayCommand::SetBrightness(75))
        );
        assert_eq!(
            menu_id_to_command(ID_BRIGHTNESS_50),
            Some(TrayCommand::SetBrightness(50))
        );
        assert_eq!(
            menu_id_to_command(ID_BRIGHTNESS_25),
            Some(TrayCommand::SetBrightness(25))
        );
        assert_eq!(
            menu_id_to_command(ID_BRIGHTNESS_0),
            Some(TrayCommand::SetBrightness(0))
        );
        assert_eq!(
            menu_id_to_command(ID_TOGGLE_AUTOSTART),
            Some(TrayCommand::ToggleAutostart)
        );
        assert_eq!(
            menu_id_to_command(ID_REFLASH_LAYOUT),
            Some(TrayCommand::ReflashLayout)
        );
        assert_eq!(
            menu_id_to_command(ID_OPEN_LOGS),
            Some(TrayCommand::OpenLogsFolder)
        );
        assert_eq!(menu_id_to_command(ID_EXIT), Some(TrayCommand::Exit));
        assert_eq!(menu_id_to_command(0), None);
        assert_eq!(menu_id_to_command(9999), None);
    }

    #[cfg(windows)]
    #[test]
    fn test_tray_host_lifecycle() {
        use std::sync::mpsc;

        let (tx, _rx) = mpsc::channel();
        let initial = TrayStatusSnapshot {
            status_line: "Desconectado".to_string(),
            tooltip: "R15 Minitela — Teste".to_string(),
            brightness: 100,
            autostart_enabled: false,
            is_flashing: false,
        };

        let mut handle =
            win_tray::start_tray_host_for_test("r15_minitela_tray_test_1", tx, initial.clone())
                .expect("tray host should start cleanly on Windows");

        handle.update_status(TrayStatusSnapshot {
            status_line: "Conectado (COM3)".to_string(),
            tooltip: "R15 Minitela — Conectado (COM3)".to_string(),
            ..initial
        });

        handle.stop();
        handle.stop();
    }
}
