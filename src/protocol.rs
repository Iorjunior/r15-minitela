//! Minitela (GC9002) serial protocol framing, register helpers, and flash download payloads.
//! Frame format: [AH (2B)] [ctrl (2B BE)] [type (2B BE)] [content (NB)] [crc (2B BE)] [MI (2B)]

pub const FRAME_START: [u8; 2] = [0x41, 0x48]; // "AH"
pub const FRAME_END: [u8; 2] = [0x4D, 0x49]; // "MI"

// Command opcodes
pub const CMD_REBOOT: u16 = 0x0070;
pub const CMD_REBOOT_RESP: u16 = 0x00B0;
pub const CMD_SWITCH_STATE: u16 = 0x0071;
pub const CMD_SWITCH_STATE_RESP: u16 = 0x00B1;
pub const CMD_HANDSHAKE: u16 = 0x0080;
pub const CMD_HANDSHAKE_RESP: u16 = 0x00C0;
pub const CMD_REQ_DOWNLOAD: u16 = 0x0081;
pub const CMD_REQ_DOWNLOAD_RESP: u16 = 0x00C1;
pub const CMD_DL_DATA: u16 = 0x0082;
pub const CMD_DL_DATA_RESP: u16 = 0x00C2;
pub const CMD_GET_DL_STATUS: u16 = 0x0085;
pub const CMD_GET_DL_STATUS_RESP: u16 = 0x00C5;
pub const CMD_DL_COMPLETE: u16 = 0x008F;
pub const CMD_DL_COMPLETE_RESP: u16 = 0x00CF;
pub const CMD_SET_REGISTER: u16 = 0x0090;
pub const CMD_SET_REGISTER_RESP: u16 = 0x00D0;

// Flash download constants
pub const ADDR_TEXTURE: u32 = 0x0810_0000;
pub const STATE_PREP: u8 = 0x10;
pub const STATE_ACTIVE: u8 = 0x11;
pub const STATE_AHMI: u8 = 0x20;
pub const RESP_PROCESSING: u32 = 0xFFFF_FFFF;

// Register IDs
pub const REG_CURRENT_PAGE: u16 = 2;
pub const REG_BRIGHTNESS: u16 = 7;
pub const REG_LAYOUT_SIGNATURE: u16 = 2005;
pub const LAYOUT_SIGNATURE_CURRENT: u32 = 0x5053_4D02;

// Page 1 metric registers
pub const REG_METRIC_CPU_BAR: u16 = 2000;
pub const REG_METRIC_RAM_BAR: u16 = 2001;
pub const REG_METRIC_NET_BAR: u16 = 2002;
pub const REG_METRIC_DISK_BAR: u16 = 2025;

pub const REG_METRIC_CPU_TEXT: u16 = 1140;
pub const REG_METRIC_RAM_TEXT: u16 = 1141;
pub const REG_METRIC_NET_TEXT: u16 = 1083;
pub const REG_METRIC_DISK_TEXT: u16 = 1085;

/// Hard limit imposed by the GC9002 ROM parser.
pub const MAX_STRING_BYTES: usize = 176;

/// Download session status reported by `CMD_GET_DL_STATUS_RESP`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadStatus {
    pub state: u8,
    pub file_id: [u8; 16],
    pub offset: u32,
}

/// CRC-16/IBM (reflected, poly 0xA001).
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0x0000u16;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

/// Builds a serial frame: `AH + ctrl + type + content + crc + MI`.
pub fn build_frame(cmd_type: u16, content: &[u8], crc_enabled: bool) -> Vec<u8> {
    let data_len = (2 + content.len()) as u16;
    let ctrl = data_len | if crc_enabled { 0x8000 } else { 0 };

    let mut header = Vec::with_capacity(4 + content.len());
    header.extend_from_slice(&ctrl.to_be_bytes());
    header.extend_from_slice(&cmd_type.to_be_bytes());
    header.extend_from_slice(content);

    let crc_bytes = if crc_enabled {
        crc16(&header).to_be_bytes()
    } else {
        [0x00, 0x00]
    };

    let mut frame = Vec::with_capacity(2 + header.len() + 2 + 2);
    frame.extend_from_slice(&FRAME_START);
    frame.extend_from_slice(&header);
    frame.extend_from_slice(&crc_bytes);
    frame.extend_from_slice(&FRAME_END);
    frame
}

