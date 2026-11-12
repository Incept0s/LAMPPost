//! The engine drivers of lamppost-db - these were addons/db/engines/*.sh.
//!
//! PostgreSQL, MariaDB and Valkey are the distribution's servers, one per
//! instance, as your user; SQLite is a file; MySQL and MongoDB run their
//! official images in rootless Podman (MySQL on macOS: Homebrew's
//! mysql@8.4), because no distribution package can be used for them.
use lamppost_tools::addon::{ini_get, ini_set, rotate_log};
use lamppost_tools::distro::{self, Distro, executable};
use lamppost_tools::process::{self, detach, pid_alive, pid_is, read_pid};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

pub const ENGINES: [&str; 6] = ["postgresql", "sqlite", "mariadb", "valkey", "mysql", "mongodb"];

/// The instance an engine works on.
pub struct Inst {
    pub name: String,
    pub dir: String,
    pub ini: String,
    pub port: String,
}

enum Which {
    Postgresql,
    Sqlite,
    Mariadb,
    Valkey,
    /// macOS: Homebrew's mysql@8.4
    MysqlNative { bindir: String },
    Container { image: &'static str, version_env: &'static str, data: &'static str, mysql: bool },
}

pub struct Engine {
    pub key: &'static str,
    pub label: String,
    /// native, file or container
    pub kind: &'static str,
    pub base_port: Option<u32>,
    /// adminer, phpmyadmin, terminal or ""
    pub admin: &'static str,
    pub php_ext: &'static str,
    pub php_package: String,
    /// shown when it is not installed
    pub why: String,
    which: Which,
    d: Distro,
}

fn sleep(seconds: f64) {
    std::thread::sleep(Duration::from_secs_f64(seconds));
}

/// A file written fresh, as `cat > file`.
fn write(path: &str, text: &str) -> bool {
    match std::fs::write(path, text) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("lamppost db: {path}: {e}");
            false
        }
    }
}

fn status(command: &mut Command) -> bool {
    match command.status() {
        Ok(s) => s.success(),
        Err(e) => {
            eprintln!("lamppost db: {}: {e}", command.get_program().to_string_lossy());
            false
        }
    }
}

