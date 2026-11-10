//! lamppost-db's instances as the panel sees them.
//!
//! Everything is read straight from the instance folders - instance.ini, the
//! PID file and /proc - so a status poll never starts a program. Creating,
//! starting, backing up and so on is left to "lamppost db".
use crate::ini::Ini;
use crate::modules::{cmdline_contains, read_pid};
use crate::power;
use crate::settings::path;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Native,
    File,
    Container,
}

impl Kind {
    fn parse(text: &str) -> Kind {
        match text {
            "file" => Kind::File,
            "container" => Kind::Container,
            _ => Kind::Native,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Native => "native",
            Kind::File => "file",
            Kind::Container => "container",
        }
    }
}

/// What the panel needs to know about an engine; the rest is in its driver
/// (addons/db/engines/<key>.sh).
pub struct Engine {
    pub key: &'static str,
    pub label: &'static str,
    /// relative to the instance folder
    pidfile: &'static str,
    /// relative to the instance folder: this path must be in the server's
    /// command line, as lamppost-db checks it
    cmdline: &'static str,
    /// the main log file, relative to the instance folder
    log: &'static str,
    /// no web admin: Admin opens its shell in a terminal
    pub terminal_admin: bool,
}

pub const ENGINES: &[Engine] = &[
    Engine {
        key: "postgresql",
        label: "PostgreSQL",
        pidfile: "data/postmaster.pid",
        cmdline: "data",
        log: "logs/postgresql.log",
        terminal_admin: false,
    },
    Engine { key: "sqlite", label: "SQLite", pidfile: "", cmdline: "", log: "", terminal_admin: false },
    Engine {
        key: "mariadb",
        label: "MariaDB",
        pidfile: "run/mariadbd.pid",
        cmdline: "conf/my.cnf",
        log: "logs/mariadb.log",
        terminal_admin: false,
    },
    // container engines: their state comes from Podman (see spawn_container_watch)
    Engine {
        key: "valkey",
        label: "Valkey",
        pidfile: "run/valkey.pid",
        cmdline: "conf/lamppost.conf",
        log: "logs/valkey.log",
        terminal_admin: true,
    },
    Engine { key: "mysql", label: "MySQL", pidfile: "", cmdline: "", log: "logs/container.log", terminal_admin: false },
    Engine { key: "mongodb", label: "MongoDB", pidfile: "", cmdline: "", log: "logs/container.log", terminal_admin: true },
];

pub fn engine(key: &str) -> Option<&'static Engine> {
    ENGINES.iter().find(|e| e.key == key)
}

/// MySQL on macOS: Homebrew's mysql@8.4 runs natively (mysql-native.sh),
/// so its instances have "kind = native" and a PID file instead of a container.
const MYSQL_NATIVE: Engine = Engine {
    key: "mysql",
    label: "MySQL",
    pidfile: "run/mysqld.pid",
    cmdline: "conf/my.cnf",
    log: "logs/mysql.log",
    terminal_admin: false,
};

pub fn root() -> PathBuf {
    path("databases")
}

/// The rule lamppost-db applies: 2-31 characters, a-z, 0-9 and "-",
/// starting with a letter.
pub fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (2..=31).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// How to connect, as lamppost-db prints it.
pub fn conn_string(engine: &str, name: &str, port: Option<u16>) -> String {
    let port = port.map(|p| p.to_string()).unwrap_or_default();
    match engine {
        "postgresql" => format!("postgresql://postgres@127.0.0.1:{port}/postgres"),
        "mariadb" | "mysql" => format!("mysql://root@127.0.0.1:{port}/"),
        "mongodb" => format!("mongodb://127.0.0.1:{port}/"),
        "valkey" => format!("redis://127.0.0.1:{port}/0"),
        "sqlite" => root().join(name).join("data").join(format!("{name}.sqlite")).display().to_string(),
        _ => format!("127.0.0.1:{port}"),
    }
}

pub struct Instance {
    pub name: String,
    pub dir: PathBuf,
    pub engine: String,
    pub kind: Kind,
    pub port: Option<u16>,
    pub autostart: bool,
    pub version: String,
    pub last_backup: String,
    // live state
    pub pid: Option<i32>,
    /// a container engine's container is running
    pub up: bool,
    /// "Starting", "Stopping", "Backing up" ... while lamppost-db works on it
    pub busy: Option<&'static str>,
}

