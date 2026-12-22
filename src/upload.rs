//! Pure-Rust GC9002 SPI Flash uploader and RFC 1321 MD5 implementation.

use std::time::Duration;

use crate::device::{auto_connect, connect_port, Device};
use crate::protocol::{RESP_PROCESSING, STATE_ACTIVE, STATE_AHMI, STATE_PREP};

pub const EMBEDDED_TEXTURE_ACF: &[u8] = include_bytes!("../assets/Texture.acf");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadOutcome {
    Flashed,
    AlreadyPresent,
}

const MD5_SHIFTS: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const MD5_K: [u32; 64] = [
    0xD76A_A478,
    0xE8C7_B756,
    0x2420_70DB,
    0xC1BD_CEEE,
    0xF57C_0FAF,
    0x4787_C62A,
    0xA830_4613,
    0xFD46_9501,
    0x6980_98D8,
    0x8B44_F7AF,
    0xFFFF_5BB1,
    0x895C_D7BE,
    0x6B90_1122,
    0xFD98_7193,
    0xA679_438E,
    0x49B4_0821,
    0xF61E_2562,
    0xC040_B340,
    0x265E_5A51,
    0xE9B6_C7AA,
    0xD62F_105D,
    0x0244_1453,
    0xD8A1_E681,
    0xE7D3_FBC8,
    0x21E1_CDE6,
    0xC337_07D6,
    0xF4D5_0D87,
    0x455A_14ED,
    0xA9E3_E905,
    0xFCEF_A3F8,
    0x676F_02D9,
    0x8D2A_4C8A,
    0xFFFA_3942,
    0x8771_F681,
    0x6D9D_6122,
    0xFDE5_380C,
    0xA4BE_EA44,
    0x4BDE_CFA9,
    0xF6BB_4B60,
    0xBEBF_BC70,
    0x289B_7EC6,
    0xEAA1_27FA,
    0xD4EF_3085,
    0x0488_1D05,
    0xD9D4_D039,
    0xE6DB_99E5,
    0x1FA2_7CF8,
    0xC4AC_5665,
    0xF429_2244,
    0x432A_FF97,
    0xAB94_23A7,
    0xFC93_A039,
    0x655B_59C3,
    0x8F0C_CC92,
    0xFFEF_F47D,
    0x8584_5DD1,
    0x6FA8_7E4F,
    0xFE2C_E6E0,
    0xA301_4314,
    0x4E08_11A1,
    0xF753_7E82,
    0xBD3A_F235,
    0x2AD7_D2BB,
    0xEB86_D391,
];

/// Computes the RFC 1321 MD5 digest of `data`.
pub fn md5_digest(data: &[u8]) -> [u8; 16] {
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let pad_len = (56 - ((data.len() + 1) % 64) as isize).rem_euclid(64) as usize;

    let mut padded = Vec::with_capacity(data.len() + 1 + pad_len + 8);
    padded.extend_from_slice(data);
    padded.push(0x80);
    padded.resize(padded.len() + pad_len, 0);
    padded.extend_from_slice(&bit_len.to_le_bytes());

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xEFCD_AB89;
    let mut c0: u32 = 0x98BA_DCFE;
    let mut d0: u32 = 0x1032_5476;

    let (blocks, remainder) = padded.as_chunks::<64>();
    debug_assert!(remainder.is_empty());
    for block in blocks {
        let mut m = [0u32; 16];
        for (i, word) in m.iter_mut().enumerate() {
            let idx = i * 4;
            *word =
                u32::from_le_bytes([block[idx], block[idx + 1], block[idx + 2], block[idx + 3]]);
        }

        let mut a = a0;
        let mut b = b0;
        let mut c = c0;
        let mut d = d0;

        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };

            let sum = f.wrapping_add(a).wrapping_add(MD5_K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(sum.rotate_left(MD5_SHIFTS[i]));
        }

        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    digest[0..4].copy_from_slice(&a0.to_le_bytes());
    digest[4..8].copy_from_slice(&b0.to_le_bytes());
    digest[8..12].copy_from_slice(&c0.to_le_bytes());
    digest[12..16].copy_from_slice(&d0.to_le_bytes());
    digest
}

