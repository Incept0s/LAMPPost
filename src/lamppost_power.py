"""Config > Power for LAMPPost's Python tools (lamppost-mail, lamppost-logs).

One rule for everything that polls outside the control panel. The panel has
the same rule in panel/src/power.rs - keep the two in step.

    saving(prefix)   True while LAMPPost should look at things less often

LAMPPOST_POWER=battery or =ac pretends one or the other (tests).
"""
import configparser
import os


def on_battery():
    """A battery of this computer discharges and no charger is online.
    Batteries of mice and headsets (scope "Device") do not count, and a
    computer without a battery is always plugged in."""
    forced = os.environ.get("LAMPPOST_POWER")
    if forced in ("battery", "ac"):
        return forced == "battery"
    root = "/sys/class/power_supply"

    def read(supply, name):
        try:
            with open(os.path.join(root, supply, name), encoding="ascii", errors="replace") as fh:
                return fh.read().strip()
        except OSError:
            return ""

    try:
        supplies = os.listdir(root)
    except OSError:
        return False
    discharging = charger = False
    for supply in supplies:
        if read(supply, "scope") == "Device":
            continue
        if read(supply, "type") == "Battery":
            discharging = discharging or read(supply, "status") == "Discharging"
        else:
            charger = charger or read(supply, "online") == "1"
    return discharging and not charger


def saving(prefix):
    """Config > Power in <prefix>/lamppost-control.ini: on battery (the
    default), always or never."""
    mode = "battery"
    settings = configparser.ConfigParser(interpolation=None)
    try:
        settings.read(os.path.join(prefix, "lamppost-control.ini"), encoding="utf-8")
        mode = settings.get("Common", "savepower", fallback="battery")
    except (configparser.Error, OSError, UnicodeDecodeError):
        pass
    return mode == "always" or (mode != "never" and on_battery())
