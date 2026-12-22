//! Native Windows system metrics collector (CPU, RAM, Network, Storage).
//! Lightweight Win32 API implementation with zero external overhead.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page1Metrics {
    pub cpu_percent: u32,
    pub ram_percent: u32,
    pub net_percent: u32,
    pub disk_percent: u32,
    pub net_bytes_per_sec: u64,
    pub net_label: String,
}

impl Page1Metrics {
    pub fn to_payload(&self) -> crate::device::Page1Payload {
        crate::device::Page1Payload {
            cpu_bar: self.cpu_percent,
            ram_bar: self.ram_percent,
            net_bar: self.net_percent,
            disk_bar: self.disk_percent,
            cpu_text: format!("{}%", self.cpu_percent),
            ram_text: format!("{}%", self.ram_percent),
            net_text: self.net_label.clone(),
            disk_text: format!("{}%", self.disk_percent),
        }
    }
}

pub fn format_net_rate(bytes_per_sec: u64) -> String {
    if bytes_per_sec == 0 {
        return "0K".to_string();
    }
    if bytes_per_sec < 1024 {
        return format!("{}B", bytes_per_sec);
    }
    if bytes_per_sec < 1_048_576 {
        let kb = bytes_per_sec as f64 / 1024.0;
        if kb < 10.0 {
            return format!("{:.1}K", kb);
        }
        return format!("{:.0}K", kb);
    }
    if bytes_per_sec < 1_073_741_824 {
        let mb = bytes_per_sec as f64 / 1_048_576.0;
        if mb < 100.0 {
            return format!("{:.1}M", mb);
        }
        return format!("{:.0}M", mb);
    }
    format!("{:.1}G", bytes_per_sec as f64 / 1_073_741_824.0)
}

pub fn net_rate_to_percent(bytes_per_sec: u64) -> u32 {
    if bytes_per_sec == 0 {
        return 0;
    }
    let kb_s = bytes_per_sec as f64 / 1024.0;
    // Log10 scale spanning 0..100 MB/s (102,400 KB/s) so both idle KBs and heavy MB/s show movement.
    let max_log = (1.0_f64 + 102_400.0).log10();
    let pct = ((1.0 + kb_s).log10() / max_log * 100.0).round() as u32;
    pct.clamp(1, 100)
}

#[cfg(windows)]
pub mod win_metrics {
    use std::ffi::c_void;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{GetLastError, FILETIME, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        FreeMibTable, GetIfTable2, MIB_IF_TABLE2,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetSystemTimes;

    pub use super::{format_net_rate, net_rate_to_percent, Page1Metrics};

    fn filetime_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    struct CpuTimes {
        idle: u64,
        kernel: u64,
        user: u64,
    }

    struct MibTableGuard(*mut MIB_IF_TABLE2);

    impl Drop for MibTableGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    FreeMibTable(self.0 as *const c_void);
                }
            }
        }
    }

    pub struct MetricsCollector {
        disk_path: String,
        prev_cpu: Option<CpuTimes>,
        prev_net: Option<(u64, Instant)>,
    }

    impl MetricsCollector {
        pub fn new(disk_path: impl Into<String>) -> Self {
            Self {
                disk_path: disk_path.into(),
                prev_cpu: None,
                prev_net: None,
            }
        }

        pub fn collect(&mut self) -> Result<Page1Metrics, String> {
            let cpu_percent = self.collect_cpu()?;
            let ram_percent = Self::collect_ram()?;
            let disk_percent = self.collect_disk()?;
            let net_bytes_per_sec = self.collect_net()?;

            Ok(Page1Metrics {
                cpu_percent,
                ram_percent,
                net_percent: net_rate_to_percent(net_bytes_per_sec),
                disk_percent,
                net_bytes_per_sec,
                net_label: format_net_rate(net_bytes_per_sec),
            })
        }

        fn collect_cpu(&mut self) -> Result<u32, String> {
            unsafe {
                let mut idle = std::mem::zeroed();
                let mut kernel = std::mem::zeroed();
                let mut user = std::mem::zeroed();

                if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0 {
                    return Err(format!("GetSystemTimes failed: {}", GetLastError()));
                }

                let cur_idle = filetime_to_u64(idle);
                let cur_kernel = filetime_to_u64(kernel);
                let cur_user = filetime_to_u64(user);

                let cpu_pct = match &self.prev_cpu {
                    Some(prev) => {
                        let sys_time = cur_kernel
                            .saturating_sub(prev.kernel)
                            .saturating_add(cur_user.saturating_sub(prev.user));
                        let idle_time = cur_idle.saturating_sub(prev.idle);
                        if sys_time > 0 {
                            let used_time = sys_time.saturating_sub(idle_time);
                            ((used_time * 100) / sys_time).min(100) as u32
                        } else {
                            0
                        }
                    }
                    None => 0,
                };

                self.prev_cpu = Some(CpuTimes {
                    idle: cur_idle,
                    kernel: cur_kernel,
                    user: cur_user,
                });

                Ok(cpu_pct)
            }
        }

        fn collect_ram() -> Result<u32, String> {
            unsafe {
                let mut mem: MEMORYSTATUSEX = std::mem::zeroed();
                mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
                if GlobalMemoryStatusEx(&mut mem) == 0 {
                    return Err(format!("GlobalMemoryStatusEx failed: {}", GetLastError()));
                }
                Ok(mem.dwMemoryLoad.min(100))
            }
        }

        fn collect_disk(&self) -> Result<u32, String> {
            let wide_path: Vec<u16> = self
                .disk_path
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut free_avail = 0u64;
            let mut total = 0u64;
            let mut total_free = 0u64;

            let ok = unsafe {
                GetDiskFreeSpaceExW(
                    wide_path.as_ptr(),
                    &mut free_avail,
                    &mut total,
                    &mut total_free,
                )
            };
            if ok == 0 {
                return Err(format!(
                    "GetDiskFreeSpaceExW failed for {}: {}",
                    self.disk_path,
                    unsafe { GetLastError() }
                ));
            }

            if total == 0 {
                return Ok(0);
            }

            let used = total.saturating_sub(total_free);
            Ok(((used as u128 * 100) / total as u128).min(100) as u32)
        }

        fn collect_net(&mut self) -> Result<u64, String> {
            let mut table_ptr: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            let status = unsafe { GetIfTable2(&mut table_ptr) };
            if status != NO_ERROR || table_ptr.is_null() {
                return Err(format!("GetIfTable2 failed: {}", status));
            }
            let _guard = MibTableGuard(table_ptr);

            let rows = unsafe {
                std::slice::from_raw_parts(
                    (*table_ptr).Table.as_ptr(),
                    (*table_ptr).NumEntries as usize,
                )
            };

            let mut total_bytes: u64 = 0;
            for row in rows {
                // Bit 0: HardwareInterface, Bit 1: FilterInterface in MIB_IF_ROW2.
                let flags = row.InterfaceAndOperStatusFlags._bitfield;
                let is_hardware = (flags & 0x01) != 0;
                let is_filter = (flags & 0x02) != 0;
                // Exclude software loopback (24) and tunnel (131) interfaces.
                if row.OperStatus == IfOperStatusUp
                    && row.Type != 24
                    && row.Type != 131
                    && is_hardware
                    && !is_filter
                {
                    total_bytes =
                        total_bytes.saturating_add(row.InOctets.saturating_add(row.OutOctets));
                }
            }

            let now = Instant::now();
            let rate = match self.prev_net {
                Some((prev_bytes, prev_time)) => {
                    let elapsed = now.saturating_duration_since(prev_time).as_secs_f64();
                    if elapsed > 0.0 {
                        let delta = total_bytes.saturating_sub(prev_bytes);
                        (delta as f64 / elapsed).round() as u64
                    } else {
                        0
                    }
                }
                None => 0,
            };

            self.prev_net = Some((total_bytes, now));
            Ok(rate)
        }
    }
}

