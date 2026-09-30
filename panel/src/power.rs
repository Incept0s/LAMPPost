//! Plugged in or on battery, read from /sys/class/power_supply (files only).
//!
//! On battery the window, the tray and the background threads look at the
//! status less often: fewer wake-ups, the same information a few seconds
//! later. "Save power on battery" in Config turns this off.
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often the power supply itself is looked at.
pub const CHECK_EVERY: Duration = Duration::from_secs(30);

static SAVING: AtomicBool = AtomicBool::new(false);
/// The window's last reading of on_battery(), kept by its watcher thread.
static BATTERY: AtomicBool = AtomicBool::new(false);

pub fn battery() -> bool {
    BATTERY.load(Ordering::Relaxed)
}

pub fn set_battery(on: bool) {
    BATTERY.store(on, Ordering::Relaxed);
}

/// Running on battery: a battery of this computer discharges and no charger
/// is online. Batteries of mice and headsets (scope "Device") do not count,
/// and a computer without a battery is always plugged in.
/// LAMPPOST_POWER=battery or =ac pretends one or the other.
pub fn on_battery() -> bool {
    match std::env::var("LAMPPOST_POWER").as_deref() {
        Ok("battery") => return true,
        Ok("ac") => return false,
        _ => {}
    }
    discharging_without_charger(Path::new("/sys/class/power_supply"))
}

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

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Whether this process polls at the battery pace right now.
pub fn saving() -> bool {
    SAVING.load(Ordering::Relaxed)
}

/// Sets the pace; true if it changed.
pub fn set_saving(on: bool) -> bool {
    SAVING.swap(on, Ordering::Relaxed) != on
}

/// `normal`, or `battery` while saving power.
pub fn pace(normal: Duration, battery: Duration) -> Duration {
    if saving() { battery } else { normal }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake /sys/class/power_supply: (name, [(file, content)]).
    fn supplies(test: &str, entries: &[(&str, &[(&str, &str)])]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("lamppost-power-{}-{test}", std::process::id()));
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
        let usb_port: (&str, &[(&str, &str)]) =
            ("ucsi-source-psy-USBC000:001", &[("type", "USB"), ("scope", "Device"), ("online", "0")]);
        let unplugged = supplies("unplugged", &[
            ("ADP0", &[("type", "Mains"), ("online", "0")]),
            ("BAT0", &[("type", "Battery"), ("status", "Discharging")]),
            mouse,
            usb_port,
        ]);
        assert!(discharging_without_charger(&unplugged));
        let plugged = supplies("plugged", &[
            ("ADP0", &[("type", "Mains"), ("online", "1")]),
            ("BAT0", &[("type", "Battery"), ("status", "Charging")]),
            mouse,
        ]);
        assert!(!discharging_without_charger(&plugged));
        // a desktop: only the mouse has a battery
        let desktop = supplies("desktop", &[mouse]);
        assert!(!discharging_without_charger(&desktop));
        for dir in [unplugged, plugged, desktop] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
