//! lamppost - LAMPPost's command line tool: starts, stops and checks the
//! modules, installs what they need, and hands "logs", "mail", "db" and
//! "app" to their own programs. The control panel runs it for everything it
//! does, so its options, output and exit codes are those of the shell script
//! it replaces (tests/cli.sh, tests/container/modules.sh).
//!
//! "lamppost php" is still src/php-versions.sh, run by bash with the three
//! helpers it takes from here (read_pid, pid_is, is_running).
use lamppost_tools::distro::{self, Distro};
use lamppost_tools::process::{self, detach, pid_alive, pid_is, port_listening, read_pid};
use std::ffi::OsString;
use std::fs::OpenOptions;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

const HELP: &str = r#"LAMPPost command line tool (like XAMPP's "lampp")

  lamppost start   [module...]   start modules (default: apache mariadb)
  lamppost stop    [module...]   stop modules  (default: all)
  lamppost restart [module...]
  lamppost status               show all modules
  lamppost missing [module...]  list distribution packages a module still needs
  lamppost install [module...]  install them (asks for the password once)
  lamppost logs [log] [-f]      the log files: list them, show the end of one, follow it
  lamppost mail ...             read the caught mails: list, show, attachment, delete, clear
  lamppost php ...              more PHP versions: list, add, remove, use, default
  lamppost db ...               database instances (lamppost-db addon)
  lamppost app ...              Vite and npm dev servers (lamppost-node addon)

Modules: apache mariadb ftp mail tomcat all
Everything runs as your user - no password needed. Ports below 1024 are
unlocked by /etc/sysctl.d/50-lamppost.conf (created by install.sh); macOS
allows them for every program.

Exit codes: 0 ok, 1 failed, 2 usage, 3 a module is not installed."#;

const ALL_MODULES: [&str; 5] = ["apache", "mariadb", "ftp", "mail", "tomcat"];

/// What php-versions.sh needs around it: distro.sh, and the helpers it used
/// to take from the shell script. $1 is the prefix.
const PHPV_SHELL: &str = r#"set -uo pipefail
PREFIX=$1; shift
. "$PREFIX/distro.sh"
. "$PREFIX/php-versions.sh"
read_pid() { [ -f "$1" ] && head -n1 "$1" | tr -dc '0-9'; }
pid_is() {
    [[ "${1:-}" =~ ^[0-9]+$ ]] || return 1
    proc_cmdline "$1" | grep -qF -- "$2"
}
is_running() {
    local pid
    [ "$1" = apache ] || return 1
    pid=$(read_pid "$PREFIX/apache/logs/httpd.pid") && pid_is "$pid" "$PREFIX/apache/conf/httpd.conf"
}
"#;

struct Cli {
    prefix: String,
    d: Distro,
}

fn main() {
    // like the shell: a reader that goes away (head) ends the program quietly
    // SAFETY: called before any other thread exists
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let prefix = std::env::var("LAMPPOST_PREFIX").ok().filter(|p| !p.is_empty()).unwrap_or("/opt/lamppost".into());
    let mut cli = Cli { prefix, d: Distro::detect() };
    cli.export();
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let cmd = if args.is_empty() { String::new() } else { args.remove(0).to_string_lossy().into_owned() };
    let words: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let code = match cmd.as_str() {
        "start" => {
            let mods = load_modules(if words.is_empty() { &["apache", "mariadb"] } else { &words });
            cli.start_modules(&mods)
        }
        "stop" => {
            let mods = load_modules(if words.is_empty() { &["all"] } else { &words });
            cli.stop_modules(&mods)
        }
        "restart" => {
            let mods = load_modules(if words.is_empty() { &["apache", "mariadb"] } else { &words });
            cli.stop_modules(&mods);
            cli.start_modules(&mods)
        }
        "status" => {
            cli.status();
            0
        }
        "missing" => {
            let mods = load_modules(if words.is_empty() { &["all"] } else { &words });
            for package in cli.missing_packages(&mods) {
                println!("{package}");
            }
            0
        }
        "install" => {
            let mods = load_modules(if words.is_empty() { &["all"] } else { &words });
            cli.install_modules(&mods)
        }
        "__root-install" => cli.root_install(&words),
        "php" => cli.php_shell(r#"phpv_cli "$@""#, &args),
        "__root-php" => cli.php_shell(r#"phpv_root "$@""#, &args),
        "logs" => {
            // the modules', databases' and apps' log files (the panel's viewer uses the same tool)
            cli.hand_over(&format!("{}/lamppost-logs", cli.prefix), &args)
        }
        "mail" => {
            // the caught mails (the web dashboard's inbox uses the same tool)
            cli.hand_over(&format!("{}/mail/lamppost-mail", cli.prefix), &args)
        }
        "db" | "app" => cli.addon(&cmd, &args),
        _ => {
            println!("{HELP}");
            2
        }
    };
    std::process::exit(code);
}

/// The module names, "all" and XAMPP's names expanded, each once; an unknown
/// name ends the program with exit code 2.
fn load_modules(names: &[&str]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for name in names {
        let found: &[&'static str] = match *name {
            "all" => &ALL_MODULES,
            "apache" => &["apache"],
            "mariadb" | "mysql" => &["mariadb"],
            "ftp" | "filezilla" => &["ftp"],
            "mail" | "mercury" => &["mail"],
            "tomcat" => &["tomcat"],
            _ => {
                eprintln!("lamppost: unknown module '{name}'");
                std::process::exit(2);
            }
        };
        for m in found {
            if !out.contains(m) {
                out.push(m);
            }
        }
    }
    out
}

fn display_name(m: &str) -> &'static str {
    match m {
        "apache" => "Apache",
        "mariadb" => "MariaDB",
        "ftp" => "FTP Server",
        "mail" => "Mail Catcher",
        _ => "Tomcat",
    }
}

fn module_ports(m: &str) -> &'static [u16] {
    match m {
        "apache" => &[80, 443],
        "mariadb" => &[3306],
        "ftp" => &[21],
        "mail" => &[25],
        _ => &[8080, 8005],
    }
}