fn quiet(command: &mut Command) -> bool {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn stdout_of(command: &mut Command) -> String {
    command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// A file opened for writing (truncated), twice: for stdout and stderr.
fn log_twice(path: &str, append: bool) -> Option<(std::fs::File, std::fs::File)> {
    let file = std::fs::OpenOptions::new().write(true).create(true).append(append).truncate(!append).open(path).ok()?;
    Some((file.try_clone().ok()?, file))
}

/// `a | b > file` (or `a | b` when `out` is None), both must succeed.
fn pipe(a: &mut Command, b: &mut Command, out: Option<&str>) -> bool {
    let first = a.stdout(Stdio::piped()).spawn();
    let Ok(mut first) = first else {
        eprintln!("lamppost db: {}: cannot run", a.get_program().to_string_lossy());
        return false;
    };
    let Some(stdout) = first.stdout.take() else { return false };
    b.stdin(Stdio::from(stdout));
    if let Some(out) = out {
        match std::fs::File::create(out) {
            Ok(f) => {
                b.stdout(f);
            }
            Err(e) => {
                eprintln!("lamppost db: {out}: {e}");
                let _ = first.kill();
                let _ = first.wait();
                return false;
            }
        }
    }
    let second = b.spawn();
    let second_ok = match second {
        Ok(mut child) => child.wait().is_ok_and(|s| s.success()),
        Err(e) => {
            eprintln!("lamppost db: {}: {e}", b.get_program().to_string_lossy());
            let _ = first.kill();
            false
        }
    };
    let first_ok = first.wait().is_ok_and(|s| s.success());
    first_ok && second_ok
}

/// sed -n 's/<prefix>\([0-9][0-9.]*\).*/\1/p' on the last match of `marker`
/// in the first line that has one ("Ver ", " v=").
fn version_after(text: &str, marker: &str) -> String {
    for line in text.lines() {
        if let Some(at) = line.rfind(marker) {
            let rest = &line[at + marker.len()..];
            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                let n = rest.bytes().take_while(|c| c.is_ascii_digit() || *c == b'.').count();
                return rest[..n].to_string();
            }
        }
    }
    String::new()
}

/// Waits for a process started here: true once `ready` holds, false when
/// it exits first (`gone`) or the time is up (`late`).
fn wait_started(mut child: Child, seconds: u32, ready: impl Fn() -> bool, gone: &str, late: &str) -> bool {
    for _ in 0..seconds * 5 {
        if ready() {
            return true;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            eprintln!("{gone}");
            return false;
        }
        sleep(0.2);
    }
    eprintln!("{late}");
    false
}

/// SIGTERM, then wait for the process to go: a clean shutdown.
fn term_and_wait(pid: &str, seconds: u32) -> Option<bool> {
    if let Err(e) = process::signal(pid, libc::SIGTERM) {
        eprintln!("lamppost db: kill: {e}");
        return None;
    }
    for _ in 0..seconds * 5 {
        if !pid_alive(pid) {
            return Some(true);
        }
        sleep(0.2);
    }
    Some(false)
}

fn podman() -> Command {
    // Rootless Podman finds the user's sub-IDs (/etc/subuid) by $USER. When
    // that names someone else (su without "-", some service environments),
    // it maps a single ID and fails with "are all the IDs mapped ...?".
    let mut c = Command::new("podman");
    // SAFETY: getuid() has no preconditions
    c.env("USER", process::user_name(unsafe { libc::getuid() }));
    c
}

impl Engine {
    pub fn load(key: &str, d: &Distro) -> Result<Engine, String> {
        // Valkey is the open continuation of Redis; either name means this engine
        let key = if key == "redis" { "valkey" } else { key };
        let Some(key) = ENGINES.iter().find(|e| **e == key).copied() else {
            return Err(format!("unknown engine '{key}' (engines: {})", ENGINES.join(" ")));
        };
        let brew = d.family == "brew";
        let deb = d.family == "deb";
        let mut e = Engine {
            key,
            label: String::new(),
            kind: "native",
            base_port: None,
            admin: "",
            php_ext: "",
            php_package: String::new(),
            why: String::new(),
            which: Which::Sqlite,
            d: d.clone(),
        };
        match key {
            "postgresql" => {
                e.label = "PostgreSQL".into();
                e.base_port = Some(5432);
                e.admin = "adminer";
                e.php_ext = "pgsql";
                // (Homebrew's php has it built in)
                e.php_package = if brew { "php" } else { "php-pgsql" }.into();
                e.which = Which::Postgresql;
            }
            "sqlite" => {
                e.label = "SQLite".into();
                e.kind = "file";
                e.admin = "adminer";
                e.php_ext = "sqlite3";
                e.php_package = if brew { "php" } else if deb { "php-sqlite3" } else { "php-pdo" }.into();
                e.which = Which::Sqlite;
            }
            "mariadb" => {
                e.label = "MariaDB".into();
                e.base_port = Some(3307);
                e.admin = "phpmyadmin";
                e.which = Which::Mariadb;
            }
            "valkey" => {
                e.label = if d.valkey_server.ends_with("/redis-server") { "Redis" } else { "Valkey" }.into();
                e.base_port = Some(6379);
                e.admin = "terminal";
                e.which = Which::Valkey;
            }
            "mysql" => {
                e.label = "MySQL".into();
                e.base_port = Some(3308);
                e.admin = "adminer";
                e.php_ext = "mysqli";
                if brew {
                    // macOS: Homebrew packages MySQL next to MariaDB, so no container
                    e.php_package = "php".into(); // mysqli is built into Homebrew's php
                    let bindir = [format!("{}/opt/mysql@8.4/bin", d.brew_prefix), format!("{}/opt/mysql/bin", d.brew_prefix)]
                        .into_iter()
                        .find(|p| Path::new(p).is_dir())
                        .unwrap_or_default();
                    e.which = Which::MysqlNative { bindir };
                } else {
                    e.php_package = if deb { "php-mysql" } else { "php-mysqlnd" }.into();
                    e.kind = "container";
                    e.which = Which::Container {
                        image: "docker.io/library/mysql:8.4",
                        version_env: "MYSQL_VERSION",
                        data: "/var/lib/mysql",
                        mysql: true,
                    };
                }
            }
            _ => {
                e.label = "MongoDB".into();
                e.base_port = Some(27017);
                e.admin = "terminal";
                e.kind = "container";
                e.which = Which::Container {
                    image: "docker.io/library/mongo:8",
                    version_env: "MONGO_VERSION",
                    data: "/data/db",
                    mysql: false,
                };
            }
        }
        if e.kind == "container" {
            e.why = format!(
                "{} runs in a rootless Podman container, because no distribution package can be used (see the README).",
                e.label
            );
        }
        Ok(e)
    }

    pub fn packages(&self) -> String {
        let fam = self.d.family.as_str();
        match &self.which {
            Which::Postgresql => match fam {
                "brew" => "postgresql@18",
                "deb" => "postgresql",
                _ => "postgresql-server postgresql",
            },
            Which::Sqlite => {
                if fam == "deb" {
                    "sqlite3"
                } else {
                    "sqlite"
                }
            }
            Which::Mariadb => match fam {
                "brew" => "mariadb",
                "deb" => "mariadb-server mariadb-client",
                _ => "mariadb-server mariadb",
            },
            Which::Valkey => {
                if fam == "deb" {
                    "valkey-server valkey-tools"
                } else {
                    "valkey"
                }
            }
            Which::MysqlNative { .. } => "mysql@8.4",
            Which::Container { .. } => "podman",
        }
        .to_string()
    }

    pub fn available(&self) -> bool {
        let d = &self.d;
        match &self.which {
            Which::Postgresql => {
                !d.pg_bindir.is_empty()
                    && ["postgres", "initdb", "pg_ctl"].iter().all(|p| executable(&format!("{}/{p}", d.pg_bindir)))
            }
            Which::Sqlite => executable(&d.sqlite_bin),
            Which::Mariadb => [&d.mariadbd_bin, &d.mariadb_install_db, &d.mariadb_client, &d.mariadb_dump]
                .iter()
                .all(|p| executable(p)),
            Which::Valkey => executable(&d.valkey_server) && executable(&d.valkey_cli),
            Which::MysqlNative { bindir } => {
                !bindir.is_empty() && ["mysqld", "mysql", "mysqldump"].iter().all(|p| executable(&format!("{bindir}/{p}")))
            }
            Which::Container { .. } => distro::in_path("podman"),
        }
    }

    fn container_name(inst: &Inst) -> String {
        format!("lamppost-{}", inst.name)
    }

    fn container_image(&self, inst: Option<&Inst>) -> String {
        let Which::Container { image, .. } = &self.which else { return String::new() };
        let from_ini = inst.map(|i| ini_get(&i.ini, "image")).unwrap_or_default();
        if from_ini.is_empty() { image.to_string() } else { from_ini }
    }

    pub fn version(&self, inst: Option<&Inst>) -> String {
        let d = &self.d;
        match &self.which {
            // "postgres (PostgreSQL) 18.1" -> 18.1
            Which::Postgresql => {
                let text = stdout_of(Command::new(format!("{}/postgres", d.pg_bindir)).arg("--version"));
                for line in text.lines() {
                    let rest = line.trim_start_matches(|c: char| !c.is_ascii_digit());
                    if !rest.is_empty() {
                        let n = rest.bytes().take_while(|c| c.is_ascii_digit() || *c == b'.').count();
                        return rest[..n].to_string();
                    }
                }
                String::new()
            }
            // "3.51.2 2026-01-09 ..." -> 3.51.2
            Which::Sqlite => stdout_of(Command::new(&d.sqlite_bin).arg("--version"))
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().next())
                .unwrap_or("")
                .to_string(),
            Which::Mariadb => version_after(&stdout_of(Command::new(&d.mariadbd_bin).arg("--version")), "Ver "),
            Which::Valkey => version_after(&stdout_of(Command::new(&d.valkey_server).arg("--version")), " v="),
            Which::MysqlNative { bindir } => {
                version_after(&stdout_of(Command::new(format!("{bindir}/mysqld")).arg("--version")), "Ver ")
            }
            // the version inside the image, from the variable the official
            // images set (MYSQL_VERSION=8.4.6-1.el9 -> 8.4.6); the tag while
            // it is not pulled yet
            Which::Container { version_env, .. } => {
                let image = self.container_image(inst);
                let env = stdout_of(podman().args(["image", "inspect", "-f", "{{range .Config.Env}}{{println .}}{{end}}", &image]));
                let prefix = format!("{version_env}=");
                for line in env.lines() {
                    if let Some(rest) = line.strip_prefix(&prefix)
                        && rest.starts_with(|c: char| c.is_ascii_digit())
                    {
                        let n = rest.bytes().take_while(|c| c.is_ascii_digit() || *c == b'.').count();
                        return rest[..n].to_string();
                    }
                }
                image.rsplit(':').next().unwrap_or(&image).to_string()
            }
        }
    }

    /// More keys for instance.ini, written by create.
    pub fn extra_ini(&self, inst: &Inst) -> Vec<String> {
        match &self.which {
            Which::Container { image, .. } => {
                vec![format!("image = {image}"), format!("container = lamppost-{}", inst.name)]
            }
            _ => Vec::new(),
        }
    }

    // --- settings rewritten on every start -------------------------------------

    fn pg_settings(&self, i: &Inst) -> bool {
        write(
            &format!("{}/conf/lamppost.conf", i.dir),
            &format!(
                "# Generated by lamppost-db on every start from instance.ini - do not edit.
# Your own settings belong in postgresql.conf.
listen_addresses = '127.0.0.1'
port = {port}
unix_socket_directories = '{dir}/run'
hba_file = '{dir}/conf/pg_hba.conf'
ident_file = '{dir}/conf/pg_ident.conf'
",
                port = i.port,
                dir = i.dir
            ),
        )
    }

    fn my_settings(&self, i: &Inst, mysql: bool) -> bool {
        let (extra, pid, log) = if mysql {
            ("mysqlx = OFF\n", "mysqld.pid", "mysql.log")
        } else {
            ("", "mariadbd.pid", "mariadb.log")
        };
        write(
            &format!("{}/conf/lamppost.cnf", i.dir),
            &format!(
                "# Generated by lamppost-db on every start from instance.ini - do not edit.
# Your own settings belong in my.cnf.
[client]
port = {port}
socket = \"{dir}/run/mysqld.sock\"

[mysqld]
port = {port}
bind-address = 127.0.0.1
{extra}socket = \"{dir}/run/mysqld.sock\"
pid-file = \"{dir}/run/{pid}\"
datadir = \"{dir}/data\"
log-error = \"{dir}/logs/{log}\"
tmpdir = \"{dir}/run\"
",
                port = i.port,
                dir = i.dir
            ),
        )
    }

    fn my_cnf(i: &Inst, label: &str, mariadb: bool) -> String {
        format!(
            "# {label} for LAMPPost instance \"{name}\" - created by lamppost-db.
# Edit freely; \"lamppost db restart {name}\" applies the changes. Port, address
# and folders come from instance.ini (see lamppost.cnf, included at the end).
#
# The database user \"root\" has no password, like LAMPPost's MariaDB.

[client]
default-character-set = utf8mb4

[mysqld]
character-set-server = utf8mb4
collation-server = utf8mb4_unicode_ci
{skip}max_allowed_packet = 64M
innodb_buffer_pool_size = 64M

[mysqldump]
max_allowed_packet = 64M

!include {dir}/conf/lamppost.cnf
",
            name = i.name,
            dir = i.dir,
            skip = if mariadb { "skip-name-resolve\n" } else { "" }
        )
    }

    fn valkey_settings(&self, i: &Inst) -> bool {
        write(
            &format!("{}/conf/lamppost.conf", i.dir),
            &format!(
                "# Generated by lamppost-db on every start from instance.ini - do not edit.
# Your own settings belong in valkey.conf; what follows it here wins.
include {dir}/conf/valkey.conf
bind 127.0.0.1
protected-mode yes
port {port}
daemonize yes
pidfile {dir}/run/valkey.pid
dir {dir}/data
dbfilename dump.rdb
logfile {dir}/logs/valkey.log
# keep the command line as started: lamppost-db recognises the instance by it
set-proc-title no
",
                port = i.port,
                dir = i.dir
            ),
        )
    }

    fn sqlite_file(i: &Inst) -> String {
        format!("{}/data/{}.sqlite", i.dir, i.name)
    }

    fn valkey_cli(&self, i: &Inst) -> Command {
        let mut c = Command::new(&self.d.valkey_cli);
        c.args(["-h", "127.0.0.1", "-p", &i.port]);
        c
    }

    // --- init -----------------------------------------------------------------

    pub fn init(&self, i: &Inst) -> bool {
        let d = &self.d;
        let dir = &i.dir;
        match &self.which {
            Which::Postgresql => {
                let Some((out, err)) = log_twice(&format!("{dir}/logs/initdb.log"), false) else { return false };
                let made = Command::new(format!("{}/initdb", d.pg_bindir))
                    .args(["-D", &format!("{dir}/data"), "-U", "postgres", "--auth=trust", "--encoding=UTF8", "--locale=C.UTF-8"])
                    .stdout(out)
                    .stderr(err)
                    .status()
                    .is_ok_and(|s| s.success());
                if !made {
                    eprintln!("  initdb failed - see {dir}/logs/initdb.log");
                    return false;
                }
                // the configuration lives in conf/; data/ only points there
                for f in ["postgresql.conf", "pg_ident.conf"] {
                    if let Err(e) = std::fs::rename(format!("{dir}/data/{f}"), format!("{dir}/conf/{f}")) {
                        eprintln!("lamppost db: {dir}/data/{f}: {e}");
                        return false;
                    }
                }
                let _ = std::fs::remove_file(format!("{dir}/data/pg_hba.conf"));
                write(
                    &format!("{dir}/data/postgresql.conf"),
                    &format!(
                        "# LAMPPost keeps this instance's configuration in {dir}/conf/\ninclude '{dir}/conf/postgresql.conf'\ninclude '{dir}/conf/lamppost.conf'\n"
                    ),
                ) && write(
                    &format!("{dir}/conf/pg_hba.conf"),
                    "# Who may connect (written by lamppost-db). The server listens on 127.0.0.1
# only; \"trust\" means no password, like LAMPPost's MariaDB.
# TYPE  DATABASE  USER  ADDRESS       METHOD
local   all       all                 trust
host    all       all   127.0.0.1/32  trust
",
                ) && self.pg_settings(i)
            }
            // an empty file is a valid database; VACUUM writes the header
            // right away, so tools that check the file type recognise it
            Which::Sqlite => status(Command::new(&d.sqlite_bin).arg(Self::sqlite_file(i)).arg("VACUUM;")),
            Which::Mariadb => {
                if !write(&format!("{dir}/conf/my.cnf"), &Self::my_cnf(i, "MariaDB", true)) || !self.my_settings(i, false) {
                    return false;
                }
                let Some((out, err)) = log_twice(&format!("{dir}/logs/install-db.log"), false) else { return false };
                let mut c = Command::new(&d.mariadb_install_db);
                c.arg(format!("--defaults-file={dir}/conf/my.cnf"));
                if !d.mariadb_basedir.is_empty() {
                    c.arg(format!("--basedir={}", d.mariadb_basedir));
                }
                c.args(["--auth-root-authentication-method=normal", "--skip-test-db"]).stdout(out).stderr(err);
                if !c.status().is_ok_and(|s| s.success()) {
                    eprintln!("  mariadb-install-db failed - see {dir}/logs/install-db.log");
                    return false;
                }
                true
            }
            Which::Valkey => {
                write(
                    &format!("{dir}/conf/valkey.conf"),
                    "# Your own settings for this instance (see the Valkey documentation).
# Port, address, folders and the log are set by LAMPPost in lamppost.conf.
#
# Snapshots: after 3600 s with 1 change, 300 s with 100, 60 s with 10000.
save 3600 1 300 100 60 10000
appendonly no
",
                ) && self.valkey_settings(i)
            }
            Which::MysqlNative { bindir } => {
                if !write(&format!("{dir}/conf/my.cnf"), &Self::my_cnf(i, "MySQL", false)) || !self.my_settings(i, true) {
                    return false;
                }
                // root without a password, also over TCP from 127.0.0.1 (what Adminer uses)
                let init_sql = format!("{dir}/run/init.sql");
                if !write(
                    &init_sql,
                    "CREATE USER IF NOT EXISTS 'root'@'127.0.0.1' IDENTIFIED BY '';\nGRANT ALL PRIVILEGES ON *.* TO 'root'@'127.0.0.1' WITH GRANT OPTION;\n",
                ) {
                    return false;
                }
                let Some((out, err)) = log_twice(&format!("{dir}/logs/install-db.log"), false) else { return false };
                let made = Command::new(format!("{bindir}/mysqld"))
                    .arg(format!("--defaults-file={dir}/conf/my.cnf"))
                    .arg("--initialize-insecure")
                    .arg(format!("--init-file={init_sql}"))
                    .stdout(out)
                    .stderr(err)
                    .status()
                    .is_ok_and(|s| s.success());
                let _ = std::fs::remove_file(&init_sql);
                if !made {
                    eprintln!("  mysqld --initialize failed - see {dir}/logs/install-db.log and {dir}/logs/mysql.log");
                }
                made
            }
            Which::Container { .. } => {
                let image = self.container_image(Some(i));
                if !quiet(podman().args(["image", "exists", &image])) {
                    println!("Downloading {image} (only the first time)");
                    if !podman().args(["pull", "-q", &image]).stdout(Stdio::null()).status().is_ok_and(|s| s.success()) {
                        eprintln!("  could not download {image}");
                        return false;
                    }
                }
                ini_set(&i.ini, "version", &self.version(Some(i)))
            }
        }
    }

    // --- running ----------------------------------------------------------------

    /// The server's PID while it runs - really this instance's server.
    pub fn is_running(&self, i: &Inst) -> Option<String> {
        let dir = &i.dir;
        let (pid_file, text) = match &self.which {
            Which::Postgresql => (format!("{dir}/data/postmaster.pid"), format!("{dir}/data")),
            Which::Sqlite => return None,
            Which::Mariadb => (format!("{dir}/run/mariadbd.pid"), format!("{dir}/conf/my.cnf")),
            Which::Valkey => (format!("{dir}/run/valkey.pid"), format!("{dir}/conf/lamppost.conf")),
            Which::MysqlNative { .. } => (format!("{dir}/run/mysqld.pid"), format!("{dir}/conf/my.cnf")),
            // running, and really this instance's container: the label
            // carries the instance folder
            Which::Container { .. } => {
                let out = stdout_of(podman().args([
                    "container",
                    "inspect",
                    "-f",
                    "{{.State.Running}} {{.State.Pid}} {{index .Config.Labels \"lamppost.dir\"}}",
                    &Self::container_name(i),
                ]));
                let line = out.lines().next().unwrap_or("");
                let mut fields = line.split_whitespace();
                let (running, pid, label) = (fields.next(), fields.next(), fields.next());
                return (running == Some("true") && label == Some(dir.as_str())).then(|| pid.unwrap_or("").to_string());
            }
        };
        let pid = read_pid(Path::new(&pid_file));
        pid_is(&pid, &text).then_some(pid)
    }

    fn pg_same_major(&self, i: &Inst) -> bool {
        // a cluster only runs with the major version that made it
        let made = std::fs::read_to_string(format!("{}/data/PG_VERSION", i.dir)).unwrap_or_default();
        let made = made.trim_end_matches('\n');
        let have = self.version(Some(i));
        let have = have.split('.').next().unwrap_or("");
        if made == have {
            return true;
        }
        eprintln!("  {} was created with PostgreSQL {made}, but PostgreSQL {have} is installed.", i.name);
        eprintln!("  Convert the data with pg_upgrade, or restore a backup into a new instance.");
        false
    }

    fn port_listens(port: &str) -> bool {
        port.parse::<u16>().is_ok_and(process::port_listening)
    }

    pub fn start(&self, i: &Inst) -> bool {
        let d = &self.d;
        let dir = &i.dir;
        match &self.which {
            Which::Postgresql => {
                if !self.pg_same_major(i) || !self.pg_settings(i) {
                    return false;
                }
                rotate_log(&format!("{dir}/logs/postgresql.log"));
                status(
                    Command::new(format!("{}/pg_ctl", d.pg_bindir))
                        .args(["-D", &format!("{dir}/data"), "-l", &format!("{dir}/logs/postgresql.log"), "-w", "-t", "30", "start"])
                        .stdout(Stdio::null()),
                )
            }
            Which::Sqlite => true,
            Which::Mariadb | Which::MysqlNative { .. } => {
                let mysql = matches!(self.which, Which::MysqlNative { .. });
                if !self.my_settings(i, mysql) {
                    return false;
                }
                let (bin, log, name, label) = match &self.which {
                    Which::MysqlNative { bindir } => (format!("{bindir}/mysqld"), "mysql.log", "mysqld", "MySQL"),
                    _ => (d.mariadbd_bin.clone(), "mariadb.log", "mariadbd", "MariaDB"),
                };
                rotate_log(&format!("{dir}/logs/{log}"));
                let _ = std::fs::remove_file(format!("{dir}/run/mysqld.sock"));
                let mut server = Command::new(&bin);
                server
                    .arg(format!("--defaults-file={dir}/conf/my.cnf"))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let child = match detach(&mut server).spawn() {
                    Ok(child) => child,
                    Err(e) => {
                        eprintln!("lamppost db: {bin}: {e}");
                        eprintln!("  {name} exited - see {dir}/logs/{log}");
                        return false;
                    }
                };
                // ready means accepting connections, not just started
                wait_started(
                    child,
                    30,
                    || self.is_running(i).is_some() && Self::port_listens(&i.port),
                    &format!("  {name} exited - see {dir}/logs/{log}"),
                    &format!("  {label} did not open port {} within 30 s - see {dir}/logs/{log}", i.port),
                )
            }
            Which::Valkey => {
                if !self.valkey_settings(i) {
                    return false;
                }
                rotate_log(&format!("{dir}/logs/valkey.log"));
                let _ = std::fs::remove_file(format!("{dir}/run/valkey.pid"));
                let Some((out, err)) = log_twice(&format!("{dir}/logs/valkey.log"), true) else { return false };
                if !status(Command::new(&d.valkey_server).arg(format!("{dir}/conf/lamppost.conf")).stdout(out).stderr(err)) {
                    return false;
                }
                // daemonized: wait until it answers (loading a large dump takes a moment)
                for _ in 0..100 {
                    if stdout_of(self.valkey_cli(i).arg("ping")).trim_end_matches('\n') == "PONG" {
                        return true;
                    }
                    sleep(0.2);
                }
                eprintln!("  {} does not answer - see {dir}/logs/valkey.log", i.name);
                false
            }
            Which::Container { mysql, .. } => {
                let name = Self::container_name(i);
                let (inside, extra, probe, limit): (&str, Vec<&str>, Vec<&str>, u32) = if *mysql {
                    // connections arrive through Podman's port forwarding, so root may
                    // log in from any address - which is only 127.0.0.1 on this side
                    (
                        "3306",
                        vec!["-e", "MYSQL_ALLOW_EMPTY_PASSWORD=yes", "-e", "MYSQL_ROOT_HOST=%"],
                        vec!["mysqladmin", "-h", "127.0.0.1", "-u", "root", "ping", "--silent"],
                        // the first start initialises the data directory, which takes a while
                        120,
                    )
                } else {
                    ("27017", vec![], vec!["mongosh", "--quiet", "--eval", "db.runCommand({ ping: 1 }).ok"], 60)
                };
                if !self.container_run(i, inside, &extra) {
                    return false;
                }
                for _ in 0..limit * 2 {
                    if quiet(podman().arg("exec").arg(&name).args(&probe)) {
                        return true;
                    }
                    if self.is_running(i).is_none() {
                        eprintln!("  the container stopped - see {dir}/logs/container.log");
                        return false;
                    }
                    sleep(0.5);
                }
                eprintln!("  {} did not answer within {limit} s - see {dir}/logs/container.log", self.label);
                false
            }
        }
    }

    /// The container is created on every start from instance.ini (port,
    /// image), with the data in the instance's data/ folder, and removed when
    /// it stops. Both images run their server as uid 999; mapping that uid to
    /// your user keeps every file in data/ yours.
    fn container_run(&self, i: &Inst, inside: &str, extra: &[&str]) -> bool {
        let Which::Container { data, .. } = &self.which else { return false };
        let name = Self::container_name(i);
        let owner = stdout_of(podman().args(["container", "inspect", "-f", "{{index .Config.Labels \"lamppost.dir\"}}", &name]));
        let owner = owner.trim_end_matches('\n');
        if !owner.is_empty() && owner != i.dir {
            eprintln!("  a container named {name} belongs to {owner} - not replacing it");
            return false;
        }
        rotate_log(&format!("{}/logs/container.log", i.dir));
        podman()
            .args(["run", "-d", "--rm", "--replace", "--name", &name])
            .arg("--label")
            .arg(format!("lamppost.dir={}", i.dir))
            .args(["--userns", "keep-id:uid=999,gid=999"])
            .arg("-p")
            .arg(format!("127.0.0.1:{}:{inside}", i.port))
            .arg("-v")
            .arg(format!("{}/data:{data}:Z", i.dir))
            .args(["--log-driver", "k8s-file", "--log-opt"])
            .arg(format!("path={}/logs/container.log", i.dir))
            .args(extra)
            .arg(self.container_image(Some(i)))
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn stop(&self, i: &Inst) -> bool {
        let d = &self.d;
        let dir = &i.dir;
        match &self.which {
            Which::Postgresql => status(
                Command::new(format!("{}/pg_ctl", d.pg_bindir))
                    .args(["-D", &format!("{dir}/data"), "-m", "fast", "-w", "-t", "60", "stop"])
                    .stdout(Stdio::null()),
            ),
            Which::Sqlite => true,
            // SIGTERM is a clean shutdown
            Which::Mariadb | Which::MysqlNative { .. } => {
                let Some(pid) = self.is_running(i) else { return true };
                match term_and_wait(&pid, 60) {
                    None => false,
                    Some(true) => true,
                    Some(false) => {
                        let label = if matches!(self.which, Which::Mariadb) { "MariaDB" } else { "MySQL" };
                        eprintln!("  {label} did not stop within 60 s");
                        false
                    }
                }
            }
            // SIGTERM: the server saves its snapshot and exits
            Which::Valkey => {
                let Some(pid) = self.is_running(i) else { return true };
                let _ = process::signal(&pid, libc::SIGTERM);
                for _ in 0..150 {
                    if !pid_alive(&pid) {
                        let _ = std::fs::remove_file(format!("{dir}/run/valkey.pid"));
                        return true;
                    }
                    sleep(0.2);
                }
                false
            }
            Which::Container { .. } => {
                podman().args(["stop", "-t", "30", &Self::container_name(i)]).stdout(Stdio::null()).status().is_ok_and(|s| s.success())
            }
        }
    }

    // --- backup and restore -------------------------------------------------------

    /// <path without extension>: the file written, or None.
    pub fn backup(&self, i: &Inst, base: &str) -> Option<String> {
        let d = &self.d;
        let dir = &i.dir;
        let gzip = || {
            let mut g = Command::new("gzip");
            g.stderr(Stdio::inherit());
            g
        };
        let (file, ok) = match &self.which {
            // pg_dumpall, not pg_dump: an instance is a whole cluster, and
            // pg_dump saves a single database without the roles
            Which::Postgresql => {
                let file = format!("{base}.sql.gz");
                let ok = pipe(
                    Command::new(format!("{}/pg_dumpall", d.pg_bindir)).args([
                        "-h",
                        &format!("{dir}/run"),
                        "-p",
                        &i.port,
                        "-U",
                        "postgres",
                        "--clean",
                        "--if-exists",
                    ]),
                    &mut gzip(),
                    Some(&file),
                );
                (file, ok)
            }
            // ".backup" is SQLite's online backup: consistent even while a
            // program has the database open
            Which::Sqlite => {
                let file = format!("{base}.sqlite");
                let ok = status(Command::new(&d.sqlite_bin).arg(Self::sqlite_file(i)).arg(format!(".backup '{file}'")));
                (file, ok)
            }
            Which::Mariadb | Which::MysqlNative { .. } => {
                let dump = match &self.which {
                    Which::MysqlNative { bindir } => format!("{bindir}/mysqldump"),
                    _ => d.mariadb_dump.clone(),
                };
                let file = format!("{base}.sql.gz");
                let ok = pipe(
                    Command::new(dump).arg(format!("--socket={dir}/run/mysqld.sock")).args([
                        "-u",
                        "root",
                        "--all-databases",
                        "--single-transaction",
                        "--routines",
                        "--events",
                        "--triggers",
                    ]),
                    &mut gzip(),
                    Some(&file),
                );
                (file, ok)
            }
            // --rdb asks the running server for a snapshot, like a replica
            // would: it is consistent, and the file is an ordinary dump.rdb
            Which::Valkey => {
                let file = format!("{base}.rdb");
                let ok = quiet(self.valkey_cli(i).arg("--rdb").arg(&file))
                    && std::fs::metadata(&file).is_ok_and(|m| m.len() > 0);
                (file, ok)
            }
            Which::Container { mysql: true, .. } => {
                let file = format!("{base}.sql.gz");
                let ok = pipe(
                    podman().args(["exec", &Self::container_name(i), "mysqldump", "-h", "127.0.0.1", "-u", "root"]).args([
                        "--all-databases",
                        "--single-transaction",
                        "--routines",
                        "--events",
                        "--triggers",
                    ]),
                    &mut gzip(),
                    Some(&file),
                );
                (file, ok)
            }
            Which::Container { mysql: false, .. } => {
                let file = format!("{base}.archive.gz");
                let ok = match std::fs::File::create(&file) {
                    Ok(out) => podman()
                        .args(["exec", &Self::container_name(i), "mongodump", "--archive", "--gzip", "--quiet"])
                        .stdout(out)
                        .status()
                        .is_ok_and(|s| s.success()),
                    Err(_) => false,
                };
                (file, ok)
            }
        };
        if ok {
            Some(file)
        } else {
            let _ = std::fs::remove_file(&file);
            None
        }
    }

    pub fn restore(&self, i: &Inst, file: &str) -> bool {
        let d = &self.d;
        let dir = &i.dir;
        let gunzip = || {
            let mut g = Command::new("gunzip");
            g.args(["-c", file]);
            g
        };
        match &self.which {
            // --clean in the dump drops and recreates each database; the role
            // "postgres" itself cannot be dropped while connected, which psql
            // reports and skips
            Which::Postgresql => {
                let Ok(mut source) = gunzip().stdout(Stdio::piped()).spawn() else { return false };
                let Some(stdout) = source.stdout.take() else { return false };
                let psql = Command::new(format!("{}/psql", d.pg_bindir))
                    .args(["-q", "-h", &format!("{dir}/run"), "-p", &i.port, "-U", "postgres", "postgres"])
                    .stdin(Stdio::from(stdout))
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn();
                let Ok(mut psql) = psql else {
                    let _ = source.kill();
                    return false;
                };
                if let Some(err) = psql.stderr.take() {
                    let skip = regex::Regex::new(r#"current user cannot be dropped|role "postgres" already exists"#)
                        .expect("a valid pattern");
                    let mut stderr = std::io::stderr();
                    for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                        if !skip.is_match(&line) {
                            let _ = writeln!(stderr, "{line}");
                        }
                    }
                }
                let ok = psql.wait().is_ok_and(|s| s.success());
                let _ = source.wait();
                ok
            }
            Which::Sqlite => status(Command::new(&d.sqlite_bin).arg(Self::sqlite_file(i)).arg(format!(".restore '{file}'"))),
            Which::Mariadb | Which::MysqlNative { .. } => {
                let client = match &self.which {
                    Which::MysqlNative { bindir } => format!("{bindir}/mysql"),
                    _ => d.mariadb_client.clone(),
                };
                pipe(&mut gunzip(), Command::new(client).arg(format!("--socket={dir}/run/mysqld.sock")).args(["-u", "root"]), None)
            }
            // a dump is only read when the server starts: stop, put it in place, start
            Which::Valkey => {
                self.stop(i) && std::fs::copy(file, format!("{dir}/data/dump.rdb")).is_ok() && self.start(i)
            }
            Which::Container { mysql: true, .. } => pipe(
                &mut gunzip(),
                podman().args(["exec", "-i", &Self::container_name(i), "mysql", "-h", "127.0.0.1", "-u", "root"]),
                None,
            ),
            Which::Container { mysql: false, .. } => match std::fs::File::open(file) {
                Ok(input) => podman()
                    .args(["exec", "-i", &Self::container_name(i), "mongorestore", "--archive", "--gzip", "--drop", "--quiet"])
                    .stdin(input)
                    .status()
                    .is_ok_and(|s| s.success()),
                Err(_) => false,
            },
        }
    }

    // --- the shell and how to connect -----------------------------------------------

    /// The client's command line; a container's runs through podman exec
    /// (interactive when there is a terminal).
    pub fn shell(&self, i: &Inst) -> Vec<String> {
        let d = &self.d;
        let dir = &i.dir;
        let words: Vec<String> = match &self.which {
            Which::Postgresql => vec![
                format!("{}/psql", d.pg_bindir),
                "-h".into(),
                format!("{dir}/run"),
                "-p".into(),
                i.port.clone(),
                "-U".into(),
                "postgres".into(),
                "postgres".into(),
            ],
            Which::Sqlite => vec![d.sqlite_bin.clone(), Self::sqlite_file(i)],
            Which::Mariadb => vec![d.mariadb_client.clone(), format!("--socket={dir}/run/mysqld.sock"), "-u".into(), "root".into()],
            Which::MysqlNative { bindir } => {
                vec![format!("{bindir}/mysql"), format!("--socket={dir}/run/mysqld.sock"), "-u".into(), "root".into()]
            }
            Which::Valkey => vec![d.valkey_cli.clone(), "-h".into(), "127.0.0.1".into(), "-p".into(), i.port.clone()],
            Which::Container { mysql, .. } => {
                // SAFETY: isatty() has no preconditions
                let tty = unsafe { libc::isatty(0) } == 1;
                let mut w = vec!["podman".to_string(), "exec".into(), if tty { "-it" } else { "-i" }.into(), Self::container_name(i)];
                if *mysql {
                    w.extend(["mysql", "-h", "127.0.0.1", "-u", "root"].map(String::from));
                } else {
                    w.extend(["mongosh", "--quiet"].map(String::from));
                }
                w
            }
        };
        words
    }

    /// Podman needs $USER fixed for the shell too.
    pub fn shell_env(&self) -> Option<(&'static str, String)> {
        // SAFETY: getuid() has no preconditions
        matches!(self.which, Which::Container { .. }).then(|| ("USER", process::user_name(unsafe { libc::getuid() })))
    }

    pub fn conn(&self, i: &Inst) -> String {
        match &self.which {
            Which::Postgresql => format!("postgresql://postgres@127.0.0.1:{}/postgres", i.port),
            Which::Sqlite => Self::sqlite_file(i),
            Which::Mariadb | Which::MysqlNative { .. } | Which::Container { mysql: true, .. } => {
                format!("mysql://root@127.0.0.1:{}/", i.port)
            }
            Which::Valkey => format!("redis://127.0.0.1:{}/0", i.port),
            Which::Container { mysql: false, .. } => format!("mongodb://127.0.0.1:{}/", i.port),
        }
    }
}