impl Instance {
    fn load(dir: &Path) -> Option<Instance> {
        let name = dir.file_name()?.to_string_lossy().to_string();
        if !valid_name(&name) {
            return None;
        }
        let file = dir.join("instance.ini");
        if !file.is_file() {
            return None;
        }
        let ini = Ini::load(&file);
        let get = |key: &str| ini.get("instance", key).unwrap_or("").to_string();
        Some(Instance {
            dir: dir.to_path_buf(),
            engine: get("engine"),
            kind: Kind::parse(&get("kind")),
            port: get("port").parse().ok(),
            autostart: ini.get_bool("instance", "autostart", false),
            version: get("version"),
            last_backup: get("last_backup"),
            pid: None,
            up: false,
            busy: None,
            name,
        })
    }

    pub fn label(&self) -> &str {
        engine(&self.engine).map(|e| e.label).unwrap_or(&self.engine)
    }

    pub fn running(&self) -> bool {
        self.pid.is_some() || self.up
    }

    /// running, stopped, or ready for a file database (it has no server)
    pub fn state(&self) -> &'static str {
        match (self.kind, self.running()) {
            (Kind::File, _) => "ready",
            (_, true) => "running",
            (_, false) => "stopped",
        }
    }

    pub fn conn_string(&self) -> String {
        conn_string(&self.engine, &self.name, self.port)
    }

    /// This instance's engine: the same key can run natively or in a container.
    fn engine_info(&self) -> Option<&'static Engine> {
        if self.engine == "mysql" && self.kind == Kind::Native {
            return Some(&MYSQL_NATIVE);
        }
        engine(&self.engine)
    }

    pub fn log_file(&self) -> Option<PathBuf> {
        self.engine_info().filter(|e| !e.log.is_empty()).map(|e| self.dir.join(e.log))
    }

    fn refresh(&mut self, containers: &HashSet<String>) {
        self.pid = None;
        self.up = self.kind == Kind::Container && containers.contains(&self.dir.display().to_string());
        let Some(engine) = self.engine_info() else { return };
        if engine.pidfile.is_empty() {
            return;
        }
        if let Some(pid) = read_pid(&self.dir.join(engine.pidfile))
            && cmdline_contains(pid, &self.dir.join(engine.cmdline).display().to_string())
        {
            self.pid = Some(pid);
        }
    }

    /// The panel's autostart switch writes instance.ini directly.
    pub fn set_autostart(&mut self, on: bool) -> std::io::Result<()> {
        let file = self.dir.join("instance.ini");
        let mut ini = Ini::load(&file);
        if !ini.has_section("instance") {
            return Err(std::io::Error::other("instance.ini is missing"));
        }
        ini.set("instance", "autostart", if on { "yes" } else { "no" });
        ini.save(&file)?;
        self.autostart = on;
        Ok(())
    }
}

/// Read the instance folders again, keeping what only the panel knows (busy).
/// `containers` holds the instance folders whose container runs.
pub fn refresh(instances: &mut Vec<Instance>, containers: &HashSet<String>) {
    let mut fresh: Vec<Instance> = std::fs::read_dir(root())
        .map(|dir| dir.flatten().filter_map(|entry| Instance::load(&entry.path())).collect())
        .unwrap_or_default();
    fresh.sort_by(|a, b| a.name.cmp(&b.name));
    for instance in &mut fresh {
        instance.busy = instances.iter().find(|old| old.name == instance.name).and_then(|old| old.busy);
        instance.refresh(containers);
    }
    *instances = fresh;
}

/// Disk space a folder takes, like du: allocated blocks, symlinks not followed.
fn disk_usage(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else { continue };
            total += meta.blocks() * 512;
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    total
}

