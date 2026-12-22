//! Serial device controller for the Minitela (GC9002) auxiliary display.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use serialport::SerialPort;

use crate::protocol::{
    build_dl_chunk, build_frame, build_read_num, build_req_download, build_write_num,
    build_write_str, parse_download_status, parse_frame, parse_num_response,
    parse_req_download_resp, parse_u32_be_code, DownloadStatus, CMD_DL_COMPLETE,
    CMD_DL_COMPLETE_RESP, CMD_DL_DATA, CMD_DL_DATA_RESP, CMD_GET_DL_STATUS, CMD_GET_DL_STATUS_RESP,
    CMD_HANDSHAKE, CMD_HANDSHAKE_RESP, CMD_REQ_DOWNLOAD, CMD_REQ_DOWNLOAD_RESP, CMD_SET_REGISTER,
    CMD_SET_REGISTER_RESP, CMD_SWITCH_STATE, CMD_SWITCH_STATE_RESP, REG_BRIGHTNESS,
    REG_CURRENT_PAGE, REG_LAYOUT_SIGNATURE, REG_METRIC_CPU_BAR, REG_METRIC_CPU_TEXT,
    REG_METRIC_DISK_BAR, REG_METRIC_DISK_TEXT, REG_METRIC_NET_BAR, REG_METRIC_NET_TEXT,
    REG_METRIC_RAM_BAR, REG_METRIC_RAM_TEXT, RESP_PROCESSING, STATE_PREP,
};

pub const MINITELA_VID: u16 = 0x0324;
pub const MINITELA_PID: u16 = 0x0324;

const DEFAULT_CMD_TIMEOUT: Duration = Duration::from_millis(500);
const DL_STATUS_TIMEOUT: Duration = Duration::from_secs(2);
const DL_ERASE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page1Payload {
    pub cpu_bar: u32,
    pub ram_bar: u32,
    pub net_bar: u32,
    pub disk_bar: u32,
    pub cpu_text: String,
    pub ram_text: String,
    pub net_text: String,
    pub disk_text: String,
}

pub struct Device {
    port_name: String,
    port: Box<dyn SerialPort>,
    rx_buf: Vec<u8>,
}

impl Device {
    pub fn new(port_name: &str, mut port: Box<dyn SerialPort>) -> Result<Self, String> {
        let _ = port.set_timeout(Duration::from_millis(50));

        // Drain any stale bytes left in the OS serial buffer before handshaking.
        let mut trash = [0u8; 512];
        while let Ok(n) = port.read(&mut trash) {
            if n == 0 {
                break;
            }
        }

        let mut dev = Self {
            port_name: port_name.to_string(),
            port,
            rx_buf: Vec::with_capacity(1024),
        };

        dev.handshake()?;
        Ok(dev)
    }

    pub fn port_name(&self) -> &str {
        &self.port_name
    }

    fn drain(&mut self) {
        self.rx_buf.clear();
        let _ = self.port.clear(serialport::ClearBuffer::Input);
    }