/// Parses a frame from `buf`.
///
/// Returns `Ok(Some((cmd_type, content, consumed_bytes)))` when a full frame is found,
/// `Ok(None)` when more bytes are needed, or `Err(String)` when the frame is malformed.
pub fn parse_frame(buf: &[u8]) -> Result<Option<(u16, Vec<u8>, usize)>, String> {
    let start_idx = match buf.windows(2).position(|w| w == FRAME_START) {
        Some(idx) => idx,
        None => return Ok(None),
    };

    let slice = &buf[start_idx..];
    if slice.len() < 10 {
        return Ok(None);
    }

    let ctrl = u16::from_be_bytes([slice[2], slice[3]]);
    let cmd_type = u16::from_be_bytes([slice[4], slice[5]]);
    let crc_enabled = (ctrl & 0x8000) != 0;
    let data_len = (ctrl & 0x7FFF) as usize;

    if data_len < 2 {
        return Err("data_len smaller than 2".into());
    }

    let content_len = data_len - 2;
    let frame_size = 2 + 2 + 2 + content_len + 2 + 2;

    if slice.len() < frame_size {
        return Ok(None);
    }

    let end_idx = frame_size - 2;
    if slice[end_idx..frame_size] != FRAME_END {
        return Err(format!("bad end flag: {:?}", &slice[end_idx..frame_size]));
    }

    let content = slice[6..6 + content_len].to_vec();
    let crc_field = u16::from_be_bytes([slice[6 + content_len], slice[7 + content_len]]);

    // Firmware quirk: CRC 0x0000 means omitted even when the CRC flag bit is set.
    if crc_enabled && crc_field != 0 {
        let payload = &slice[2..6 + content_len];
        if crc16(payload) != crc_field {
            return Err(format!("CRC mismatch: expected {:04X}", crc_field));
        }
    }

    Ok(Some((cmd_type, content, start_idx + frame_size)))
}

/// Builds content for writing numeric registers (max 16 registers).
pub fn build_write_num(regs: &[(u16, u32)]) -> Vec<u8> {
    if regs.is_empty() {
        return Vec::new();
    }
    let count = regs.len().min(16);
    let header = 0x80 | (((count - 1) as u8) & 0x0F);
    let mut payload = Vec::with_capacity(1 + count * 6);
    payload.push(header);

    for &(reg_id, val) in &regs[..count] {
        payload.extend_from_slice(&reg_id.to_be_bytes());
        payload.extend_from_slice(&val.to_be_bytes());
    }
    payload
}

/// Builds content for reading numeric registers (max 16 registers).
pub fn build_read_num(reg_ids: &[u16]) -> Vec<u8> {
    if reg_ids.is_empty() {
        return Vec::new();
    }
    let count = reg_ids.len().min(16);
    let header = 0xC0 | (((count - 1) as u8) & 0x0F);
    let mut payload = Vec::with_capacity(1 + count * 2);
    payload.push(header);

    for &reg_id in &reg_ids[..count] {
        payload.extend_from_slice(&reg_id.to_be_bytes());
    }
    payload
}

/// Builds content for writing string registers, clamped to GC9002 ROM limits on a UTF-8 boundary.
pub fn build_write_str(reg_id: u16, text: &str) -> Vec<u8> {
    let mut safe_len = text.len().min(MAX_STRING_BYTES);
    while safe_len > 0 && !text.is_char_boundary(safe_len) {
        safe_len -= 1;
    }
    let safe_bytes = &text.as_bytes()[..safe_len];

    let mut payload = Vec::with_capacity(5 + safe_bytes.len());
    payload.push(0xD0);
    payload.extend_from_slice(&reg_id.to_be_bytes());
    payload.extend_from_slice(&(safe_bytes.len() as u16).to_be_bytes());
    payload.extend_from_slice(safe_bytes);
    payload
}

/// Parses numeric register pairs from `CMD_SET_REGISTER_RESP`.
pub fn parse_num_response(content: &[u8]) -> Vec<(u16, u32)> {
    if content.is_empty() {
        return Vec::new();
    }

    let func_code = (content[0] & 0x70) >> 4;
    if func_code != 0 {
        return Vec::new();
    }

    let count = ((content[0] & 0x0F) + 1) as usize;
    let mut results = Vec::with_capacity(count);

    for i in 0..count {
        let offset = 1 + i * 6;
        if offset + 6 <= content.len() {
            let reg_id = u16::from_be_bytes([content[offset], content[offset + 1]]);
            let value = u32::from_be_bytes([
                content[offset + 2],
                content[offset + 3],
                content[offset + 4],
                content[offset + 5],
            ]);
            results.push((reg_id, value));
        }
    }
    results
}

