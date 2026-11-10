//! Config > Power for everything that polls outside the control panel (the
//! inbox page through "lamppost mail status", "lamppost logs -f").
//!
//! `saving(prefix)`: true while LAMPPost should look at things less often.
//!
//! The panel has the same battery rule in panel/src/power.rs - keep the two
//! in step. LAMPPOST_POWER=battery or =ac pretends one or the other (tests).
use crate::ini::Ini;
use std::path::Path;

/// A battery of this computer discharges and no charger is online.
/// Batteries of mice and headsets (scope "Device") do not count, and a
/// computer without a battery is always plugged in. On macOS IOKit says
/// what the Mac runs on (a function call, no program started).
pub fn on_battery() -> bool {
    match std::env::var("LAMPPOST_POWER").as_deref() {
        Ok("battery") => return true,
        Ok("ac") => return false,
        _ => {}
    }
    #[cfg(target_os = "macos")]
    return iokit::on_battery();
    #[cfg(not(target_os = "macos"))]
    discharging_without_charger(Path::new("/sys/class/power_supply"))
}

/// Config > Power in <prefix>/lamppost-control.ini: on battery (the
/// default), always or never.
pub fn saving(prefix: &Path) -> bool {
    let ini = Ini::load(&prefix.join("lamppost-control.ini"));
    let mode = ini.as_ref().and_then(|ini| ini.get("Common", "savepower")).unwrap_or("battery");
    mode == "always" || (mode != "never" && on_battery())
}

#[cfg(target_os = "macos")]
mod iokit {
    use std::ffi::{CStr, c_char, c_void};

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> *const c_void;
        fn IOPSGetProvidingPowerSourceType(snapshot: *const c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(object: *const c_void);
        fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    }

    const UTF8: u32 = 0x0800_0100;

    /// "Battery Power", "AC Power" or "UPS Power": what the Mac runs on.
    pub fn on_battery() -> bool {
        // SAFETY: the snapshot is released once; the source type belongs to it
        // ("Get" rule) and is only read while it lives
        unsafe {
            let snapshot = IOPSCopyPowerSourcesInfo();
            if snapshot.is_null() {
                return false;
            }
            let kind = IOPSGetProvidingPowerSourceType(snapshot);
            let mut buffer = [0 as c_char; 64];
            let battery = !kind.is_null()
                && CFStringGetCString(kind, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) != 0
                && CStr::from_ptr(buffer.as_ptr()).to_bytes() == b"Battery Power";
            CFRelease(snapshot);
            battery
        }
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn discharging_without_charger(supplies: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(supplies) else { return false };
    let (mut discharging, mut charger) = (false, false);
    for entry in entries.flatten() {
        let dir = entry.path();
        if read(&dir, "scope") == "Device" {
            continue;
        }
        if read(&dir, "type") == "Battery" {
            discharging |= read(&dir, "status") == "Discharging";
        } else {
            charger |= read(&dir, "online") == "1";
        }
    }
    discharging && !charger
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn read(dir: &Path, name: &str) -> String {
    std::fs::read(dir.join(name)).map(|s| String::from_utf8_lossy(&s).trim().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supplies(test: &str, entries: &[(&str, &[(&str, &str)])]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("lamppost-tools-power-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (name, files) in entries {
            std::fs::create_dir_all(root.join(name)).unwrap();
            for (file, content) in *files {
                std::fs::write(root.join(name).join(file), format!("{content}\n")).unwrap();
            }
        }
        root
    }

    #[test]
    fn laptop_unplugged_and_plugged_in() {
        let mouse: (&str, &[(&str, &str)]) =
            ("hidpp_battery_0", &[("type", "Battery"), ("scope", "Device"), ("status", "Discharging")]);
        let unplugged = supplies("unplugged", &[
            ("ADP0", &[("type", "Mains"), ("online", "0")]),
            ("BAT0", &[("type", "Battery"), ("status", "Discharging")]),
            mouse,
        ]);
        assert!(discharging_without_charger(&unplugged));
        let plugged = supplies("plugged", &[
            ("ADP0", &[("type", "Mains"), ("online", "1")]),
            ("BAT0", &[("type", "Battery"), ("status", "Charging")]),
        ]);
        assert!(!discharging_without_charger(&plugged));
        let desktop = supplies("desktop", &[mouse]);
        assert!(!discharging_without_charger(&desktop));
        for dir in [unplugged, plugged, desktop] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
