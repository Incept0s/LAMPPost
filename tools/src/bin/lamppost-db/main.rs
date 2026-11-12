//! lamppost-db - LAMPPost's database instances (the lamppost-db addon), run
//! as "lamppost db". Each instance is one folder in
//! /opt/lamppost/databases/<name>/, runs as your user and listens on
//! 127.0.0.1 only. This was addons/db/bin/lamppost-db and its engines/*.sh;
//! tests/db.sh, tests/db-valkey.sh and tests/container/databases.sh hold it
//! to the same output.
mod engines;

use engines::{ENGINES, Engine, Inst};
use lamppost_tools::addon::{self, Addon, ini_get, ini_set, ini_true, install_hint, now_iso, now_stamp, valid_name};
use lamppost_tools::distro::Distro;
use lamppost_tools::process::{pid_is, read_pid};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

const USAGE: &str = r#"LAMPPost database instances (the lamppost-db addon), run as "lamppost db"

  lamppost db list                            all instances in a table
  lamppost db create <name> --engine <engine> [--port N] [--autostart]
  lamppost db start|stop|restart [name...]    no name: every instance
  lamppost db status [name]                   state as INI, for scripts
  lamppost db backup <name>                   into the instance's backups/
  lamppost db restore <name> [backup file]    the newest backup, or that one
  lamppost db remove <name>                   stop, then move to .trash/
  lamppost db shell <name>                    the engine's command-line client
  lamppost db admin <name>                    print the web admin address
  lamppost db engines                         engines, versions, next ports (INI)

Engines: postgresql, sqlite, mariadb, valkey (or "redis"), mysql and mongodb (both in Podman;
on macOS MySQL is Homebrew's mysql@8.4)
Each instance is one folder in /opt/lamppost/databases/<name>/, runs as your
user and listens on 127.0.0.1 only."#;

/// phpMyAdmin (LAMPPost's, for its own MariaDB) gets one server entry per
/// MariaDB instance: lamppost-db-servers.inc.php, loaded by config.inc.php.
const PMA_SERVERS_MARK: &str = "lamppost-db: server entries";

struct Db {
    a: Addon,
    addon_dir: String,
    d: Distro,
}

/// An instance with its engine.
struct Loaded {
    i: Inst,
    e: Engine,
}

fn usage() -> ! {
    println!("{USAGE}");
    std::process::exit(2);
}

fn main() {
    // like the shell: a reader that goes away ends the program quietly; and
    // databases, logs and backups are yours alone
    // SAFETY: called before any other thread exists
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::umask(0o077);
    }
    let (addon_dir, prefix) = addon::locate();
    let d = Distro::detect();
    for (name, value) in d.vars() {
        // SAFETY: the program has a single thread
        unsafe { std::env::set_var(name, value) };
    }
    let db = Db { a: Addon { root: format!("{prefix}/databases"), prefix, prog: "lamppost db" }, addon_dir, d };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();
    let code = match cmd {
        "list" => {
            if !rest.is_empty() {
                usage();
            }
            db.list()
        }
        "create" => db.create(&rest),
        "start" => db.start(&rest),
        "stop" => db.stop(&rest),
        "restart" => {
            db.stop(&rest);
            db.start(&rest)
        }
        "status" => {
            if rest.len() > 1 {
                usage();
            }
            db.status(&rest)
        }
        "backup" => db.backup(&rest),
        "restore" => db.restore(&rest),
        "remove" => db.remove(&rest),
        "shell" => db.shell(&rest),
        "admin" => db.admin(&rest),
        "engines" => {
            if !rest.is_empty() {
                usage();
            }
            db.engines()
        }
        _ => usage(),
    };
    std::process::exit(code);
}

impl Db {
    fn err(&self, message: &str) {
        self.a.err(message);
    }

    fn load_engine(&self, key: &str) -> Result<Engine, i32> {
        Engine::load(key, &self.d).map_err(|message| {
            self.err(&message);
            2
        })
    }

    fn inst(&self, name: &str) -> Inst {
        let dir = format!("{}/{name}", self.a.root);
        Inst { name: name.to_string(), ini: format!("{dir}/instance.ini"), dir, port: String::new() }
    }