    fn send(&mut self, cmd_type: u16, content: &[u8]) -> Result<(), String> {
        self.drain();
        let frame = build_frame(cmd_type, content, false);
        self.port.write_all(&frame).map_err(|e| e.to_string())?;
        self.port.flush().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn read_response(&mut self, expected_type: u16, timeout: Duration) -> Result<Vec<u8>, String> {
        let deadline = Instant::now() + timeout;
        let mut temp_buf = [0u8; 256];

        loop {
            loop {
                match parse_frame(&self.rx_buf) {
                    Ok(Some((cmd_type, content, consumed))) => {
                        self.rx_buf.drain(..consumed);
                        if cmd_type == expected_type {
                            return Ok(content);
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        if self.rx_buf.len() >= 2 {
                            self.rx_buf.drain(..2);
                        } else {
                            self.rx_buf.clear();
                            break;
                        }
                    }
                }
            }

            if Instant::now() >= deadline {
                break;
            }

            match self.port.read(&mut temp_buf) {
                Ok(n) if n > 0 => {
                    self.rx_buf.extend_from_slice(&temp_buf[..n]);
                }
                Ok(_) => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(ref e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    ) =>
                {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => {
                    return Err(format!("Serial read error: {}", e));
                }
            }
        }

        Err(format!(
            "Timeout waiting for response 0x{:04X}",
            expected_type
        ))
    }

    fn send_with_retry_timeout(
        &mut self,
        cmd_type: u16,
        content: &[u8],
        expected_type: u16,
        timeout: Duration,
        retries: usize,
    ) -> Result<Vec<u8>, String> {
        let mut last_err = String::new();
        for _ in 0..retries {
            if let Err(e) = self.send(cmd_type, content) {
                last_err = e;
                continue;
            }
            match self.read_response(expected_type, timeout) {
                Ok(resp) => return Ok(resp),
                Err(e) => {
                    last_err = e;
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
        Err(last_err)
    }

    fn send_with_retry(
        &mut self,
        cmd_type: u16,
        content: &[u8],
        expected_type: u16,
        retries: usize,
    ) -> Result<Vec<u8>, String> {
        self.send_with_retry_timeout(
            cmd_type,
            content,
            expected_type,
            DEFAULT_CMD_TIMEOUT,
            retries,
        )
    }

    pub fn handshake(&mut self) -> Result<(), String> {
        self.send_with_retry(CMD_HANDSHAKE, &[], CMD_HANDSHAKE_RESP, 3)?;
        Ok(())
    }

    pub fn show_page(&mut self, page: u32) -> Result<(), String> {
        let payload = build_write_num(&[(REG_CURRENT_PAGE, page)]);
        self.send_with_retry(CMD_SET_REGISTER, &payload, CMD_SET_REGISTER_RESP, 3)?;
        Ok(())
    }

    pub fn set_brightness(&mut self, level: u32) -> Result<(), String> {
        let clamped = level.min(100);
        let payload = build_write_num(&[(REG_BRIGHTNESS, clamped)]);
        self.send_with_retry(CMD_SET_REGISTER, &payload, CMD_SET_REGISTER_RESP, 3)?;
        Ok(())
    }

    pub fn write_string(&mut self, reg_id: u16, text: &str) -> Result<(), String> {
        let payload = build_write_str(reg_id, text);
        self.send_with_retry(CMD_SET_REGISTER, &payload, CMD_SET_REGISTER_RESP, 3)?;
        Ok(())
    }

    pub fn write_registers(&mut self, regs: &[(u16, u32)]) -> Result<(), String> {
        for chunk in regs.chunks(16) {
            let payload = build_write_num(chunk);
            self.send_with_retry(CMD_SET_REGISTER, &payload, CMD_SET_REGISTER_RESP, 3)?;
        }
        Ok(())
    }

    pub fn read_registers(&mut self, reg_ids: &[u16]) -> Result<Vec<(u16, u32)>, String> {
        let mut results = Vec::with_capacity(reg_ids.len());
        for chunk in reg_ids.chunks(16) {
            let payload = build_read_num(chunk);
            let resp =
                self.send_with_retry(CMD_SET_REGISTER, &payload, CMD_SET_REGISTER_RESP, 3)?;
            results.extend(parse_num_response(&resp));
        }
        Ok(results)
    }

    pub fn read_register(&mut self, reg_id: u16) -> Result<u32, String> {
        let regs = self.read_registers(&[reg_id])?;
        regs.into_iter()
            .find(|&(id, _)| id == reg_id)
            .map(|(_, val)| val)
            .ok_or_else(|| format!("Register {} absent in device response", reg_id))
    }

    pub fn has_layout_signature(&mut self, expected: u32) -> Result<bool, String> {
        let val = self.read_register(REG_LAYOUT_SIGNATURE)?;
        Ok(val == expected)
    }

    pub fn sync_page1(
        &mut self,
        current: &Page1Payload,
        previous: Option<&Page1Payload>,
    ) -> Result<(), String> {
        let cur_bars = [
            current.cpu_bar.min(100),
            current.ram_bar.min(100),
            current.net_bar.min(100),
            current.disk_bar.min(100),
        ];

        let bars_changed = match previous {
            None => true,
            Some(prev) => {
                let prev_bars = [
                    prev.cpu_bar.min(100),
                    prev.ram_bar.min(100),
                    prev.net_bar.min(100),
                    prev.disk_bar.min(100),
                ];
                cur_bars != prev_bars
            }
        };

        if bars_changed {
            self.write_registers(&[
                (REG_METRIC_CPU_BAR, cur_bars[0]),
                (REG_METRIC_RAM_BAR, cur_bars[1]),
                (REG_METRIC_NET_BAR, cur_bars[2]),
                (REG_METRIC_DISK_BAR, cur_bars[3]),
            ])?;
        }

        let text_fields = [
            (
                REG_METRIC_CPU_TEXT,
                &current.cpu_text,
                previous.map(|p| &p.cpu_text),
            ),
            (
                REG_METRIC_RAM_TEXT,
                &current.ram_text,
                previous.map(|p| &p.ram_text),
            ),
            (
                REG_METRIC_NET_TEXT,
                &current.net_text,
                previous.map(|p| &p.net_text),
            ),
            (
                REG_METRIC_DISK_TEXT,
                &current.disk_text,
                previous.map(|p| &p.disk_text),
            ),
        ];

        for (reg_id, cur_text, prev_text) in text_fields {
            if prev_text.is_none_or(|p| p != cur_text) {
                self.write_string(reg_id, cur_text)?;
            }
        }

        Ok(())
    }

    pub fn get_download_status(&mut self) -> Result<DownloadStatus, String> {
        let resp = self.send_with_retry_timeout(
            CMD_GET_DL_STATUS,
            &[],
            CMD_GET_DL_STATUS_RESP,
            DL_STATUS_TIMEOUT,
            3,
        )?;
        parse_download_status(&resp)
    }

    pub fn switch_to_download_mode(&mut self) -> Result<(), String> {
        let resp = self.send_with_retry_timeout(
            CMD_SWITCH_STATE,
            &[STATE_PREP],
            CMD_SWITCH_STATE_RESP,
            DL_STATUS_TIMEOUT,
            3,
        )?;
        let code = parse_u32_be_code(&resp)?;
        if code != 0 {
            return Err(format!("SwitchState failed: 0x{:08X}", code));
        }
        Ok(())
    }

    pub fn request_download(
        &mut self,
        addr: u32,
        file_size: u32,
        md5: &[u8; 16],
    ) -> Result<(u32, u32), String> {
        let content = build_req_download(addr, file_size, md5);
        let resp = self.send_with_retry_timeout(
            CMD_REQ_DOWNLOAD,
            &content,
            CMD_REQ_DOWNLOAD_RESP,
            DL_ERASE_TIMEOUT,
            3,
        )?;
        parse_req_download_resp(&resp)
    }

    pub fn wait_for_req_download_ready(&mut self, timeout: Duration) -> Result<u32, String> {
        let resp = self.read_response(CMD_REQ_DOWNLOAD_RESP, timeout)?;
        if resp.len() >= 8 {
            let (_, code) = parse_req_download_resp(&resp)?;
            Ok(code)
        } else {
            parse_u32_be_code(&resp)
        }
    }

    pub fn send_download_chunk(
        &mut self,
        offset: u32,
        chunk: &[u8],
        timeout: Duration,
    ) -> Result<(), String> {
        let content = build_dl_chunk(offset, chunk);
        let frame = build_frame(CMD_DL_DATA, &content, false);
        let mut last_err = String::new();

        for attempt in 1..=3 {
            // Do not drain rx_buf before sending so pending mid-processing replies are preserved.
            self.port.write_all(&frame).map_err(|e| e.to_string())?;
            self.port.flush().map_err(|e| e.to_string())?;

            let resp = match self.read_response(CMD_DL_DATA_RESP, timeout) {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("chunk @{} attempt {}/3: {}", offset, attempt, e);
                    self.drain();
                    continue;
                }
            };

            let code = match parse_u32_be_code(&resp) {
                Ok(c) => c,
                Err(e) => {
                    last_err = format!("chunk @{} attempt {}/3: {}", offset, attempt, e);
                    continue;
                }
            };

            if code == 0 {
                return Ok(());
            }

            if code == RESP_PROCESSING {
                match self.read_response(CMD_DL_DATA_RESP, timeout) {
                    Ok(resp2) => match parse_u32_be_code(&resp2) {
                        Ok(0) => return Ok(()),
                        Ok(c) => {
                            last_err = format!(
                                "chunk @{} attempt {}/3: flash write rejected with 0x{:08X}",
                                offset, attempt, c
                            );
                        }
                        Err(e) => {
                            last_err = format!("chunk @{} attempt {}/3: {}", offset, attempt, e);
                        }
                    },
                    Err(e) => {
                        last_err = format!(
                            "chunk @{} attempt {}/3: timeout after RESP_PROCESSING: {}",
                            offset, attempt, e
                        );
                        self.drain();
                    }
                }
                continue;
            }

            last_err = format!(
                "chunk @{} attempt {}/3: rejected with 0x{:08X}",
                offset, attempt, code
            );
        }

        Err(if last_err.is_empty() {
            format!("Failed to send chunk at offset {}", offset)
        } else {
            last_err
        })
    }

    pub fn download_complete(&mut self) {
        self.drain();
        let frame = build_frame(CMD_DL_COMPLETE, &[], false);
        if let Err(e) = self.port.write_all(&frame).and_then(|()| self.port.flush()) {
            eprintln!(
                "download_complete write ended (expected if MCU already rebooted): {}",
                e
            );
            return;
        }

        match self.read_response(CMD_DL_COMPLETE_RESP, Duration::from_secs(3)) {
            Ok(resp) => {
                if let Ok(RESP_PROCESSING) = parse_u32_be_code(&resp) {
                    if let Err(e) = self.read_response(CMD_DL_COMPLETE_RESP, Duration::from_secs(5))
                    {
                        eprintln!(
                            "download_complete final wait ended (expected on USB reboot): {}",
                            e
                        );
                    }
                }
            }
            Err(e) => {
                eprintln!(
                    "download_complete response ended (expected on USB reboot): {}",
                    e
                );
            }
        }
    }
}

pub fn connect_port(port_name: &str) -> Result<Device, String> {
    let port = serialport::new(port_name, 115_200)
        .timeout(Duration::from_millis(100))
        .open()
        .map_err(|e| e.to_string())?;
    std::thread::sleep(Duration::from_millis(50));
    Device::new(port_name, port)
}

/// Probes available serial ports, prioritizing `VID:PID = 0324:0324`, and connects to the first responding Minitela.
pub fn auto_connect() -> Result<Device, String> {
    let ports = serialport::available_ports().map_err(|e| e.to_string())?;
    if ports.is_empty() {
        return Err("No serial ports found".into());
    }

    let mut preferred = Vec::new();
    let mut fallback = Vec::new();

    for p in ports {
        let is_minitela = matches!(
            &p.port_type,
            serialport::SerialPortType::UsbPort(info)
                if info.vid == MINITELA_VID && info.pid == MINITELA_PID
        );
        if is_minitela {
            preferred.push(p.port_name);
        } else {
            fallback.push(p.port_name);
        }
    }

    for port_name in preferred.into_iter().chain(fallback) {
        if let Ok(dev) = connect_port(&port_name) {
            return Ok(dev);
        }
    }

    Err("No responding Minitela found on any port".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires physical Minitela hardware connected over USB"]
    fn test_connect_hardware() {
        let mut dev = auto_connect().expect("auto_connect failed");
        assert!(dev
            .has_layout_signature(crate::protocol::LAYOUT_SIGNATURE_CURRENT)
            .is_ok());
    }
}