/// Parses `DownloadStatus` from a `CMD_GET_DL_STATUS_RESP` payload.
pub fn parse_download_status(content: &[u8]) -> Result<DownloadStatus, String> {
    if content.len() < 21 {
        return Err(format!(
            "GetDownloadStatus response too short: {} bytes (expected >= 21)",
            content.len()
        ));
    }

    let state = content[0];
    let mut file_id = [0u8; 16];
    file_id.copy_from_slice(&content[1..17]);
    let offset = u32::from_be_bytes([content[17], content[18], content[19], content[20]]);

    Ok(DownloadStatus {
        state,
        file_id,
        offset,
    })
}

/// Builds the 24-byte `CMD_REQ_DOWNLOAD` payload (`addr BE` + `file_size BE` + `md5`).
pub fn build_req_download(addr: u32, file_size: u32, md5: &[u8; 16]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(24);
    payload.extend_from_slice(&addr.to_be_bytes());
    payload.extend_from_slice(&file_size.to_be_bytes());
    payload.extend_from_slice(md5);
    payload
}

/// Parses `(max_page_size, result_code)` from a `CMD_REQ_DOWNLOAD_RESP` payload.
pub fn parse_req_download_resp(content: &[u8]) -> Result<(u32, u32), String> {
    if content.len() < 8 {
        return Err(format!(
            "RequestDownload response too short: {} bytes (expected >= 8)",
            content.len()
        ));
    }

    let max_page_size = u32::from_be_bytes([content[0], content[1], content[2], content[3]]);
    let result_code = u32::from_be_bytes([content[4], content[5], content[6], content[7]]);
    Ok((max_page_size, result_code))
}

/// Builds a `CMD_DL_DATA` payload with `offset BE` followed by `chunk` padded with 0..3 zero bytes to 4-byte alignment.
pub fn build_dl_chunk(offset: u32, chunk: &[u8]) -> Vec<u8> {
    let padding = (4 - (chunk.len() % 4)) % 4;
    let mut payload = Vec::with_capacity(4 + chunk.len() + padding);
    payload.extend_from_slice(&offset.to_be_bytes());
    payload.extend_from_slice(chunk);
    payload.resize(payload.len() + padding, 0);
    payload
}

