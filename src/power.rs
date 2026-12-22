//! Win32 display power and suspend/resume broadcast decoder.

/// Power state transition events observed from the host display and OS power management.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayPowerEvent {
    On,
    Off,
    Dimmed,
    Suspend,
    Resume,
}

/// Parses a `GUID_CONSOLE_DISPLAY_STATE` payload value into a [`DisplayPowerEvent`].
pub fn parse_console_display_state(state: u32) -> Option<DisplayPowerEvent> {
    match state {
        0 => Some(DisplayPowerEvent::Off),
        1 => Some(DisplayPowerEvent::On),
        2 => Some(DisplayPowerEvent::Dimmed),
        _ => None,
    }
}

#[cfg(windows)]
fn guid_eq(a: &windows_sys::core::GUID, b: &windows_sys::core::GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

/// Decodes a Win32 `WM_POWERBROADCAST` message into a [`DisplayPowerEvent`].
///
/// # Safety
///
/// When `wparam as u32 == PBT_POWERSETTINGCHANGE` and `lparam != 0`, `lparam` must point to a
/// valid, properly aligned `POWERBROADCAST_SETTING` structure whose trailing `Data` buffer
/// contains at least `DataLength` readable bytes.
#[cfg(windows)]
pub unsafe fn decode_power_broadcast(
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
) -> Option<DisplayPowerEvent> {
    use windows_sys::Win32::System::Power::POWERBROADCAST_SETTING;
    use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
    };

    match wparam as u32 {
        PBT_POWERSETTINGCHANGE if lparam != 0 => {
            let setting = &*(lparam as *const POWERBROADCAST_SETTING);
            if guid_eq(&setting.PowerSetting, &GUID_CONSOLE_DISPLAY_STATE)
                && setting.DataLength >= std::mem::size_of::<u32>() as u32
            {
                let state = std::ptr::read_unaligned(setting.Data.as_ptr() as *const u32);
                parse_console_display_state(state)
            } else {
                None
            }
        }
        PBT_APMSUSPEND => Some(DisplayPowerEvent::Suspend),
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Some(DisplayPowerEvent::Resume),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_console_display_state() {
        assert_eq!(parse_console_display_state(0), Some(DisplayPowerEvent::Off));
        assert_eq!(parse_console_display_state(1), Some(DisplayPowerEvent::On));
        assert_eq!(
            parse_console_display_state(2),
            Some(DisplayPowerEvent::Dimmed)
        );
        assert_eq!(parse_console_display_state(3), None);
        assert_eq!(parse_console_display_state(u32::MAX), None);
    }

    #[cfg(windows)]
    #[test]
    fn test_decode_power_broadcast() {
        use windows_sys::core::GUID;
        use windows_sys::Win32::Foundation::{LPARAM, WPARAM};
        use windows_sys::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PBT_POWERSETTINGCHANGE,
        };

        #[repr(C)]
        struct ConsoleDisplaySetting {
            power_setting: GUID,
            data_length: u32,
            data: [u8; 4],
        }

        unsafe {
            assert_eq!(
                decode_power_broadcast(PBT_APMSUSPEND as WPARAM, 0),
                Some(DisplayPowerEvent::Suspend)
            );
            assert_eq!(
                decode_power_broadcast(PBT_APMRESUMEAUTOMATIC as WPARAM, 0),
                Some(DisplayPowerEvent::Resume)
            );
            assert_eq!(
                decode_power_broadcast(PBT_APMRESUMESUSPEND as WPARAM, 0),
                Some(DisplayPowerEvent::Resume)
            );
            assert_eq!(
                decode_power_broadcast(PBT_POWERSETTINGCHANGE as WPARAM, 0),
                None
            );

            for (state, expected) in [
                (0u32, Some(DisplayPowerEvent::Off)),
                (1u32, Some(DisplayPowerEvent::On)),
                (2u32, Some(DisplayPowerEvent::Dimmed)),
                (99u32, None),
            ] {
                let setting = ConsoleDisplaySetting {
                    power_setting: GUID_CONSOLE_DISPLAY_STATE,
                    data_length: 4,
                    data: state.to_le_bytes(),
                };
                let lparam = (&setting as *const ConsoleDisplaySetting) as LPARAM;
                assert_eq!(
                    decode_power_broadcast(PBT_POWERSETTINGCHANGE as WPARAM, lparam),
                    expected
                );
            }

            let short_setting = ConsoleDisplaySetting {
                power_setting: GUID_CONSOLE_DISPLAY_STATE,
                data_length: 2,
                data: [1, 0, 0, 0],
            };
            assert_eq!(
                decode_power_broadcast(
                    PBT_POWERSETTINGCHANGE as WPARAM,
                    (&short_setting as *const ConsoleDisplaySetting) as LPARAM,
                ),
                None
            );

            let other_guid = ConsoleDisplaySetting {
                power_setting: GUID::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888),
                data_length: 4,
                data: 1u32.to_le_bytes(),
            };
            assert_eq!(
                decode_power_broadcast(
                    PBT_POWERSETTINGCHANGE as WPARAM,
                    (&other_guid as *const ConsoleDisplaySetting) as LPARAM,
                ),
                None
            );
        }
    }
}
