//! An unpackaged app may get no privacy decision until it starts WASAPI.
//! Only a specific denial should route the user to the Windows settings pane.
//! Checking the current decision neither requests access nor opens a device.

use std::sync::OnceLock;
use windows::Devices::Enumeration::{DeviceAccessInformation, DeviceAccessStatus, DeviceClass};

fn permits_attempt(status: Option<DeviceAccessStatus>) -> bool {
    !matches!(
        status,
        Some(DeviceAccessStatus::DeniedByUser | DeviceAccessStatus::DeniedBySystem)
    )
}

pub(super) fn available() -> bool {
    // Keep the class monitor, never a cached permission decision. The
    // current status can change while onboarding and Settings are both open.
    static ACCESS: OnceLock<Option<DeviceAccessInformation>> = OnceLock::new();
    let monitor = ACCESS.get_or_init(|| {
        DeviceAccessInformation::CreateFromDeviceClass(DeviceClass::AudioCapture).ok()
    });
    permits_attempt(
        monitor
            .as_ref()
            .and_then(|access| access.CurrentStatus().ok()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_denial_blocks_first_use() {
        for status in [
            None,
            Some(DeviceAccessStatus::Unspecified),
            Some(DeviceAccessStatus::Allowed),
        ] {
            assert!(permits_attempt(status));
        }
        for status in [
            DeviceAccessStatus::DeniedByUser,
            DeviceAccessStatus::DeniedBySystem,
        ] {
            assert!(!permits_attempt(Some(status)));
        }
    }

    #[test]
    fn windows_can_check_privacy_from_the_background_without_a_device() {
        // Hosted runners can lack a microphone. Both a concrete status and
        // an unavailable class are supported. Opening the microphone would
        // be inappropriate in this test.
        let _ = available();
        std::thread::spawn(available).join().unwrap();
    }
}