fn executable(path: &str) -> bool {
    distro::executable(path)
}

fn is_file(path: &str) -> bool {
    Path::new(path).is_file()
}

fn remove(path: &str) {
    let _ = std::fs::remove_file(path);
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Runs a program in the foreground; false when it cannot run or fails.
fn run(command: &mut Command) -> bool {
    match command.status() {
        Ok(status) => status.success(),
        Err(e) => {
            eprintln!("lamppost: {}: {e}", command.get_program().to_string_lossy());
            false
        }
    }
}

fn pause(seconds: f64) {
    sleep(Duration::from_secs_f64(seconds));
}

impl Cli {
    fn path(&self, rest: &str) -> String {
        format!("{}/{rest}", self.prefix)
    }

    /// Programs started from here see what distro.sh would have exported.
    fn export(&self) {
        for (name, value) in self.d.vars() {
            // SAFETY: the program has a single thread
            unsafe { std::env::set_var(name, value) };
        }
    }

    fn redetect(&mut self) {
        self.d = Distro::detect();
        self.export();
    }

    // --- recognising the modules ---------------------------------------------

    fn module_pid(&self, m: &str) -> Option<String> {
        let (file, text) = match m {
            "apache" => ("apache/logs/httpd.pid", self.path("apache/conf/httpd.conf")),
            "mariadb" => ("mariadb/data/mariadb.pid", self.path("mariadb/my.cnf")),
            "ftp" => ("ftp/ftpd.pid", self.path("ftp/lamppost-ftpd")),
            "mail" => ("mail/mail.pid", self.path("mail/mail-catcher")),
            _ => ("tomcat/temp/tomcat.pid", format!("catalina.base={}", self.path("tomcat"))),
        };
        let pid = read_pid(Path::new(&self.path(file)));
        pid_is(&pid, &text).then_some(pid)
    }

    fn is_running(&self, m: &str) -> bool {
        self.module_pid(m).is_some()
    }

    /// Is the module installed and set up here? A missing package or missing
    /// instance files both mean: run "lamppost install <module>".
    fn module_available(&self, m: &str) -> bool {
        let d = &self.d;
        match m {
            "apache" => {
                executable(&d.apache_bin) && executable(&d.phpfpm_bin) && is_file(&self.path("apache/conf/httpd.conf"))
            }
            "mariadb" => executable(&d.mariadbd_bin) && Path::new(&self.path("mariadb/data/mysql")).is_dir(),
            "ftp" => executable(&self.path("ftp/lamppost-ftpd")),
            "mail" => executable(&self.path("mail/mail-catcher")),
            _ => {
                let home = if d.tomcat_home.is_empty() { "/nonexistent" } else { &d.tomcat_home };
                executable(&d.java_bin)
                    && is_file(&format!("{home}/bin/bootstrap.jar"))
                    && is_file(&self.path("tomcat/conf/server.xml"))
            }
        }
    }

    /// <module> running (true) or stopped (false) within the time.
    fn wait_for(&self, m: &str, running: bool, seconds: u32) -> bool {
        for _ in 0..seconds * 5 {
            if self.is_running(m) == running {
                return true;
            }
            pause(0.2);
        }
        false
    }

    fn stop_pid(&self, m: &str, sig: libc::c_int, seconds: u32) {
        let Some(pid) = self.module_pid(m) else { return };
        if let Err(e) = process::signal(&pid, sig) {
            eprintln!("lamppost: kill: {e}");
        }
        if !self.wait_for(m, false, seconds) {
            let _ = process::signal(&pid, libc::SIGKILL);
            pause(0.5);
        }
    }

    /// Ports free and allowed for normal users?
    fn check_ports(&self, m: &str) -> bool {
        // macOS lets every program use ports below 1024
        let start: u32 = if self.d.is_macos() {
            0
        } else {
            std::fs::read_to_string("/proc/sys/net/ipv4/ip_unprivileged_port_start")
                .ok()
                .and_then(|t| t.trim().parse().ok())
                .unwrap_or(1024)
        };
        for &port in module_ports(m) {
            if u32::from(port) < start {
                eprintln!("  Port {port} is not allowed for normal users (limit: {start}).");
                eprintln!("  Run install.sh again - it sets up /etc/sysctl.d/50-lamppost.conf.");
                return false;
            }
            if port_listening(port) {
                eprintln!("  Port {port} is already in use (XAMPP or another program?)");
                return false;
            }
        }
        true
    }

    // --- starting and stopping -----------------------------------------------

    fn start_modules(&self, mods: &[&str]) -> i32 {
        let mut rc = 0;
        for m in mods {
            if self.is_running(m) {
                println!("{} is already running", display_name(m));
                continue;
            }
            println!("Starting {}...", display_name(m));
            if !self.module_available(m) {
                match *m {
                    // LAMPPost's own programs: they come with LAMPPost, not from packages
                    "ftp" | "mail" => eprintln!(
                        "  {}: its program is missing - install LAMPPost again (a package, or ./install.sh with Rust's cargo)",
                        display_name(m)
                    ),
                    _ => eprintln!("  {}: not installed (run: lamppost install {m})", display_name(m)),
                }
                rc = 3;
                continue;
            }
            if !self.check_ports(m) {
                eprintln!("  {}: start aborted, required port in use (see above)", display_name(m));
                if rc != 3 {
                    rc = 1;
                }
                continue;
            }
            let started = match *m {
                "apache" => self.apache_start(),
                "mariadb" => self.mariadb_start(),
                "ftp" => self.ftp_start(),
                "mail" => self.mail_start(),
                _ => self.tomcat_start(),
            };
            if !started {
                eprintln!("  {} failed to start - check its log", display_name(m));
                if rc != 3 {
                    rc = 1;
                }
            }
        }
        rc
    }

    fn stop_modules(&self, mods: &[&str]) -> i32 {
        let mut rc = 0;
        for m in mods {
            if !self.is_running(m) {
                continue;
            }
            println!("Stopping {}...", display_name(m));
            let stopped = match *m {
                "apache" => self.apache_stop(),
                "mariadb" => {
                    self.stop_pid(m, libc::SIGTERM, 30); // clean shutdown on SIGTERM
                    true
                }
                "ftp" | "mail" => {
                    self.stop_pid(m, libc::SIGTERM, 10);
                    true
                }
                _ => {
                    self.stop_pid(m, libc::SIGTERM, 30); // the JVM runs Tomcat's shutdown hook
                    remove(&self.path("tomcat/temp/tomcat.pid"));
                    true
                }
            };
            if !stopped {
                eprintln!("  {} failed to stop", display_name(m));
                rc = 1;
            }
        }
        rc
    }

    fn status(&self) {
        println!("{:<13} {:<8} PID", "Module", "Status");
        for m in ALL_MODULES {
            match self.module_pid(m) {
                Some(pid) => println!("{:<13} {:<8} {pid}", display_name(m), "running"),
                None => println!("{:<13} {:<8}", display_name(m), "stopped"),
            }
        }
    }

    // --- Apache + PHP-FPM ------------------------------------------------------

    fn apache_start(&self) -> bool {
        // older installations list their modules inline; newer ones include a
        // generated file - create it if the configuration expects it
        let conf = self.path("apache/conf/httpd.conf");
        if std::fs::read(&conf).is_ok_and(|t| contains(&t, b"httpd-modules.conf"))
            && !is_file(&self.path("apache/conf/extra/httpd-modules.conf"))
        {
            self.generate_apache_modules();
        }
        let fpm_pid = read_pid(Path::new(&self.path("tmp/php-fpm.pid")));
        if !pid_is(&fpm_pid, "php-fpm") {
            remove(&self.path("tmp/php-fpm.sock"));
            remove(&self.path("tmp/php-fpm.pid"));
            let mut fpm = Command::new(&self.d.phpfpm_bin);
            fpm.arg("--fpm-config").arg(self.path("php/php-fpm.conf")).arg("-c").arg(self.path("php/php.ini"));
            if !run(&mut fpm) {
                return false;
            }
        }
        // added PHP versions that a folder is set to; Apache starts without them too
        if is_file(&self.path("php/versions.ini")) {
            self.php_shell(
                r#"phpv_generate
phpv_start_used || echo "  Folders set to that PHP version will not work until it starts." >&2"#,
                &[],
            );
        }
        remove(&self.path("apache/logs/httpd.pid"));
        if !run(Command::new(&self.d.apache_bin).arg("-f").arg(&conf).args(["-k", "start"])) {
            return false;
        }
        self.wait_for("apache", true, 10)
    }

    fn apache_stop(&self) -> bool {
        if self.is_running("apache") {
            let _ = Command::new(&self.d.apache_bin)
                .arg("-f")
                .arg(self.path("apache/conf/httpd.conf"))
                .args(["-k", "stop"])
                .stderr(Stdio::null())
                .status();
            if !self.wait_for("apache", false, 10) {
                self.stop_pid("apache", libc::SIGTERM, 5);
            }
        }
        remove(&self.path("apache/logs/httpd.pid"));
        let fpm_pid = read_pid(Path::new(&self.path("tmp/php-fpm.pid")));
        if pid_is(&fpm_pid, "php-fpm") {
            if let Err(e) = process::signal(&fpm_pid, libc::SIGQUIT) {
                eprintln!("lamppost: kill: {e}");
            }
            for _ in 0..25 {
                if !pid_alive(&fpm_pid) {
                    break;
                }
                pause(0.2);
            }
        }
        remove(&self.path("tmp/php-fpm.pid"));
        remove(&self.path("tmp/php-fpm.sock"));
        // the added PHP versions, when one of them runs
        let added_running = std::fs::read_dir(self.path("tmp")).is_ok_and(|entries| {
            entries.flatten().any(|e| {
                let name = e.file_name();
                let name = name.to_string_lossy();
                name.starts_with("php-fpm-") && name.ends_with(".pid")
            })
        });
        !added_running || self.php_shell("phpv_stop_all", &[]) == 0
    }

    // --- MariaDB, the FTP server, the mail catcher -----------------------------

    fn mariadb_start(&self) -> bool {
        remove(&self.path("tmp/mysql.sock"));
        let mut server = Command::new(&self.d.mariadbd_bin);
        server
            .arg(format!("--defaults-file={}", self.path("mariadb/my.cnf")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Err(e) = detach(&mut server).spawn() {
            eprintln!("lamppost: {}: {e}", self.d.mariadbd_bin);
        }
        self.wait_for("mariadb", true, 20)
    }

    fn ftp_start(&self) -> bool {
        let _ = std::fs::create_dir_all(self.path("ftp/logs"));
        let log = self.path("ftp/logs/ftpd.out");
        let Some((out, err)) = append_twice(&log) else { return false };
        let mut server = Command::new(self.path("ftp/lamppost-ftpd"));
        server.arg("--prefix").arg(&self.prefix).stdin(Stdio::null()).stdout(out).stderr(err);
        if let Err(e) = detach(&mut server).spawn() {
            eprintln!("lamppost: {}: {e}", self.path("ftp/lamppost-ftpd"));
        }
        self.wait_for("ftp", true, 10)
    }

    fn mail_start(&self) -> bool {
        // the mail catcher goes into the background itself
        run(Command::new(self.path("mail/mail-catcher")).arg("--prefix").arg(&self.prefix))
            && self.wait_for("mail", true, 10)
    }

    // --- Tomcat ----------------------------------------------------------------

    fn tomcat_start(&self) -> bool {
        let base = self.path("tomcat");
        let home = &self.d.tomcat_home;
        for dir in ["logs", "temp", "work"] {
            let _ = std::fs::create_dir_all(format!("{base}/{dir}"));
        }
        let pid_file = format!("{base}/temp/tomcat.pid");
        let Some((out, err)) = append_twice(&format!("{base}/logs/catalina.out")) else { return false };
        let mut java = Command::new(&self.d.java_bin);
        java.current_dir(&base)
            .arg(format!("-Djava.util.logging.config.file={base}/conf/logging.properties"))
            .args([
                "-Djava.util.logging.manager=org.apache.juli.ClassLoaderLogManager",
                "-Djdk.tls.ephemeralDHKeySize=2048",
                "-Djava.protocol.handler.pkgs=org.apache.catalina.webresources",
                "-Dorg.apache.catalina.security.SecurityListener.UMASK=0027",
                "--add-opens=java.base/java.lang=ALL-UNNAMED",
                "--add-opens=java.base/java.io=ALL-UNNAMED",
                "--add-opens=java.base/java.util=ALL-UNNAMED",
                "--add-opens=java.base/java.util.concurrent=ALL-UNNAMED",
                "--add-opens=java.rmi/sun.rmi.transport=ALL-UNNAMED",
                "--enable-native-access=ALL-UNNAMED",
                "-classpath",
            ])
            .arg(format!("{home}/bin/bootstrap.jar:{home}/bin/tomcat-juli.jar"))
            .arg(format!("-Dcatalina.base={base}"))
            .arg(format!("-Dcatalina.home={home}"))
            .arg(format!("-Djava.io.tmpdir={base}/temp"))
            .args(["org.apache.catalina.startup.Bootstrap", "start"])
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        let mut child = match detach(&mut java).spawn() {
            Ok(child) => child,
            Err(e) => {
                eprintln!("lamppost: {}: {e}", self.d.java_bin);
                eprintln!("  Tomcat exited during startup - see {base}/logs/catalina.out");
                return false;
            }
        };
        let _ = std::fs::write(&pid_file, format!("{}\n", child.id()));
        // the JVM exists long before Tomcat is up (or has given up): wait for the
        // HTTP port, and notice when the process dies instead
        for _ in 0..150 {
            if port_listening(8080) {
                return true;
            }
            if matches!(child.try_wait(), Ok(Some(_))) {
                eprintln!("  Tomcat exited during startup - see {base}/logs/catalina.out");
                remove(&pid_file);
                return false;
            }
            pause(0.2);
        }
        eprintln!("  Tomcat did not open port 8080 within 30 s - see {base}/logs/catalina.out");
        false
    }

    /// LAMPPost's Tomcat base from the installed Tomcat's files.
    fn tomcat_setup(&self) {
        let d = &self.d;
        if d.tomcat_conf.is_empty() {
            return;
        }
        let _ = std::fs::create_dir_all(self.path("tomcat/conf"));
        let _ = std::fs::create_dir_all(self.path("tomcat/webapps"));
        for f in [
            "server.xml",
            "web.xml",
            "context.xml",
            "catalina.properties",
            "catalina.policy",
            "logging.properties",
            "jaspic-providers.xml",
        ] {
            let target = self.path(&format!("tomcat/conf/{f}"));
            if !Path::new(&target).exists() {
                let _ = Command::new("cp")
                    .arg(format!("{}/{f}", d.tomcat_conf))
                    .arg(&target)
                    .stderr(Stdio::null())
                    .status();
            }
        }
        let server = self.path("tomcat/conf/server.xml");
        if is_file(&server) {
            tomcat_localhost_only(&server);
        }
        let webapps = if d.tomcat_webapps.is_empty() { "/var/lib/tomcat/webapps" } else { &d.tomcat_webapps };
        for app in ["ROOT", "manager", "host-manager"] {
            let target = self.path(&format!("tomcat/webapps/{app}"));
            if std::fs::symlink_metadata(&target).is_err() {
                // cp -R copies links as links: nothing outside is followed
                let _ = Command::new("cp")
                    .arg("-R")
                    .arg(format!("{webapps}/{app}"))
                    .arg(&target)
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    // --- installing missing modules --------------------------------------------

    /// The Apache module list for the Apache now installed.
    fn generate_apache_modules(&self) {
        let d = &self.d;
        let listed = Command::new(&d.apache_bin).arg("-l").stderr(Stdio::null()).output();
        let builtin: Vec<String> = listed
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
            .lines()
            .map(|line| line.replace(' ', ""))
            .filter_map(|line| line.strip_prefix("mod_").and_then(|l| l.strip_suffix(".c")).map(String::from))
            .collect();
        let mut text = format!(
            "# Apache modules for {} - generated by LAMPPost.\n# Built-in modules are skipped; they cannot be loaded again.\n\n",
            d.apache_bin
        );
        for m in [
            "mpm_event", "unixd", "authz_core", "authz_host", "authz_user", "authn_core", "authn_file",
            "auth_basic", "access_compat", "log_config", "mime", "dir", "autoindex", "alias", "rewrite",
            "headers", "env", "setenvif", "expires", "filter", "deflate", "status", "vhost_alias", "proxy",
            "proxy_fcgi", "socache_shmcb", "ssl", "http2",
        ] {
            if builtin.iter().any(|b| b == m) {
                text.push_str(&format!("# {m} is built into this Apache\n"));
            } else if is_file(&format!("{}/mod_{m}.so", d.apache_moddir)) {
                text.push_str(&format!("LoadModule {m}_module {}/mod_{m}.so\n", d.apache_moddir));
            } else {
                text.push_str(&format!("# mod_{m}.so was not found in {}\n", d.apache_moddir));
            }
        }
        let file = self.path("apache/conf/extra/httpd-modules.conf");
        if let Err(e) = std::fs::write(&file, text) {
            eprintln!("lamppost: {file}: {e}");
        }
    }

    /// The distribution packages a module needs. On macOS these are Homebrew
    /// formulae. The FTP server and the mail catcher need none: they are
    /// LAMPPost's own programs.
    fn module_packages(&self, m: &str) -> &'static [&'static str] {
        match (self.d.family.as_str(), m) {
            ("brew", "apache") => &["httpd", "php", "phpmyadmin"],
            ("brew", "mariadb") => &["mariadb"],
            ("brew", "tomcat") => &["tomcat"],
            ("deb", "apache") => &[
                "apache2", "php-fpm", "php-cli", "php-mysql", "php-gd", "php-mbstring", "php-intl", "php-xml",
                "php-zip", "phpmyadmin",
            ],
            ("deb", "mariadb") => &["mariadb-server", "mariadb-client"],
            ("deb", "tomcat") => &["tomcat10", "tomcat10-admin"],
            ("brew" | "deb", _) => &[],
            (_, "apache") => &[
                "httpd", "mod_ssl", "php-fpm", "php-cli", "php-mysqlnd", "php-gd", "php-mbstring", "php-intl",
                "php-xml", "php-pecl-zip", "php-sodium", "phpMyAdmin",
            ],
            (_, "mariadb") => &["mariadb-server", "mariadb"],
            (_, "tomcat") => &["tomcat", "tomcat-webapps", "tomcat-admin-webapps"],
            _ => &[],
        }
    }

    /// One package per entry, no duplicates.
    fn missing_packages(&self, mods: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in mods {
            for p in self.module_packages(m) {
                if !distro::package_installed(&self.d, p) && !out.iter().any(|o| o == p) {
                    out.push(p.to_string());
                }
            }
        }
        out
    }

    /// What a freshly installed module needs in the prefix.
    fn prepare_module(&self, m: &str) {
        let d = &self.d;
        match m {
            "apache" if executable(&d.apache_bin) => self.generate_apache_modules(),
            "mariadb" => {
                if !Path::new(&self.path("mariadb/data/mysql")).is_dir() && executable(&d.mariadb_install_db) {
                    println!("Initialising the database");
                    let mut init = Command::new(&d.mariadb_install_db);
                    init.arg(format!("--defaults-file={}", self.path("mariadb/my.cnf")));
                    if !d.mariadb_basedir.is_empty() {
                        init.arg(format!("--basedir={}", d.mariadb_basedir));
                    }
                    init.args(["--auth-root-authentication-method=normal", "--skip-test-db"]);
                    if let Some((out, err)) = truncate_twice(&self.path("mariadb/install-db.log")) {
                        let _ = init.stdout(out).stderr(err).status();
                    }
                }
            }
            // Homebrew's Tomcat files are readable for you; on Linux the root
            // step has copied them already
            "tomcat" if d.family == "brew" => self.tomcat_setup(),
            _ => {}
        }
    }

    fn install_modules(&mut self, mods: &[&str]) -> i32 {
        let missing = self.missing_packages(mods);
        let list: String = missing.iter().map(|p| format!("{p} ")).collect();
        if self.d.family == "brew" {
            // macOS: Homebrew installs as you - no password at all
            if missing.is_empty() {
                println!("All required packages are installed");
            } else {
                println!("Installing: {list}");
                if !self.brew_install(&missing) {
                    eprintln!("Installation did not complete");
                    return 1;
                }
            }
            for m in mods {
                self.prepare_module(m);
            }
            println!("Ready");
            return 0;
        }
        // Tomcat's configuration can only be copied as root (root-only on Debian)
        let need_root =
            !missing.is_empty() || mods.iter().any(|m| *m == "tomcat" && !is_file(&self.path("tomcat/conf/server.xml")));
        if !need_root {
            println!("All required packages are installed");
        } else {
            if !missing.is_empty() {
                println!("Installing: {list}");
            }
            // root gets module names only and works out the packages itself
            // SAFETY: getuid() has no preconditions
            let user = process::user_name(unsafe { libc::getuid() });
            let rc = match Command::new("pkexec").arg(self.path("lamppost")).arg("__root-install").arg(user).args(mods).status()
            {
                Ok(status) => process::exit_code(status),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!("lamppost: pkexec: command not found");
                    127
                }
                Err(e) => {
                    eprintln!("lamppost: pkexec: {e}");
                    126
                }
            };
            if rc != 0 {
                eprintln!("Installation did not complete (exit code {rc})");
                return rc;
            }
            self.redetect(); // the new programs are there now
        }
        for m in mods {
            self.prepare_module(m);
        }
        println!("Ready");
        0
    }

    fn brew_install(&mut self, formulae: &[String]) -> bool {
        if !executable(&self.d.brew_bin) {
            eprintln!("lamppost: Homebrew is not installed (see https://brew.sh)");
            return false;
        }
        if !run(Command::new(&self.d.brew_bin).arg("install").args(formulae)) {
            return false;
        }
        self.redetect();
        true
    }

    /// Runs through pkexec: <owner> <module...>.
    fn root_install(&mut self, args: &[&str]) -> i32 {
        // SAFETY: geteuid() has no preconditions
        if unsafe { libc::geteuid() } != 0 {
            eprintln!("lamppost: __root-install must run as root");
            return 1;
        }
        let Some((owner, mods)) = args.split_first() else {
            eprintln!("lamppost: __root-install needs a user");
            return 1;
        };
        if !process::user_exists(owner) {
            eprintln!("lamppost: unknown user {owner}");
            return 1;
        }
        for m in mods {
            if !ALL_MODULES.contains(m) {
                eprintln!("lamppost: unknown module '{m}'");
                return 2;
            }
        }
        let packages = self.missing_packages(mods);
        if !packages.is_empty() {
            let done = if self.d.family == "deb" {
                run(Command::new("apt-get").args(["update", "-qq"]))
                    && run(Command::new("apt-get")
                        .env("DEBIAN_FRONTEND", "noninteractive")
                        .args(["install", "-y"])
                        .args(&packages))
            } else {
                run(Command::new("dnf").args(["install", "-y"]).args(&packages))
            };
            if !done {
                return 1;
            }
        }
        self.redetect();
        let mut rc = 0;
        for m in mods {
            rc = 0;
            // Tomcat's configuration is root-only on some distributions
            if *m == "tomcat" && !self.d.tomcat_conf.is_empty() {
                self.tomcat_setup();
                // chown -R changes links themselves, never what they point to
                let changed = Command::new("chown").arg("-R").arg(format!("{owner}:")).arg(self.path("tomcat")).status();
                rc = changed.map(process::exit_code).unwrap_or(1);
            }
        }
        rc
    }

    // --- handing over -----------------------------------------------------------

    /// "lamppost php": php-versions.sh, run by bash; returns its exit code.
    fn php_shell(&self, body: &str, args: &[OsString]) -> i32 {
        let bash = if self.d.bash_bin.is_empty() { "bash" } else { &self.d.bash_bin };
        let status = Command::new(bash)
            .arg("-c")
            .arg(format!("{PHPV_SHELL}{body}"))
            .arg("lamppost")
            .arg(&self.prefix)
            .args(args)
            .status();
        match status {
            Ok(status) => process::exit_code(status),
            Err(e) => {
                eprintln!("lamppost: {bash}: {e}");
                127
            }
        }
    }

    /// Becomes one of LAMPPost's readers: "<program> --prefix <prefix> <args>".
    fn hand_over(&self, program: &str, args: &[OsString]) -> i32 {
        if !executable(program) {
            eprintln!("lamppost: {program} is missing - install LAMPPost again.");
            return 3;
        }
        let e = Command::new(program).arg("--prefix").arg(&self.prefix).args(args).exec();
        eprintln!("lamppost: {program}: {e}");
        126
    }

    /// The optional addons bring their own command line tools.
    fn addon(&self, cmd: &str, args: &[OsString]) -> i32 {
        let addon = if cmd == "app" { "node" } else { "db" };
        let program = self.path(&format!("addons/{addon}/bin/lamppost-{addon}"));
        if !executable(&program) {
            eprintln!("lamppost: '{cmd}' needs the lamppost-{addon} addon.");
            eprintln!("  Install the lamppost-{addon} package, or run ./install.sh --with-{addon} in the source tree.");
            return 3;
        }
        let api = addon_api(&self.path(&format!("addons/{addon}/addon.ini")));
        if api != "1" {
            let shown = if api.is_empty() { "unknown" } else { &api };
            eprintln!("lamppost: lamppost-{addon} uses addon API '{shown}', this LAMPPost supports API 1.");
            eprintln!("  Update LAMPPost and lamppost-{addon} to the same release.");
            return 1;
        }
        let e = Command::new(&program).args(args).exec();
        eprintln!("lamppost: {program}: {e}");
        126
    }
}

/// The first "api = <value>" line of an addon.ini, anywhere in the file
/// (what follows the "=" and its spaces, up to the end of the line).
fn addon_api(file: &str) -> String {
    let space = |c: char| matches!(c, ' ' | '\t' | '\x0B' | '\x0C' | '\r');
    let Ok(bytes) = std::fs::read(file) else { return String::new() };
    for line in String::from_utf8_lossy(&bytes).split('\n') {
        if let Some(rest) = line.trim_start_matches(space).strip_prefix("api")
            && let Some(value) = rest.trim_start_matches(space).strip_prefix('=')
        {
            return value.trim_start_matches(space).to_string();
        }
    }
    String::new()
}

/// Tomcat's own connector on 8080 only for this computer (the first one in
/// server.xml). The file is rewritten in place, so it keeps owner and mode.
fn tomcat_localhost_only(file: &str) {
    let Ok(text) = std::fs::read_to_string(file) else { return };
    if text.contains(r#"address="127.0.0.1""#) {
        return;
    }
    let mut changed = text.replacen(r#"<Connector port="8080""#, r#"<Connector port="8080" address="127.0.0.1""#, 1);
    if !changed.is_empty() && !changed.ends_with('\n') {
        changed.push('\n');
    }
    let _ = std::fs::write(file, changed);
}

/// A log file opened for appending, twice: for stdout and stderr.
fn append_twice(path: &str) -> Option<(std::fs::File, std::fs::File)> {
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(file) => Some((file.try_clone().ok()?, file)),
        Err(e) => {
            eprintln!("lamppost: {path}: {e}");
            None
        }
    }
}

/// A log file emptied, twice: for stdout and stderr.
fn truncate_twice(path: &str) -> Option<(std::fs::File, std::fs::File)> {
    match std::fs::File::create(path) {
        Ok(file) => Some((file.try_clone().ok()?, file)),
        Err(e) => {
            eprintln!("lamppost: {path}: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules() {
        assert_eq!(load_modules(&["all", "apache"]), ALL_MODULES);
        assert_eq!(load_modules(&["mysql", "filezilla", "mercury", "mariadb"]), ["mariadb", "ftp", "mail"]);
    }

    #[test]
    fn api_line() {
        let dir = std::env::temp_dir().join(format!("lamppost-api-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("addon.ini");
        let path = file.to_string_lossy().into_owned();
        std::fs::write(&file, "[addon]\nname = x\n  api =  1\napi = 2\n").unwrap();
        assert_eq!(addon_api(&path), "1");
        std::fs::write(&file, "[addon]\napikey = 3\napi=4 \n").unwrap();
        assert_eq!(addon_api(&path), "4 ");
        assert_eq!(addon_api(&dir.join("missing").to_string_lossy()), "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn localhost_only() {
        let dir = std::env::temp_dir().join(format!("lamppost-tomcat-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("server.xml");
        let path = file.to_string_lossy().into_owned();
        std::fs::write(&file, "<Connector port=\"8080\" protocol=\"HTTP/1.1\"/>\n<Connector port=\"8080\"/>").unwrap();
        tomcat_localhost_only(&path);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "<Connector port=\"8080\" address=\"127.0.0.1\" protocol=\"HTTP/1.1\"/>\n<Connector port=\"8080\"/>\n"
        );
        tomcat_localhost_only(&path);
        assert_eq!(std::fs::read_to_string(&file).unwrap().matches("127.0.0.1").count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
