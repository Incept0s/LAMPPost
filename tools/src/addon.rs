//! What LAMPPost's addons (lamppost-db and lamppost-node) share - this was
//! src/addon-lib.sh.
//!
//! An instance is one folder, <root>/<name>/, and its instance.ini is the
//! single source of truth for it: a plain INI file with one [instance]
//! section, "key = value" lines and lower-case keys - the format the control
//! panel's ini.rs reads.
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Ports of LAMPPost's own modules: never handed out to an instance.
pub const RESERVED_PORTS: [u32; 7] = [21, 25, 80, 443, 3306, 8005, 8080];

/// One addon's view: the prefix, the folder of its instances, and the name
/// used in messages ("lamppost db").
pub struct Addon {
    pub prefix: String,
    pub root: String,
    pub prog: &'static str,
}

/// Where an addon program runs from: <prefix>/addons/<addon>/bin/<program>,
/// as it was called (a package links the addon into the prefix, so the
/// real path would lead elsewhere). Returns (addon folder, prefix).
pub fn locate() -> (String, String) {
    let arg0 = std::env::args_os().next().map(PathBuf::from).unwrap_or_default();
    let mut program = if arg0.components().count() > 1 {
        arg0
    } else {
        // started through $PATH
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).map(|d| d.join(&arg0)).find(|f| f.is_file()).unwrap_or(arg0.clone()))
            .unwrap_or(arg0)
    };
    if program.is_relative() {
        let cwd = std::env::var_os("PWD")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        program = cwd.join(program);
    }
    let addon = normalize(&program.join("../.."));
    let prefix = normalize(&addon.join("../.."));
    (addon.to_string_lossy().into_owned(), prefix.to_string_lossy().into_owned())
}