/// Measures every instance folder on its own thread: at once, then every
/// 30 seconds (5 minutes on battery), or right away when poked (after a
/// create or a backup).
pub fn spawn_sizer(poke: crossbeam_channel::Receiver<()>, report: impl Fn(HashMap<String, u64>) + Send + 'static) {
    std::thread::Builder::new()
        .name("database-sizes".into())
        .spawn(move || {
            loop {
                let sizes: HashMap<String, u64> = std::fs::read_dir(root())
                    .map(|dir| {
                        dir.flatten()
                            .filter(|e| valid_name(&e.file_name().to_string_lossy()))
                            .map(|e| (e.file_name().to_string_lossy().to_string(), disk_usage(&e.path())))
                            .collect()
                    })
                    .unwrap_or_default();
                report(sizes);
                match poke.recv_timeout(power::pace(Duration::from_secs(30), Duration::from_secs(300))) {
                    Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .ok();
}

/// Which container instances run, asked from Podman every 5 seconds (30 on
/// battery), or right away when poked, after a start or stop - one "podman
/// ps" for all of them, and none at all while there is no container instance.
pub fn spawn_container_watch(
    poke: crossbeam_channel::Receiver<()>,
    report: impl Fn(HashSet<String>) + Send + 'static,
) {
    std::thread::Builder::new()
        .name("database-containers".into())
        .spawn(move || {
            let mut last: Option<HashSet<String>> = None;
            loop {
                let wanted = std::fs::read_dir(root())
                    .map(|dir| {
                        dir.flatten().any(|e| {
                            Ini::load(&e.path().join("instance.ini")).get("instance", "kind") == Some("container")
                        })
                    })
                    .unwrap_or(false);
                let running = if wanted { running_containers() } else { HashSet::new() };
                if last.as_ref() != Some(&running) {
                    report(running.clone());
                    last = Some(running);
                }
                match poke.recv_timeout(power::pace(Duration::from_secs(5), Duration::from_secs(30))) {
                    Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .ok();
}

/// The login name of this process's user, from the account database - not
/// from $USER, which can name someone else after su.
fn login_name() -> Option<String> {
    // SAFETY: getpwuid returns a pointer into static storage or NULL; the
    // name is copied out before anything else can call it on this thread
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() {
            return None;
        }
        Some(std::ffi::CStr::from_ptr((*entry).pw_name).to_string_lossy().into_owned())
    }
}

/// The instance folders of the running lamppost-db containers (their label).
fn running_containers() -> HashSet<String> {
    let mut command = std::process::Command::new("podman");
    // rootless Podman finds the user's sub-IDs by $USER
    if let Some(name) = login_name() {
        command.env("USER", name);
    }
    let output = command
        .args(["ps", "--filter", "label=lamppost.dir", "--format", "{{index .Labels \"lamppost.dir\"}}"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect(),
        _ => HashSet::new(),
    }
}

/// An engine as "lamppost db engines" reports it (for the New dialog).
#[derive(Clone)]
pub struct EngineInfo {
    pub key: String,
    pub label: String,
    pub kind: Kind,
    pub installed: bool,
    pub version: String,
    pub install: String,
    /// why it runs in a container, for the container engines
    pub note: String,
    pub next_port: Option<u16>,
}

/// Parses "lamppost db engines"; the panel's own order, known engines only.
pub fn parse_engines(text: &str) -> Vec<EngineInfo> {
    let ini = Ini::parse(text);
    ENGINES
        .iter()
        .filter(|e| ini.has_section(e.key))
        .map(|e| {
            let get = |key: &str| ini.get(e.key, key).unwrap_or("").to_string();
            EngineInfo {
                key: e.key.to_string(),
                label: get("label"),
                kind: Kind::parse(&get("kind")),
                installed: ini.get_bool(e.key, "installed", false),
                version: get("version"),
                install: get("install"),
                note: get("note"),
                next_port: get("next_port").parse().ok(),
            }
        })
        .collect()
}

/// 1536 -> "1.5 KB"
pub fn human_size(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 || value >= 10.0 {
        format!("{value:.0} {}", units[unit])
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

/// "2026-09-28T19:11:37+02:00" -> "today 19:11", "yesterday", "3 days ago"
pub fn when(iso: &str) -> Option<String> {
    let time = chrono::DateTime::parse_from_rfc3339(iso).ok()?.with_timezone(&chrono::Local);
    let days = (chrono::Local::now().date_naive() - time.date_naive()).num_days();
    Some(match days {
        ..=0 => format!("today {}", time.format("%H:%M")),
        1 => "yesterday".into(),
        2..=60 => format!("{days} days ago"),
        _ => time.format("%Y-%m-%d").to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("shop"));
        assert!(valid_name("a1-b"));
        assert!(!valid_name("a"));
        assert!(!valid_name("1shop"));
        assert!(!valid_name("Shop"));
        assert!(!valid_name("shop_db"));
        assert!(!valid_name(&"a".repeat(32)));
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(40 * 1024 * 1024), "40 MB");
    }

    #[test]
    fn engines_output() {
        let text = "[sqlite]\nlabel = SQLite\nkind = file\ninstalled = yes\nversion = 3.51\nnext_port = \n\n\
                    [postgresql]\nlabel = PostgreSQL\nkind = native\ninstalled = no\nnext_port = 5433\n";
        let engines = parse_engines(text);
        assert_eq!(engines.len(), 2);
        assert_eq!(engines[0].key, "postgresql");
        assert_eq!(engines[0].next_port, Some(5433));
        assert!(!engines[0].installed);
        assert!(engines[1].installed && engines[1].next_port.is_none());
    }
}