/// Uploads a binary texture/ACF image to the device's SPI Flash.
///
/// After returning `Ok(UploadOutcome::Flashed)`, the device reboots automatically.
pub fn upload_texture<F>(
    dev: &mut Device,
    data: &[u8],
    addr: u32,
    mut on_progress: F,
) -> Result<UploadOutcome, String>
where
    F: FnMut(usize, usize),
{
    if data.is_empty() {
        return Err("Cannot upload empty payload".into());
    }
    if data.len() > u32::MAX as usize {
        return Err(format!("Payload exceeds 4 GiB limit: {} bytes", data.len()));
    }

    let total = data.len();
    let md5 = md5_digest(data);

    dev.handshake()?;
    let status = dev.get_download_status()?;

    let start_offset = match status.state {
        STATE_PREP | STATE_ACTIVE => {
            if status.file_id == md5 {
                (status.offset as usize).min(total)
            } else {
                0
            }
        }
        STATE_AHMI => {
            if status.file_id == md5 {
                on_progress(total, total);
                return Ok(UploadOutcome::AlreadyPresent);
            }
            dev.switch_to_download_mode()?;
            0
        }
        other => {
            return Err(format!("Unknown device download state: 0x{:02X}", other));
        }
    };

    let (max_page, result) = dev.request_download(addr, total as u32, &md5)?;
    if max_page == 0 {
        return Err("Device returned max_page_size=0".into());
    }

    if result == RESP_PROCESSING {
        let ready_code = dev.wait_for_req_download_ready(Duration::from_secs(60))?;
        if ready_code != 0 {
            return Err(format!(
                "RequestDownload failed after flash erase: 0x{:08X}",
                ready_code
            ));
        }
    } else if result != 0 {
        return Err(format!("RequestDownload rejected: 0x{:08X}", result));
    }

    let page_size = max_page as usize;
    let mut offset = start_offset;
    let mut last_bucket: isize = -1;

    while offset < total {
        let end = (offset + page_size).min(total);
        dev.send_download_chunk(offset as u32, &data[offset..end], Duration::from_secs(5))?;
        offset = end;

        let pct = ((offset as u64) * 100 / (total as u64)) as usize;
        let bucket = (pct / 5) as isize;
        if bucket > last_bucket {
            last_bucket = bucket;
            on_progress(offset, total);
        }
    }

    if last_bucket < 20 {
        on_progress(total, total);
    }

    dev.download_complete();
    Ok(UploadOutcome::Flashed)
}

/// Waits for the device to reboot and reconnects using `"auto"` or an explicit COM port name.
pub fn reconnect_after_reboot(
    port_cfg: &str,
    initial_wait: Duration,
    max_attempts: usize,
    retry_interval: Duration,
) -> Result<Device, String> {
    if !initial_wait.is_zero() {
        std::thread::sleep(initial_wait);
    }

    let mut last_err = String::from("no reconnection attempts configured");
    for attempt in 0..max_attempts {
        let attempt_result = if port_cfg.eq_ignore_ascii_case("auto") {
            auto_connect()
        } else {
            connect_port(port_cfg)
        };

        match attempt_result {
            Ok(dev) => return Ok(dev),
            Err(e) => {
                last_err = e;
                if attempt + 1 < max_attempts && !retry_interval.is_zero() {
                    std::thread::sleep(retry_interval);
                }
            }
        }
    }

    Err(format!(
        "Failed to reconnect after {} attempts: {}",
        max_attempts, last_err
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::LAYOUT_SIGNATURE_CURRENT;

    fn md5_hex(data: &[u8]) -> String {
        md5_digest(data)
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect()
    }

    #[test]
    fn test_md5_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
        assert_eq!(
            md5_hex(b"abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
        assert_eq!(
            md5_hex(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"),
            "d174ab98d277d9f5a5611c2c9f419d9f"
        );
    }

    #[test]
    fn test_embedded_texture_acf_size_and_signature() {
        let len = EMBEDDED_TEXTURE_ACF.len();
        assert!(
            (130 * 1024..=180 * 1024).contains(&len),
            "Unexpected embedded Texture.acf size: {} bytes",
            len
        );

        let sig = LAYOUT_SIGNATURE_CURRENT.to_le_bytes();
        assert!(
            EMBEDDED_TEXTURE_ACF.windows(sig.len()).any(|w| w == sig),
            "Embedded Texture.acf missing LAYOUT_SIGNATURE_CURRENT LE bytes"
        );
    }
}