/// "a/b/../c" -> "a/c", without looking at the file system (as `cd` and
/// `pwd` do in the shell).
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// Instance names: lower case, start with a letter, 2 to 31 characters. They
/// become folder names, container names and host names, so nothing else.
pub fn valid_name(name: &str) -> bool {
    let b = name.as_bytes();
    (2..=31).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b[1..].iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// The command that installs these packages here.
pub fn install_hint(family: &str, packages: &str) -> String {
    match family {
        "brew" => format!("brew install {packages}"),
        "deb" => format!("sudo apt install {packages}"),
        _ => format!("sudo dnf install {packages}"),
    }
}

// --- instance.ini --------------------------------------------------------------

/// The value of the first "<key> = value" line, or "".
pub fn ini_get(file: &str, key: &str) -> String {
    let Ok(bytes) = std::fs::read(file) else { return String::new() };
    for line in String::from_utf8_lossy(&bytes).split('\n') {
        let line = line.trim_start_matches([' ', '\t']);
        let Some(rest) = line.strip_prefix(key) else { continue };
        let rest = rest.trim_start_matches([' ', '\t']);
        if let Some(value) = rest.strip_prefix('=') {
            return value.trim_start_matches([' ', '\t']).trim_end_matches([' ', '\t', '\r']).to_string();
        }
    }
    String::new()
}

/// Replaces the key or appends it.
pub fn ini_set(file: &str, key: &str, value: &str) -> bool {
    if !Path::new(file).is_file() && std::fs::write(file, "[instance]\n").is_err() {
        return false;
    }
    let Ok(bytes) = std::fs::read(file) else { return false };
    let text = String::from_utf8_lossy(&bytes);
    let mut out = String::new();
    let mut done = false;
    let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
    for line in lines.iter().filter(|_| !text.is_empty()) {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let is_key = trimmed
            .strip_prefix(key)
            .is_some_and(|rest| rest.trim_start_matches([' ', '\t']).starts_with('='));
        if !done && is_key {
            out.push_str(&format!("{key} = {value}\n"));
            done = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !done {
        out.push_str(&format!("{key} = {value}\n"));
    }
    replace_file(file, &out, 0o600)
}

/// yes/true/1/on (the panel writes either style).
pub fn ini_true(file: &str, key: &str) -> bool {
    matches!(ini_get(file, key).to_lowercase().as_str(), "yes" | "true" | "1" | "on")
}

/// Writes a file next to `path` and renames it over it (as mktemp + mv).
pub fn replace_file(path: &str, text: &str, mode: u32) -> bool {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    for _ in 0..100 {
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let tmp = format!("{path}.{:06x}", (stamp ^ (std::process::id() << 8) ^ n) & 0xFF_FFFF);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp) {
            Ok(mut file) => {
                let written = file.write_all(text.as_bytes()).is_ok()
                    && std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(mode)).is_ok()
                    && std::fs::rename(&tmp, path).is_ok();
                if !written {
                    let _ = std::fs::remove_file(&tmp);
                }
                return written;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    false
}

impl Addon {
    pub fn err(&self, message: &str) {
        eprintln!("{}: {message}", self.prog);
    }

    /// The instance.ini files of both addons, folder by folder.
    fn all_instance_files(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for kind in ["databases", "apps"] {
            for name in sorted_dirs(&format!("{}/{kind}", self.prefix)) {
                let file = format!("{}/{kind}/{name}/instance.ini", self.prefix);
                if Path::new(&file).is_file() {
                    out.push((name, file));
                }
            }
        }
        out
    }

    /// Which instance (of either addon, running or not) has this port?
    pub fn port_owner(&self, port: &str, ignore: &str) -> Option<String> {
        self.all_instance_files()
            .into_iter()
            .filter(|(name, _)| name != ignore)
            .find(|(_, file)| ini_get(file, "port") == port)
            .map(|(name, _)| name)
    }

    /// Can a new instance use this port? Err is the reason.
    pub fn port_usable(&self, port: &str, listening: Option<&[u32]>) -> Result<(), String> {
        let number = if !port.is_empty() && port.bytes().all(|c| c.is_ascii_digit()) {
            port.trim_start_matches('0').parse::<u64>().unwrap_or(0)
        } else {
            0
        };
        if !(1..=65535).contains(&number) {
            return Err("not a valid port number".into());
        }
        if RESERVED_PORTS.iter().any(|p| p.to_string() == port) {
            return Err("reserved for LAMPPost's own modules".into());
        }
        if let Some(owner) = self.port_owner(port, "") {
            return Err(format!("already assigned to instance '{owner}'"));
        }
        let listening: Vec<u32> = match listening {
            Some(l) => l.to_vec(),
            None => listening_ports(),
        };
        if listening.iter().any(|p| p.to_string() == port) {
            return Err("in use by another program right now".into());
        }
        Ok(())
    }

    /// The ports in every instance.ini of both addons.
    pub fn assigned_ports(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (_, file) in self.all_instance_files() {
            let Ok(bytes) = std::fs::read(&file) else { continue };
            for line in String::from_utf8_lossy(&bytes).split('\n') {
                let line = line.trim_start_matches([' ', '\t']);
                let Some(rest) = line.strip_prefix("port") else { continue };
                let rest = rest.trim_start_matches([' ', '\t']);
                if let Some(value) = rest.strip_prefix('=') {
                    let value = value.trim_start_matches([' ', '\t']).trim_end_matches([' ', '\t', '\r']);
                    if !value.is_empty() {
                        out.push(value.to_string());
                    }
                }
            }
        }
        out
    }

    /// The first usable port from `base` upwards.
    pub fn next_port(&self, base: u32) -> Option<u32> {
        // everything that rules a port out, gathered once: ports of other
        // instances, LAMPPost's own and what listens right now
        let mut taken: Vec<u32> = self.assigned_ports().iter().filter_map(|p| p.parse().ok()).collect();
        taken.extend(RESERVED_PORTS);
        taken.extend(listening_ports());
        (base..=65535).find(|p| !taken.contains(p))
    }

    /// Serialises create and remove, so two runs never pick one port. The
    /// lock lasts as long as the returned file is open.
    pub fn lock(&self) -> Option<std::fs::File> {
        std::fs::create_dir_all(&self.root).ok()?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(format!("{}/.lock", self.root))
            .ok()?;
        use std::os::fd::AsRawFd;
        for _ in 0..150 {
            // SAFETY: the descriptor belongs to `file`, which stays open
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Some(file);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        self.err("another lamppost command is still running");
        None
    }

    /// Every <root>/*/instance.ini (any folder name).
    pub fn instance_files(&self) -> Vec<String> {
        sorted_dirs(&self.root)
            .into_iter()
            .map(|n| format!("{}/{n}/instance.ini", self.root))
            .filter(|f| Path::new(f).is_file())
            .collect()
    }

    /// The names of all instances.
    pub fn instances(&self) -> Vec<String> {
        sorted_dirs(&self.root)
            .into_iter()
            .filter(|n| valid_name(n) && Path::new(&format!("{}/{n}/instance.ini", self.root)).is_file())
            .collect()
    }

    /// Removing never deletes: the folder moves to <root>/.trash/<name>-<time>.
    pub fn trash(&self, name: &str) -> Option<String> {
        std::fs::create_dir_all(format!("{}/.trash", self.root)).ok()?;
        let mut target = format!("{}/.trash/{name}-{}", self.root, chrono::Local::now().format("%Y%m%d-%H%M%S"));
        if std::fs::symlink_metadata(&target).is_ok() {
            target = format!("{target}-{}", std::process::id());
        }
        std::fs::rename(format!("{}/{name}", self.root), &target).ok()?;
        Some(target)
    }
}

/// The folders in a folder (not hidden ones), sorted - a shell's `*/`.
pub fn sorted_dirs(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| !n.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

pub fn listening_ports() -> Vec<u32> {
    crate::process::listening_ports().into_iter().map(u32::from).collect()
}

/// Server logs are only ever appended to; at start a log over 5 MB moves to
/// <log>.1 (replacing the one before), so a long-lived instance stays small.
pub fn rotate_log(file: &str) {
    if std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() > 5 * 1024 * 1024) {
        let _ = std::fs::rename(file, format!("{file}.1"));
    }
}

/// `date -Iseconds`
pub fn now_iso() -> String {
    chrono::Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string()
}

/// `date +%Y%m%d-%H%M%S`
pub fn now_stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for n in ["shop", "a1", "my-db", "abcdefghijklmnopqrstuvwxyz01234"] {
            assert!(valid_name(n), "{n}");
        }
        for n in ["", "a", "Shop", "1db", "my_db", "abcdefghijklmnopqrstuvwxyz012345"] {
            assert!(!valid_name(n), "{n}");
        }
    }

    #[test]
    fn ini_files() {
        let dir = std::env::temp_dir().join(format!("lamppost-addon-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("instance.ini").to_string_lossy().into_owned();
        std::fs::write(&file, "[instance]\n  port\t= 5432 \r\nportx = 1\nengine=postgresql\n").unwrap();
        assert_eq!(ini_get(&file, "port"), "5432");
        assert_eq!(ini_get(&file, "engine"), "postgresql");
        assert_eq!(ini_get(&file, "missing"), "");
        assert!(ini_set(&file, "port", "5433"));
        assert!(ini_set(&file, "last_backup", "now"));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "[instance]\nport = 5433\nportx = 1\nengine=postgresql\nlast_backup = now\n"
        );
        std::fs::write(&file, "[instance]\nautostart = Yes\n").unwrap();
        assert!(ini_true(&file, "autostart"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn paths() {
        assert_eq!(normalize(Path::new("/opt/lamppost/addons/db/bin/x/../..")), PathBuf::from("/opt/lamppost/addons/db"));
        assert_eq!(normalize(Path::new("/opt/lamppost/addons/db/../..")), PathBuf::from("/opt/lamppost"));
    }
}