/// Parses a big-endian `u32` status/result code from a download command response.
pub fn parse_u32_be_code(content: &[u8]) -> Result<u32, String> {
    if content.len() < 4 {
        return Err(format!(
            "Response too short for u32 code: {} bytes (expected >= 4)",
            content.len()
        ));
    }
    Ok(u32::from_be_bytes([
        content[0], content[1], content[2], content[3],
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crc16_standard_vector() {
        // CRC-16/IBM (ARC) check value for "123456789" is 0xBB3D.
        assert_eq!(crc16(b"123456789"), 0xBB3D);
        assert_eq!(crc16(&[]), 0x0000);
    }

    #[test]
    fn test_frame_roundtrip_crc_disabled_and_enabled() {
        let content = build_write_num(&[(REG_METRIC_CPU_BAR, 42)]);

        let frame_no_crc = build_frame(CMD_SET_REGISTER, &content, false);
        let parsed_no_crc = parse_frame(&frame_no_crc).unwrap().unwrap();
        assert_eq!(parsed_no_crc.0, CMD_SET_REGISTER);
        assert_eq!(parsed_no_crc.1, content);
        assert_eq!(parsed_no_crc.2, frame_no_crc.len());

        let frame_crc = build_frame(CMD_SET_REGISTER, &content, true);
        let parsed_crc = parse_frame(&frame_crc).unwrap().unwrap();
        assert_eq!(parsed_crc.0, CMD_SET_REGISTER);
        assert_eq!(parsed_crc.1, content);
        assert_eq!(parsed_crc.2, frame_crc.len());
    }

    #[test]
    fn test_build_write_num_and_read_num() {
        assert!(build_write_num(&[]).is_empty());
        assert!(build_read_num(&[]).is_empty());

        let regs = [
            (REG_METRIC_CPU_BAR, 15),
            (REG_METRIC_RAM_BAR, 50),
            (REG_METRIC_NET_BAR, 75),
            (REG_METRIC_DISK_BAR, 90),
        ];
        let write_payload = build_write_num(&regs);
        assert_eq!(write_payload.len(), 1 + 4 * 6);
        assert_eq!(write_payload[0], 0x83);
        assert_eq!(&write_payload[1..3], &REG_METRIC_CPU_BAR.to_be_bytes());
        assert_eq!(&write_payload[3..7], &15u32.to_be_bytes());
        assert_eq!(&write_payload[19..21], &REG_METRIC_DISK_BAR.to_be_bytes());
        assert_eq!(&write_payload[21..25], &90u32.to_be_bytes());

        let read_payload = build_read_num(&[REG_LAYOUT_SIGNATURE, REG_CURRENT_PAGE]);
        assert_eq!(read_payload.len(), 1 + 2 * 2);
        assert_eq!(read_payload[0], 0xC1);
        assert_eq!(&read_payload[1..3], &REG_LAYOUT_SIGNATURE.to_be_bytes());
        assert_eq!(&read_payload[3..5], &REG_CURRENT_PAGE.to_be_bytes());
    }

    #[test]
    fn test_build_write_str_utf8_boundary_clamp() {
        let ascii = "a".repeat(200);
        let payload = build_write_str(REG_METRIC_CPU_TEXT, &ascii);
        assert_eq!(payload[0], 0xD0);
        assert_eq!(&payload[1..3], &REG_METRIC_CPU_TEXT.to_be_bytes());
        let len = u16::from_be_bytes([payload[3], payload[4]]) as usize;
        assert_eq!(len, MAX_STRING_BYTES);
        assert_eq!(payload.len(), 5 + MAX_STRING_BYTES);

        let offset_emoji = format!("x{}", "🚀".repeat(50));
        let payload2 = build_write_str(REG_METRIC_NET_TEXT, &offset_emoji);
        let len2 = u16::from_be_bytes([payload2[3], payload2[4]]) as usize;
        assert!(len2 <= MAX_STRING_BYTES);
        assert_eq!(len2, 173);
        assert_eq!(payload2.len(), 5 + len2);
        assert!(std::str::from_utf8(&payload2[5..]).is_ok());
    }

    #[test]
    fn test_parse_download_status() {
        let md5 = [0x11u8; 16];
        let mut raw = vec![STATE_ACTIVE];
        raw.extend_from_slice(&md5);
        raw.extend_from_slice(&0x0001_2345u32.to_be_bytes());

        let status = parse_download_status(&raw).unwrap();
        assert_eq!(status.state, STATE_ACTIVE);
        assert_eq!(status.file_id, md5);
        assert_eq!(status.offset, 0x0001_2345);

        assert!(parse_download_status(&raw[..20]).is_err());
    }

    #[test]
    fn test_build_req_download_and_parse_resp() {
        let md5 = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x10, 0x32, 0x54, 0x76, 0x98, 0xBA,
            0xDC, 0xFE,
        ];
        let payload = build_req_download(ADDR_TEXTURE, 98_304, &md5);
        assert_eq!(payload.len(), 24);
        assert_eq!(&payload[0..4], &ADDR_TEXTURE.to_be_bytes());
        assert_eq!(&payload[4..8], &98_304u32.to_be_bytes());
        assert_eq!(&payload[8..24], &md5);

        let mut resp = Vec::new();
        resp.extend_from_slice(&4096u32.to_be_bytes());
        resp.extend_from_slice(&RESP_PROCESSING.to_be_bytes());
        assert_eq!(
            parse_req_download_resp(&resp).unwrap(),
            (4096, RESP_PROCESSING)
        );
        assert!(parse_req_download_resp(&resp[..7]).is_err());
    }

    #[test]
    fn test_build_dl_chunk_padding_lengths_0_to_5() {
        let cases: [(&[u8], usize); 6] = [
            (&[], 4),
            (&[0xAA], 8),
            (&[0xAA, 0xBB], 8),
            (&[0xAA, 0xBB, 0xCC], 8),
            (&[0xAA, 0xBB, 0xCC, 0xDD], 8),
            (&[0xAA, 0xBB, 0xCC, 0xDD, 0xEE], 12),
        ];

        for (chunk, expected_total_len) in cases {
            let built = build_dl_chunk(0x0000_0400, chunk);
            assert_eq!(built.len(), expected_total_len);
            assert_eq!(&built[0..4], &0x0000_0400u32.to_be_bytes());
            assert_eq!(&built[4..4 + chunk.len()], chunk);
            assert!(built[4 + chunk.len()..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn test_parse_u32_be_code_and_num_response() {
        assert_eq!(parse_u32_be_code(&0x0000_0000u32.to_be_bytes()).unwrap(), 0);
        assert_eq!(
            parse_u32_be_code(&RESP_PROCESSING.to_be_bytes()).unwrap(),
            RESP_PROCESSING
        );
        assert!(parse_u32_be_code(&[0, 1, 2]).is_err());

        let mut num_resp = vec![0x00];
        num_resp.extend_from_slice(&REG_LAYOUT_SIGNATURE.to_be_bytes());
        num_resp.extend_from_slice(&LAYOUT_SIGNATURE_CURRENT.to_be_bytes());
        assert_eq!(
            parse_num_response(&num_resp),
            vec![(REG_LAYOUT_SIGNATURE, LAYOUT_SIGNATURE_CURRENT)]
        );
    }
}
