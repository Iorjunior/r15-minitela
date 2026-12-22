//! Native Win32 Registry autostart management (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).

use std::path::Path;

pub const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
pub const AUTOSTART_VALUE_NAME: &str = "R15Minitela";

/// Formats an executable path into a quoted command string safe for Windows `Run` registry values.
pub fn format_run_command(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.display())
}

#[cfg(windows)]
mod win_autostart {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SAM_FLAGS, REG_SZ,
    };

    use super::{format_run_command, AUTOSTART_VALUE_NAME, RUN_SUBKEY};

    struct RegKeyGuard(HKEY);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_run_key(sam: REG_SAM_FLAGS) -> Result<Option<RegKeyGuard>, String> {
        let subkey = to_wide_nul(RUN_SUBKEY);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, sam, &mut hkey) };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(format!(
                "RegOpenKeyExW failed for HKCU\\{}: error {}",
                RUN_SUBKEY, status
            ));
        }
        Ok(Some(RegKeyGuard(hkey)))
    }

    pub fn is_enabled() -> Result<bool, String> {
        let Some(key) = open_run_key(KEY_QUERY_VALUE)? else {
            return Ok(false);
        };
        let value_name = to_wide_nul(AUTOSTART_VALUE_NAME);
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        match status {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            _ => Err(format!(
                "RegQueryValueExW failed for {}: error {}",
                AUTOSTART_VALUE_NAME, status
            )),
        }
    }

    pub fn enable_for_current_exe() -> Result<(), String> {
        let exe_path =
            std::env::current_exe().map_err(|e| format!("Failed to resolve current_exe: {}", e))?;
        let command = format_run_command(&exe_path);
        let wide_cmd = to_wide_nul(&command);
        let byte_len = u32::try_from(wide_cmd.len() * std::mem::size_of::<u16>())
            .map_err(|_| "Autostart command exceeds registry size limit".to_string())?;

        let key = open_run_key(KEY_SET_VALUE)?
            .ok_or_else(|| format!("Registry key HKCU\\{} not found", RUN_SUBKEY))?;
        let value_name = to_wide_nul(AUTOSTART_VALUE_NAME);
        let status = unsafe {
            RegSetValueExW(
                key.0,
                value_name.as_ptr(),
                0,
                REG_SZ,
                wide_cmd.as_ptr() as *const u8,
                byte_len,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "RegSetValueExW failed for {}: error {}",
                AUTOSTART_VALUE_NAME, status
            ));
        }
        Ok(())
    }

    pub fn disable() -> Result<(), String> {
        let Some(key) = open_run_key(KEY_SET_VALUE)? else {
            return Ok(());
        };
        let value_name = to_wide_nul(AUTOSTART_VALUE_NAME);
        let status = unsafe { RegDeleteValueW(key.0, value_name.as_ptr()) };
        match status {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            _ => Err(format!(
                "RegDeleteValueW failed for {}: error {}",
                AUTOSTART_VALUE_NAME, status
            )),
        }
    }
}

pub fn is_enabled() -> Result<bool, String> {
    #[cfg(windows)]
    {
        win_autostart::is_enabled()
    }
    #[cfg(not(windows))]
    {
        Err("Autostart is only supported on Windows".into())
    }
}

pub fn enable_for_current_exe() -> Result<(), String> {
    #[cfg(windows)]
    {
        win_autostart::enable_for_current_exe()
    }
    #[cfg(not(windows))]
    {
        Err("Autostart is only supported on Windows".into())
    }
}

pub fn disable() -> Result<(), String> {
    #[cfg(windows)]
    {
        win_autostart::disable()
    }
    #[cfg(not(windows))]
    {
        Err("Autostart is only supported on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_format_run_command_without_spaces() {
        let path = PathBuf::from(r"C:\Apps\r15-minitela\r15-minitela.exe");
        assert_eq!(
            format_run_command(&path),
            r#""C:\Apps\r15-minitela\r15-minitela.exe""#
        );
    }

    #[test]
    fn test_format_run_command_with_spaces() {
        let path = PathBuf::from(r"C:\Users\Test User\AppData\Local\r15 minitela\r15-minitela.exe");
        assert_eq!(
            format_run_command(&path),
            r#""C:\Users\Test User\AppData\Local\r15 minitela\r15-minitela.exe""#
        );
    }
}