#[cfg(windows)]
pub use win_metrics::MetricsCollector;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_net_rate() {
        assert_eq!(format_net_rate(0), "0K");
        assert_eq!(format_net_rate(512), "512B");
        assert_eq!(format_net_rate(1536), "1.5K");
        assert_eq!(format_net_rate(15_360), "15K");
        assert_eq!(format_net_rate(5 * 1_048_576), "5.0M");
        assert_eq!(format_net_rate(150 * 1_048_576), "150M");
        assert_eq!(format_net_rate(2 * 1_073_741_824), "2.0G");
    }

    #[test]
    fn test_net_rate_to_percent() {
        assert_eq!(net_rate_to_percent(0), 0);
        let low = net_rate_to_percent(1);
        assert!((1..=100).contains(&low));
        let mid = net_rate_to_percent(10 * 1_048_576);
        assert!((1..=100).contains(&mid));
        assert!(mid >= low);
        assert_eq!(net_rate_to_percent(10 * 1_073_741_824), 100);
    }

    #[test]
    fn test_page1_metrics_to_payload() {
        let m = Page1Metrics {
            cpu_percent: 34,
            ram_percent: 68,
            net_percent: 42,
            disk_percent: 77,
            net_bytes_per_sec: 1_572_864,
            net_label: "1.5M".to_string(),
        };
        let p = m.to_payload();
        assert_eq!(p.cpu_bar, 34);
        assert_eq!(p.ram_bar, 68);
        assert_eq!(p.net_bar, 42);
        assert_eq!(p.disk_bar, 77);
        assert_eq!(p.cpu_text, "34%");
        assert_eq!(p.ram_text, "68%");
        assert_eq!(p.net_text, "1.5M");
        assert_eq!(p.disk_text, "77%");
    }

    #[cfg(windows)]
    #[test]
    fn test_win_metrics_collector() {
        let mut collector = MetricsCollector::new("C:\\");
        let first = collector.collect().expect("first collect should succeed");
        assert_eq!(first.cpu_percent, 0);
        assert_eq!(first.net_bytes_per_sec, 0);
        assert_eq!(first.net_percent, 0);
        assert!(first.ram_percent <= 100);
        assert!(first.disk_percent <= 100);

        std::thread::sleep(std::time::Duration::from_millis(50));
        let second = collector.collect().expect("second collect should succeed");
        assert!(second.cpu_percent <= 100);
        assert!(second.ram_percent <= 100);
        assert!(second.net_percent <= 100);
        assert!(second.disk_percent <= 100);
    }
}