    /// The instance and its driver; Err is the exit code (2 for a name that
    /// is not an instance).
    fn use_instance(&self, name: &str) -> Result<Loaded, i32> {
        let mut i = self.inst(name);
        if !valid_name(name) || !Path::new(&i.ini).is_file() {
            self.err(&format!("no database instance '{name}' (see: lamppost db list)"));
            return Err(2);
        }
        i.port = ini_get(&i.ini, "port");
        let e = self.load_engine(&ini_get(&i.ini, "engine"))?;
        Ok(Loaded { i, e })
    }

    fn not_installed(&self, e: &Engine) {
        let hint = install_hint(&self.d.family, &e.packages());
        if e.why.is_empty() {
            self.err(&format!("{} is not installed. Install it with: {hint}", e.label));
        } else {
            self.err(&format!("{} Podman is not installed. Install it with: {hint}", e.why));
        }
    }

    /// running, stopped or ready (file engines have no server)
    fn state(l: &Loaded) -> &'static str {
        if l.e.kind == "file" {
            "ready"
        } else if l.e.is_running(&l.i).is_some() {
            "running"
        } else {
            "stopped"
        }
    }

    /// The arguments, or every instance; an unknown name ends the program.
    fn names_or_all(&self, names: &[String]) -> Vec<String> {
        if names.is_empty() {
            return self.a.instances();
        }
        for n in names {
            if !(valid_name(n) && Path::new(&format!("{}/{n}/instance.ini", self.a.root)).is_file()) {
                self.err(&format!("no database instance '{n}' (see: lamppost db list)"));
                std::process::exit(2);
            }
        }
        names.to_vec()
    }

    fn yes_no(b: bool) -> &'static str {
        if b { "yes" } else { "no" }
    }

    // --- commands -----------------------------------------------------------------

    fn create(&self, args: &[String]) -> i32 {
        let (mut name, mut engine, mut port, mut autostart) = (String::new(), String::new(), String::new(), "no");
        let mut at = 0;
        while at < args.len() {
            let arg = &args[at];
            match arg.as_str() {
                "--engine" | "--port" => {
                    let value = args.get(at + 1).cloned().unwrap_or_default();
                    if arg == "--engine" {
                        engine = value;
                    } else {
                        port = value;
                    }
                    if at + 1 >= args.len() {
                        usage();
                    }
                    at += 2;
                }
                "--autostart" => {
                    autostart = "yes";
                    at += 1;
                }
                _ if arg.starts_with("--engine=") => {
                    engine = arg["--engine=".len()..].to_string();
                    at += 1;
                }
                _ if arg.starts_with("--port=") => {
                    port = arg["--port=".len()..].to_string();
                    at += 1;
                }
                _ if arg.starts_with('-') => {
                    self.err(&format!("unknown option {arg}"));
                    return 2;
                }
                _ => {
                    if !name.is_empty() {
                        usage();
                    }
                    name = arg.clone();
                    at += 1;
                }
            }
        }
        if name.is_empty() || engine.is_empty() {
            usage();
        }
        if !valid_name(&name) {
            self.err(&format!("invalid name '{name}': 2-31 characters, a-z, 0-9 and '-', starting with a letter"));
            return 2;
        }
        let e = match self.load_engine(&engine) {
            Ok(e) => e,
            Err(code) => return code,
        };
        if !e.available() {
            self.not_installed(&e);
            return 3;
        }
        let Some(_lock) = self.a.lock() else { return 1 };
        let mut i = self.inst(&name);
        if std::fs::symlink_metadata(&i.dir).is_ok() {
            self.err(&format!("an instance named '{name}' already exists"));
            return 1;
        }
        if e.kind == "file" {
            if !port.is_empty() {
                self.err(&format!("{} is a file, it has no port", e.label));
                return 2;
            }
        } else if !port.is_empty() {
            if let Err(why) = self.a.port_usable(&port, None) {
                self.err(&format!("port {port} cannot be used: {why}"));
                return 1;
            }
        } else {
            let base = e.base_port.unwrap_or(0);
            match self.a.next_port(base) {
                Some(p) => port = p.to_string(),
                None => {
                    self.err(&format!("no free port found from {base} upwards"));
                    return 1;
                }
            }
        }
        i.port = port.clone();
        let version = e.version(Some(&i));
        let folders: &[&str] = if e.kind == "file" { &["data", "backups"] } else { &["conf", "data", "logs", "run", "backups"] };
        for f in folders {
            if std::fs::create_dir_all(format!("{}/{f}", i.dir)).is_err() {
                return 1;
            }
        }
        let mut ini = format!(
            "[instance]\nengine = {}\nkind = {}\nport = {port}\nautostart = {autostart}\ncreated = {}\nversion = {version}\n",
            e.key,
            e.kind,
            now_iso()
        );
        for line in e.extra_ini(&i) {
            ini.push_str(&line);
            ini.push('\n');
        }
        if std::fs::write(&i.ini, ini).is_err() {
            return 1;
        }
        let shown_port = if port.is_empty() { String::new() } else { format!(", port {port}") };
        println!("Creating {name} ({} {version}{shown_port})", e.label);
        if !e.init(&i) {
            let target = self.a.trash(&name).unwrap_or_default();
            self.err(&format!("initialisation failed; the incomplete instance was moved to {target}"));
            return 1;
        }
        if e.key == "mariadb" {
            self.phpmyadmin_servers();
        }
        println!("Ready. Connection: {}", e.conn(&i));
        if e.kind != "file" {
            println!("Start it with: lamppost db start {name}");
        }
        0
    }

    fn start(&self, names: &[String]) -> i32 {
        let mut rc = 0;
        for n in self.names_or_all(names) {
            let Ok(l) = self.use_instance(&n) else {
                rc = 1;
                continue;
            };
            if l.e.kind == "file" {
                println!("{n}: {} has no server - nothing to start", l.e.label);
                continue;
            }
            if l.e.is_running(&l.i).is_some() {
                println!("{n} is already running");
                continue;
            }
            if !l.e.available() {
                self.not_installed(&l.e);
                rc = 3;
                continue;
            }
            if addon::listening_ports().iter().any(|p| p.to_string() == l.i.port) {
                self.err(&format!("{n}: port {} is already in use by another program", l.i.port));
                if rc != 3 {
                    rc = 1;
                }
                continue;
            }
            println!("Starting {n} ({}, port {})...", l.e.label, l.i.port);
            if !l.e.start(&l.i) {
                self.err(&format!("{n} failed to start - see {}/logs/", l.i.dir));
                if rc != 3 {
                    rc = 1;
                }
            }
        }
        rc
    }

    fn stop(&self, names: &[String]) -> i32 {
        let mut rc = 0;
        for n in self.names_or_all(names) {
            let Ok(l) = self.use_instance(&n) else {
                rc = 1;
                continue;
            };
            if l.e.kind == "file" {
                if !names.is_empty() {
                    println!("{n}: {} has no server - nothing to stop", l.e.label);
                }
                continue;
            }
            if l.e.is_running(&l.i).is_none() {
                continue;
            }
            println!("Stopping {n}...");
            if !l.e.stop(&l.i) {
                self.err(&format!("{n} failed to stop"));
                rc = 1;
            }
        }
        rc
    }

    fn status(&self, names: &[String]) -> i32 {
        for n in self.names_or_all(names) {
            let Ok(l) = self.use_instance(&n) else { continue };
            let pid = l.e.is_running(&l.i).unwrap_or_default();
            println!("[{n}]");
            println!("engine = {}", l.e.key);
            println!("kind = {}", l.e.kind);
            println!("port = {}", l.i.port);
            println!("state = {}", Self::state(&l));
            println!("pid = {pid}");
            println!("version = {}", ini_get(&l.i.ini, "version"));
            println!("installed = {}", Self::yes_no(l.e.available()));
            println!("autostart = {}", Self::yes_no(ini_true(&l.i.ini, "autostart")));
            println!("last_backup = {}", ini_get(&l.i.ini, "last_backup"));
            println!("conn = {}", l.e.conn(&l.i));
            println!();
        }
        0
    }

    fn list(&self) -> i32 {
        let names = self.a.instances();
        if names.is_empty() {
            println!("No database instances. Create one with: lamppost db create <name> --engine <engine>");
            println!("Engines: {}", ENGINES.join(" "));
            return 0;
        }
        println!("{:<20} {:<11} {:<6} {:<8} {:<9} LAST BACKUP", "NAME", "ENGINE", "PORT", "STATE", "AUTOSTART");
        for n in names {
            let Ok(l) = self.use_instance(&n) else { continue };
            let backup: String = ini_get(&l.i.ini, "last_backup").chars().take(16).map(|c| if c == 'T' { ' ' } else { c }).collect();
            let port = if l.i.port.is_empty() { "-" } else { &l.i.port };
            println!(
                "{n:<20} {:<11} {port:<6} {:<8} {:<9} {backup}",
                l.e.key,
                Self::state(&l),
                Self::yes_no(ini_true(&l.i.ini, "autostart"))
            );
        }
        0
    }

    /// Starts a stopped server for a backup or restore; true when it did.
    fn start_for(&self, l: &Loaded, what: &str) -> Result<bool, i32> {
        if l.e.kind != "file" && l.e.is_running(&l.i).is_none() {
            println!("Starting {} for the {what}...", l.i.name);
            if !l.e.start(&l.i) {
                self.err(&format!("{} failed to start - see {}/logs/", l.i.name, l.i.dir));
                return Err(1);
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn backup(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let l = match self.use_instance(&args[0]) {
            Ok(l) => l,
            Err(code) => return code,
        };
        if !l.e.available() {
            self.not_installed(&l.e);
            return 3;
        }
        // a stopped server is started for the backup and stopped again afterwards
        let started = match self.start_for(&l, "backup") {
            Ok(s) => s,
            Err(code) => return code,
        };
        let mut rc = 0;
        let _ = std::fs::create_dir_all(format!("{}/backups", l.i.dir));
        match l.e.backup(&l.i, &format!("{}/backups/{}-{}", l.i.dir, l.i.name, now_stamp())) {
            Some(file) => {
                ini_set(&l.i.ini, "last_backup", &now_iso());
                println!("Backup written: {file}");
            }
            None => {
                self.err(&format!("backup of {} failed", l.i.name));
                rc = 1;
            }
        }
        if started {
            println!("Stopping {} again...", l.i.name);
            if !l.e.stop(&l.i) {
                rc = 1;
            }
        }
        rc
    }

    /// The newest backup in the instance's backups/ - a real one, not the
    /// copy a restore makes of the state before it (those can be named).
    fn newest_backup(dir: &str) -> Option<String> {
        let mut names: Vec<String> = std::fs::read_dir(format!("{dir}/backups"))
            .ok()?
            .flatten()
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !n.starts_with('.') && !n.contains("-before-restore."))
            .collect();
        names.sort();
        let mut newest: Option<(String, std::time::SystemTime)> = None;
        for n in names {
            let path = format!("{dir}/backups/{n}");
            let Ok(time) = std::fs::metadata(&path).and_then(|m| m.modified()) else { continue };
            if newest.as_ref().is_none_or(|(_, t)| time > *t) {
                newest = Some((path, time));
            }
        }
        newest.map(|(p, _)| p)
    }

    /// Restoring replaces what is there, so the current state is backed up
    /// first: a wrong restore is undone by restoring that one.
    fn restore(&self, args: &[String]) -> i32 {
        if args.is_empty() || args.len() > 2 {
            usage();
        }
        let l = match self.use_instance(&args[0]) {
            Ok(l) => l,
            Err(code) => return code,
        };
        if !l.e.available() {
            self.not_installed(&l.e);
            return 3;
        }
        let name = &l.i.name;
        let mut file = args.get(1).cloned().unwrap_or_default();
        if file.is_empty() {
            match Self::newest_backup(&l.i.dir) {
                Some(f) => file = f,
                None => {
                    self.err(&format!("{name} has no backups yet (make one with: lamppost db backup {name})"));
                    return 1;
                }
            }
        }
        if !Path::new(&file).is_file() {
            self.err(&format!("no backup file {file}"));
            return 1;
        }
        let path = std::path::PathBuf::from(&file);
        let absolute = if path.is_absolute() {
            addon::normalize(&path)
        } else {
            let cwd = std::env::var_os("PWD")
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_default();
            addon::normalize(&cwd.join(path))
        };
        let file = absolute.to_string_lossy().into_owned();
        let base = absolute.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let started = match self.start_for(&l, "restore") {
            Ok(s) => s,
            Err(code) => return code,
        };
        println!("Backing up the current state first...");
        let Some(before) = l.e.backup(&l.i, &format!("{}/backups/{name}-{}-before-restore", l.i.dir, now_stamp())) else {
            self.err("the safety backup failed - nothing was restored");
            return 1;
        };
        let before_base = Path::new(&before).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        println!("Restoring {base}...");
        let mut rc = 0;
        if l.e.restore(&l.i, &file) {
            println!("Restored {name} from {base}. The state before is in {before_base}.");
        } else {
            self.err(&format!("restoring {name} failed; the state before is in {before}"));
            rc = 1;
        }
        if started {
            println!("Stopping {name} again...");
            if !l.e.stop(&l.i) {
                rc = 1;
            }
        }
        rc
    }

    fn remove(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let l = match self.use_instance(&args[0]) {
            Ok(l) => l,
            Err(code) => return code,
        };
        let Some(_lock) = self.a.lock() else { return 1 };
        let name = &l.i.name;
        if l.e.kind != "file" && l.e.is_running(&l.i).is_some() {
            println!("Stopping {name}...");
            if !l.e.stop(&l.i) {
                self.err(&format!("{name} failed to stop - nothing was moved"));
                return 1;
            }
        }
        let Some(target) = self.a.trash(name) else {
            self.err(&format!("could not move {} to the trash", l.i.dir));
            return 1;
        };
        if l.e.key == "mariadb" {
            self.phpmyadmin_servers();
        }
        println!("Removed {name}. Its data is kept in {target} - delete that folder to free the space.");
        0
    }

    fn shell(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let l = match self.use_instance(&args[0]) {
            Ok(l) => l,
            Err(code) => return code,
        };
        self.shell_of(&l)
    }

    fn shell_of(&self, l: &Loaded) -> i32 {
        if !l.e.available() {
            self.not_installed(&l.e);
            return 3;
        }
        let name = &l.i.name;
        if l.e.kind != "file" && l.e.is_running(&l.i).is_none() {
            self.err(&format!("{name} is not running (start it with: lamppost db start {name})"));
            return 1;
        }
        let words = l.e.shell(&l.i);
        let mut command = Command::new(&words[0]);
        command.args(&words[1..]);
        if let Some((key, value)) = l.e.shell_env() {
            command.env(key, value);
        }
        let e = command.exec();
        eprintln!("lamppost db: {}: {e}", words[0]);
        126
    }

    fn engines(&self) -> i32 {
        for key in ENGINES {
            let Ok(e) = self.load_engine(key) else { continue };
            println!("[{key}]");
            println!("label = {}", e.label);
            println!("kind = {}", e.kind);
            if e.available() {
                println!("installed = yes");
                println!("version = {}", e.version(None));
            } else {
                println!("installed = no");
                println!("version = ");
            }
            println!("install = {}", install_hint(&self.d.family, &e.packages()));
            println!("note = {}", e.why);
            match e.base_port {
                Some(base) if e.kind != "file" => {
                    println!("next_port = {}", self.a.next_port(base).map(|p| p.to_string()).unwrap_or_default());
                }
                _ => println!("next_port = "),
            }
            println!();
        }
        0
    }

    // --- web admin --------------------------------------------------------------

    fn apache_running(&self) -> bool {
        let p = &self.a.prefix;
        pid_is(&read_pid(Path::new(&format!("{p}/apache/logs/httpd.pid"))), &format!("{p}/apache/conf/httpd.conf"))
    }

    /// Adminer runs in LAMPPost's Apache. htdocs/adminer/index.php is
    /// LAMPPost's own small page that loads Adminer and logs in to an
    /// instance by name.
    fn admin_adminer(&self, l: &Loaded) -> i32 {
        let p = &self.a.prefix;
        let shim = format!("{p}/htdocs/adminer/index.php");
        if !self.apache_running() {
            self.err("Adminer runs in LAMPPost's Apache, which is not running (start it with: lamppost start apache)");
            return 1;
        }
        let php = if self.d.php_bin.is_empty() { "php" } else { &self.d.php_bin };
        let modules = Command::new(php).arg("-m").stderr(Stdio::null()).output().map(|o| o.stdout).unwrap_or_default();
        let has_ext = String::from_utf8_lossy(&modules).lines().any(|m| m.eq_ignore_ascii_case(l.e.php_ext));
        if !has_ext {
            self.err(&format!(
                "PHP has no {} support yet. Install it with: {}, then restart Apache",
                l.e.label,
                install_hint(&self.d.family, &l.e.php_package)
            ));
            return 3;
        }
        if !Path::new(&format!("{p}/htdocs/adminer/adminer.php")).is_file()
            && !Path::new("/usr/share/adminer/adminer.php").is_file()
        {
            if self.d.family == "deb" {
                self.err("Adminer is not installed. Install it with: sudo apt install adminer");
            } else {
                self.err(&format!(
                    "Adminer is not packaged for this distribution. Download adminer.php from https://www.adminer.org/ and save it as {p}/htdocs/adminer/adminer.php"
                ));
            }
            return 3;
        }
        let ours = std::fs::read(format!("{}/adminer/index.php", self.addon_dir)).unwrap_or_default();
        let there = std::fs::read(&shim).ok();
        if let Some(there) = &there
            && !there.windows(b"lamppost-db adminer shim".len()).any(|w| w == b"lamppost-db adminer shim")
        {
            self.err(&format!("{shim} is not LAMPPost's; move it elsewhere so LAMPPost can put its Adminer page there"));
            return 1;
        }
        if there.as_deref() != Some(ours.as_slice()) {
            let _ = std::fs::create_dir_all(format!("{p}/htdocs/adminer"));
            let _ = std::fs::remove_file(&shim);
            let written = std::fs::write(&shim, &ours)
                .and_then(|()| std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o644)));
            if let Err(e) = written {
                self.err(&format!("{shim}: {e}"));
                return 1;
            }
        }
        println!("http://localhost/adminer/?lamppost={}", l.i.name);
        0
    }

    /// Rewrites phpMyAdmin's server entries from the instance.ini files.
    fn phpmyadmin_servers(&self) -> bool {
        let p = &self.a.prefix;
        let conf = format!("{p}/phpMyAdmin/config.inc.php");
        let servers = format!("{p}/phpMyAdmin/lamppost-db-servers.inc.php");
        let Ok(text) = std::fs::read(&conf) else { return true }; // phpMyAdmin is not set up here
        // installations from before lamppost-db do not load the file yet
        if !text.windows(PMA_SERVERS_MARK.len()).any(|w| w == PMA_SERVERS_MARK.as_bytes()) {
            let appended = std::fs::OpenOptions::new().append(true).open(&conf).and_then(|mut f| {
                use std::io::Write;
                f.write_all(
                    b"\n/* lamppost-db: server entries for its MariaDB instances (added by lamppost db) */\nif (is_readable(__DIR__ . '/lamppost-db-servers.inc.php')) {\n    include __DIR__ . '/lamppost-db-servers.inc.php';\n}\n",
                )
            });
            if appended.is_err() {
                return false;
            }
        }
        let root = &self.a.root;
        let mut out = format!(
            "<?php\n/*\n * lamppost-db: one phpMyAdmin server per MariaDB instance, generated from\n * the instance.ini files in {root} whenever an instance is created or\n * removed. Do not edit - it is rewritten. Select one with ?server=<name> (lamppost-db)\n */\n"
        );
        for n in self.a.instances() {
            if ini_get(&format!("{root}/{n}/instance.ini"), "engine") != "mariadb" {
                continue;
            }
            out.push_str(&format!(
                "$cfg['Servers'][] = [\n    'verbose' => '{n} (lamppost-db)',\n    'host' => 'localhost',\n    'connect_type' => 'socket',\n    'socket' => '{root}/{n}/run/mysqld.sock',\n    'auth_type' => 'config',\n    'user' => 'root',\n    'password' => '',\n    'AllowNoPassword' => true,\n];\n"
            ));
        }
        addon::replace_file(&servers, &out, 0o644)
    }

    fn admin_phpmyadmin(&self, l: &Loaded) -> i32 {
        if !self.apache_running() {
            self.err("phpMyAdmin runs in LAMPPost's Apache, which is not running (start it with: lamppost start apache)");
            return 1;
        }
        if !Path::new(&format!("{}/phpMyAdmin/config.inc.php", self.a.prefix)).is_file() {
            self.err(&format!("phpMyAdmin is not set up in {} (run: lamppost install apache)", self.a.prefix));
            return 3;
        }
        if !self.phpmyadmin_servers() {
            return 1;
        }
        // phpMyAdmin selects a server by its name (its FAQ 4.8)
        println!("http://localhost/phpmyadmin/?server={}%20%28lamppost-db%29", l.i.name);
        0
    }

    fn admin(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let l = match self.use_instance(&args[0]) {
            Ok(l) => l,
            Err(code) => return code,
        };
        match l.e.admin {
            "adminer" => self.admin_adminer(&l),
            "phpmyadmin" => self.admin_phpmyadmin(&l),
            "terminal" => self.shell_of(&l),
            _ => {
                self.err(&format!("{} has no web admin; use: lamppost db shell {}", l.e.label, l.i.name));
                1
            }
        }
    }
}
