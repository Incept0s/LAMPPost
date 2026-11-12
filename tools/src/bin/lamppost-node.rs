//! lamppost-node - LAMPPost's apps (the lamppost-node addon): Vite and other
//! npm dev servers, run as "lamppost app". Each app is registered in
//! /opt/lamppost/apps/<name>/ and runs as your user on 127.0.0.1, from its
//! own project folder. This was addons/node/bin/lamppost-node; tests/node.sh
//! holds it to the same output.
use lamppost_tools::addon::{self, Addon, ini_get, ini_set, ini_true, install_hint, now_iso, valid_name};
use lamppost_tools::distro::{Distro, executable, version_cmp};
use lamppost_tools::json::Parsed;
use lamppost_tools::process::{self, detach, pid_alive, pid_is, read_pid};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const USAGE: &str = r#"LAMPPost apps (the lamppost-node addon): Vite and other npm dev servers,
run as "lamppost app"

  lamppost app list                           all apps in a table
  lamppost app new <name> --template <t> [--in <folder>] [--port N] [--node <id>] [--autostart]
                                              a new Vite project, installed and added
  lamppost app add <name> --path <dir> [--port N] [--command "..."] [--node <id>] [--autostart]
  lamppost app start|stop|restart [name...]   no name: every app
  lamppost app status [name]                  state as INI, for scripts
  lamppost app logs <name>                    follow its output (Ctrl+C ends)
  lamppost app install <name> [--dev] [package...]
                                              npm install in the app's project
  lamppost app remove <name>                  unregister; the project is not touched

  lamppost app nodes [--installed]            Node.js versions: installed, available (INI)
  lamppost app node-install <distro-24|26|v26.1.0>  from the distribution (Homebrew) or nodejs.org
  lamppost app node-remove <v26.1.0>          a nodejs.org version no app uses
  lamppost app default-node [<id>]            show or change the default Node.js
  lamppost app use-node <name> <id|default>   one app's Node.js ("default": follow it)
  lamppost app node                           the default Node.js and its npm (INI)

Each app is registered in /opt/lamppost/apps/<name>/ and runs as your user
on 127.0.0.1, from its own project folder."#;

const BASE_PORT: u32 = 5173;
/// $PORT is the app's port from instance.ini, set when it starts.
const DEFAULT_COMMAND: &str = "npm run dev -- --host 127.0.0.1 --port $PORT --strictPort";

/// The templates of "npm create vite" that LAMPPost offers.
const TEMPLATES: [&str; 16] = [
    "react", "react-ts", "react-swc", "react-swc-ts", "vue", "vue-ts", "svelte", "svelte-ts", "preact", "preact-ts",
    "solid", "solid-ts", "lit", "lit-ts", "vanilla", "vanilla-ts",
];

/// What the project's Vite needs from Node: Vite's own package.json says it
/// (engines.node) once node_modules exists; before that, the major version
/// in the project's package.json. Run by the app's own Node.js.
const VITE_JS: &str = r#"
        const fs = require("fs"), dir = process.argv[1];
        const read = (f) => { try { return JSON.parse(fs.readFileSync(f, "utf8")); } catch { return null; } };
        const own = read(dir + "/node_modules/vite/package.json");
        if (own) { console.log(own.version + " " + ((own.engines || {}).node || "")); process.exit(0); }
        const pkg = read(dir + "/package.json") || {};
        const want = (pkg.devDependencies || {}).vite || (pkg.dependencies || {}).vite || "";
        console.log(want.replace(/^[^0-9]*/, ""));
    "#;

struct App {
    name: String,
    dir: String,
    ini: String,
    port: String,
    path: String,
    command: String,
}

struct Node {
    a: Addon,
    d: Distro,
    nodes: String,
}

fn usage() -> ! {
    println!("{USAGE}");
    std::process::exit(2);
}

fn main() {
    // like the shell: a reader that goes away ends the program quietly; and
    // what is written here is yours alone
    // SAFETY: called before any other thread exists
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::umask(0o077);
    }
    let (_, prefix) = addon::locate();
    let d = Distro::detect();
    for (name, value) in d.vars() {
        // SAFETY: the program has a single thread
        unsafe { std::env::set_var(name, value) };
    }
    let n = Node { nodes: format!("{prefix}/node"), a: Addon { root: format!("{prefix}/apps"), prefix, prog: "lamppost app" }, d };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let rest: Vec<String> = args.iter().skip(1).cloned().collect();
    let code = match cmd {
        "list" => {
            if !rest.is_empty() {
                usage();
            }
            n.list()
        }
        "add" => n.add(&rest),
        "start" => n.start(&rest),
        "stop" => n.stop(&rest),
        "restart" => {
            n.stop(&rest);
            n.start(&rest)
        }
        "status" => {
            if rest.len() > 1 {
                usage();
            }
            n.status(&rest)
        }
        "logs" => n.logs(&rest),
        "remove" => n.remove(&rest),
        "node" => {
            if !rest.is_empty() {
                usage();
            }
            n.node()
        }
        "nodes" => n.nodes(&rest),
        "node-install" => n.node_install(&rest),
        "node-remove" => n.node_remove(&rest),
        "use-node" => n.use_node(&rest),
        "default-node" => n.default_node(&rest),
        "install" => n.install(&rest),
        "new" => n.new_app(&rest),
        _ => usage(),
    };
    std::process::exit(code);
}

fn sleep(seconds: f64) {
    std::thread::sleep(std::time::Duration::from_secs_f64(seconds));
}

fn dirname(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => "/".into(),
        Some(at) => path[..at].to_string(),
        None => ".".into(),
    }
}

/// `readlink -f`, "" when it cannot be resolved.
fn resolved(path: &str) -> String {
    std::fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `node --version | tr -d v`
fn node_version(node: &str) -> String {
    Command::new(node)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').replace('v', ""))
        .unwrap_or_default()
}

/// a >= b, both dotted (`sort -V`)
fn version_ge(a: &str, b: &str) -> bool {
    version_cmp(b, a) != std::cmp::Ordering::Greater
}

/// Does this Node version satisfy an engines range like Vite's own
/// "^20.19.0 || >=22.12.0"? Unknown kinds of clauses are not held against it.
fn node_satisfies(have: &str, range: &str) -> bool {
    let mut found = false;
    for clause in range.split('|') {
        let clause: String = clause.chars().filter(|c| *c != ' ').collect();
        if clause.is_empty() {
            continue;
        }
        if let Some(want) = clause.strip_prefix('^') {
            found = true;
            let major = want.split('.').next().unwrap_or("");
            if have.split('.').next().unwrap_or("") == major && version_ge(have, want) {
                return true;
            }
        } else if let Some(want) = clause.strip_prefix(">=") {
            found = true;
            if version_ge(have, want) {
                return true;
            }
        }
    }
    !found
}

/// Only registry packages: a name (react, @tanstack/react-query), optionally
/// with a version or tag after "@". No options, paths, URLs or git sources.
fn valid_package(p: &str) -> bool {
    let re = regex::Regex::new(r"^(@[a-z0-9][a-z0-9._~-]*/)?[a-z0-9][a-z0-9._~-]*(@[A-Za-z0-9._~^<>=*|+-]+)?$")
        .expect("a valid pattern");
    re.is_match(p)
}

/// "distro-[0-9]*" or "v[0-9]*" (shell patterns)
fn node_id_kind(id: &str) -> bool {
    let digit_after = |p: &str| id.strip_prefix(p).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    digit_after("distro-") || digit_after("v")
}

/// nodejs.org's name for this machine
fn node_arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("x64"),
        "aarch64" => Some("arm64"),
        _ => None,
    }
}

fn machine() -> String {
    Command::new("uname").arg("-m").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// A command's stdout and stderr in one stream, as `2>&1` gives them.
fn combined(command: &mut Command) -> (bool, String) {
    let Ok((mut reader, writer)) = std::io::pipe() else { return (false, String::new()) };
    let Ok(writer2) = writer.try_clone() else { return (false, String::new()) };
    command.stdout(writer).stderr(writer2);
    let child = command.spawn();
    // the parent's copies must close, or the read never ends
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = child else {
        return (false, format!("{}: cannot run", command.get_program().to_string_lossy()));
    };
    let mut bytes = Vec::new();
    let _ = reader.read_to_end(&mut bytes);
    let ok = child.wait().is_ok_and(|s| s.success());
    (ok, String::from_utf8_lossy(&bytes).into_owned())
}

/// The newest release of each supported major version, from nodejs.org's
/// release list: (version, lts codename or ""), newest first. Supported: the
/// newest major ("Current"), and even majors (the long-term ones) until 36
/// months after their first release - the end of their support.
fn official_releases() -> Vec<(String, String)> {
    let Ok(out) = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", "https://nodejs.org/dist/index.json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Some(parsed) = Parsed::parse(&String::from_utf8_lossy(&out.stdout)) else { return Vec::new() };
    let releases = parsed.as_list();
    let major_of = |v: &str| v.trim_start_matches('v').split('.').next().and_then(|m| m.parse::<u64>().ok());
    let mut first: std::collections::BTreeMap<u64, String> = std::collections::BTreeMap::new();
    for r in releases {
        let (Some(version), Some(date)) = (r.get("version").and_then(Parsed::as_str), r.get("date").and_then(Parsed::as_str))
        else {
            continue;
        };
        let Some(major) = major_of(version) else { continue };
        let entry = first.entry(major).or_insert_with(|| date.to_string());
        if date < entry.as_str() {
            *entry = date.to_string();
        }
    }
    let Some(newest) = first.keys().max().copied() else { return Vec::new() };
    let cutoff = (chrono::Local::now().date_naive() - chrono::Duration::days(36 * 30)).format("%Y-%m-%d").to_string();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for r in releases {
        let Some(version) = r.get("version").and_then(Parsed::as_str) else { continue };
        let version = version.trim_start_matches('v');
        let Some(major) = major_of(version) else { continue };
        if !seen.insert(major) {
            continue;
        }
        if major == newest || (major % 2 == 0 && first.get(&major).is_some_and(|d| *d >= cutoff)) {
            let lts = r.get("lts").filter(|l| l.truthy()).and_then(Parsed::as_str).unwrap_or("");
            out.push((version.to_string(), lts.to_string()));
        }
    }
    out
}

/// `sha256sum` (or macOS's `shasum -a 256`) of a file.
fn sha256_of(file: &str) -> String {
    let out = if lamppost_tools::distro::in_path("sha256sum") {
        Command::new("sha256sum").arg(file).output()
    } else {
        Command::new("shasum").args(["-a", "256", file]).output()
    };
    out.map(|o| String::from_utf8_lossy(&o.stdout).split(' ').next().unwrap_or("").to_string()).unwrap_or_default()
}

impl Node {
    fn err(&self, message: &str) {
        self.a.err(message);
    }

    fn os(&self) -> &'static str {
        if self.d.is_macos() { "darwin" } else { "linux" }
    }

    fn node_packages(&self) -> &'static str {
        if self.d.family == "brew" { "node" } else { "nodejs npm" }
    }

    fn npm_packages(&self) -> &'static str {
        if self.d.family == "brew" { "node" } else { "npm" }
    }

    fn node_missing(&self) {
        self.err(&format!("Node.js is not installed. Install it with: {}", install_hint(&self.d.family, self.node_packages())));
    }

    fn use_app(&self, name: &str) -> Result<App, i32> {
        let dir = format!("{}/{name}", self.a.root);
        let ini = format!("{dir}/instance.ini");
        if !valid_name(name) || !Path::new(&ini).is_file() {
            self.err(&format!("no app '{name}' (see: lamppost app list)"));
            return Err(2);
        }
        let command = ini_get(&ini, "command");
        Ok(App {
            name: name.to_string(),
            port: ini_get(&ini, "port"),
            path: ini_get(&ini, "path"),
            command: if command.is_empty() { DEFAULT_COMMAND.to_string() } else { command },
            dir,
            ini,
        })
    }

    fn names_or_all(&self, names: &[String]) -> Vec<String> {
        if names.is_empty() {
            return self.a.instances();
        }
        for n in names {
            if !(valid_name(n) && Path::new(&format!("{}/{n}/instance.ini", self.a.root)).is_file()) {
                self.err(&format!("no app '{n}' (see: lamppost app list)"));
                std::process::exit(2);
            }
        }
        names.to_vec()
    }

    // --- Node.js versions ---------------------------------------------------------------
    // Every Node.js an app can use is a folder in /opt/lamppost/node/<id>/bin
    // with node and npm side by side; "distribution" is the distribution's own
    // /usr/bin/node. Apps without their own choice follow the default.

    /// Link folders for the distribution's extra versions.
    fn distro_links(&self) {
        let default = resolved(if self.d.node_bin.is_empty() { "/nonexistent" } else { &self.d.node_bin });
        let mut found: Vec<(String, String)> = Vec::new();
        let mut names: Vec<String> = std::fs::read_dir("/usr/bin")
            .map(|e| e.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.sort();
        for name in names {
            if let Some(major) = name.strip_prefix("node-")
                && major.starts_with(|c: char| c.is_ascii_digit())
            {
                found.push((format!("/usr/bin/{name}"), major.to_string()));
            }
        }
        if !self.d.brew_prefix.is_empty() {
            for name in addon::sorted_dirs(&format!("{}/opt", self.d.brew_prefix)) {
                if let Some(major) = name.strip_prefix("node@")
                    && major.starts_with(|c: char| c.is_ascii_digit())
                {
                    found.push((format!("{}/opt/{name}/bin/node", self.d.brew_prefix), major.to_string()));
                }
            }
        }
        for (f, major) in found {
            if !executable(&f) || !major.bytes().all(|c| c.is_ascii_digit()) || resolved(&f) == default {
                continue; // that one is "default"
            }
            let d = format!("{}/distro-{major}/bin", self.nodes);
            if std::fs::create_dir_all(&d).is_err() {
                return;
            }
            let link = |target: &str, name: &str| {
                let at = format!("{d}/{name}");
                let _ = std::fs::remove_file(&at);
                let _ = std::os::unix::fs::symlink(target, at);
            };
            link(&f, "node");
            if f.contains("/opt/node@") {
                // Homebrew keeps node, npm and npx together
                link(&format!("{}/npm", dirname(&f)), "npm");
                link(&format!("{}/npx", dirname(&f)), "npx");
            } else {
                for tool in ["npm", "npx"] {
                    let target = format!("/usr/bin/{tool}-{major}");
                    if executable(&target) {
                        link(&target, tool);
                    }
                }
            }
        }
        // folders whose package was removed since
        for name in addon::sorted_dirs(&self.nodes) {
            if name.starts_with("distro-") && !Path::new(&format!("{}/{name}/bin/node", self.nodes)).exists() {
                let _ = std::fs::remove_dir_all(format!("{}/{name}", self.nodes));
            }
        }
    }

    /// The node binary of an installed version.
    fn node_path(&self, id: &str) -> Option<String> {
        match id {
            "distribution" => executable(&self.d.node_bin).then(|| self.d.node_bin.clone()),
            "default" => self.node_path(&self.default_id()),
            _ if node_id_kind(id) => {
                let path = format!("{}/{id}/bin/node", self.nodes);
                executable(&path).then_some(path)
            }
            _ => None,
        }
    }

    /// The default version: the chosen one while it is installed, else the
    /// distribution's (so a removed folder never leaves apps without Node.js).
    fn default_id(&self) -> String {
        let id = ini_get(&format!("{}/default.ini", self.nodes), "default");
        if node_id_kind(&id) && executable(&format!("{}/{id}/bin/node", self.nodes)) {
            return id;
        }
        "distribution".into()
    }

    fn default_path(&self) -> String {
        self.node_path(&self.default_id()).unwrap_or_default()
    }

    /// An app's own choice, or else the default.
    fn app_node(&self, app: &App) -> String {
        let node = ini_get(&app.ini, "node");
        if node.is_empty() { self.default_path() } else { node }
    }

    /// How many apps run with this node binary (own choice or default).
    fn apps_using(&self, node: &str) -> usize {
        let default = self.default_path();
        self.a
            .instance_files()
            .iter()
            .filter(|ini| {
                let own = ini_get(ini, "node");
                (if own.is_empty() { &default } else { &own }) == node
            })
            .count()
    }

    // --- running an app ---------------------------------------------------------------
    // The app runs under a bash that stays its parent: its command line carries
    // the app's folder, and it leads the process group, so stopping ends npm,
    // the shell and Vite alike.

    fn app_pid(&self, app: &App) -> Option<String> {
        let pid = read_pid(Path::new(&format!("{}/run/app.pid", app.dir)));
        pid_is(&pid, &format!("lamppost-app {} ", app.dir)).then_some(pid)
    }

    fn state(&self, app: &App) -> &'static str {
        if self.app_pid(app).is_some() { "running" } else { "stopped" }
    }

    /// What the project's Vite needs from Node: fails with a clear message
    /// when this Node.js is too old.
    fn vite_check(&self, app: &App, node: &str) -> bool {
        let have = node_version(node);
        let out = Command::new(node)
            .arg("-e")
            .arg(VITE_JS)
            .arg(&app.path)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string())
            .unwrap_or_default();
        if out.is_empty() {
            return true; // not a Vite project
        }
        let (vite, mut range) = match out.split_once(' ') {
            Some((v, r)) => (v.to_string(), r.to_string()),
            None => (out.clone(), out.clone()),
        };
        if range == vite {
            range = match vite.split('.').next().unwrap_or("") {
                "4" => "^14.18.0 || >=16.0.0",
                "5" => "^18.0.0 || >=20.0.0",
                "6" => "^18.0.0 || ^20.0.0 || >=22.0.0",
                _ => "^20.19.0 || >=22.12.0",
            }
            .to_string();
        }
        if node_satisfies(&have, &range) {
            return true;
        }
        self.err(&format!("{}: Vite {vite} needs Node.js {range}, but {node} is {have}.", app.name));
        self.err(&format!(
            "Choose a newer Node.js for it: Apps tab, its menu, Node.js version - or: lamppost app use-node {} <version>",
            app.name
        ));
        false
    }

    /// 0, 1, or 3 when there is no Node.js.
    fn app_start(&self, app: &App) -> i32 {
        let name = &app.name;
        if !Path::new(&app.path).is_dir() {
            self.err(&format!("{name}: the project folder {} does not exist", app.path));
            return 1;
        }
        let node = self.app_node(app);
        if !ini_get(&app.ini, "node").is_empty() && !executable(&node) {
            self.err(&format!("{name}: \"node = {node}\" in {} is not an executable Node.js", app.ini));
            return 1;
        }
        if !executable(&node) {
            self.node_missing();
            return 3;
        }
        if Path::new(&format!("{}/package.json", app.path)).is_file() && !Path::new(&format!("{}/node_modules", app.path)).is_dir()
        {
            self.err(&format!("{name}: its packages are not installed yet. Run: cd {} && npm install", app.path));
            return 1;
        }
        if !self.vite_check(app, &node) {
            return 1;
        }
        let listens = |port: &str| addon::listening_ports().iter().any(|p| p.to_string() == port);
        if listens(&app.port) {
            self.err(&format!("{name}: port {} is already in use by another program", app.port));
            return 1;
        }
        let dir = &app.dir;
        let _ = std::fs::create_dir_all(format!("{dir}/logs"));
        let _ = std::fs::create_dir_all(format!("{dir}/run"));
        let log = format!("{dir}/logs/app.log");
        addon::rotate_log(&log);
        let opened = std::fs::OpenOptions::new().create(true).append(true).open(&log);
        let Ok(mut file) = opened else {
            self.err(&format!("cannot write {log}"));
            return 1;
        };
        {
            use std::io::Write;
            let _ = write!(file, "\n--- {}: {}\n", chrono::Local::now().format("%F %T"), app.command);
        }
        let Ok(file2) = file.try_clone() else { return 1 };
        let path = format!("{}:{}", dirname(&node), std::env::var("PATH").unwrap_or_default());
        let mut shell = Command::new("bash");
        shell
            .args(["-c", r#"cd "$2" || exit 1; eval "$3"; exit $?"#, "lamppost-app", dir, &app.path, &app.command])
            .env("PORT", &app.port)
            .env("PATH", path)
            .stdin(Stdio::null())
            .stdout(file)
            .stderr(file2);
        let mut child = match detach(&mut shell).spawn() {
            Ok(child) => child,
            Err(e) => {
                self.err(&format!("bash: {e}"));
                return 1;
            }
        };
        let pid = child.id().to_string();
        let _ = std::fs::write(format!("{dir}/run/app.pid"), format!("{pid}\n"));
        // ready means listening, not just started (npm and Vite take a moment)
        for _ in 0..150 {
            if listens(&app.port) {
                return 0;
            }
            if matches!(child.try_wait(), Ok(Some(_))) {
                self.err(&format!("{name} exited during startup - see {log}:"));
                let text = std::fs::read_to_string(&log).unwrap_or_default();
                let lines: Vec<&str> = text.lines().collect();
                for line in &lines[lines.len().saturating_sub(5)..] {
                    eprintln!("  {line}");
                }
                let _ = std::fs::remove_file(format!("{dir}/run/app.pid"));
                return 1;
            }
            sleep(0.2);
        }
        self.err(&format!("{name} did not open port {} within 30 s - see {log}", app.port));
        1
    }

    fn app_stop(&self, app: &App) {
        let Some(pid) = self.app_pid(app) else { return };
        let group = format!("-{pid}");
        if process::signal(&group, libc::SIGTERM).is_err()
            && let Err(e) = process::signal(&pid, libc::SIGTERM)
        {
            eprintln!("lamppost app: kill: {e}");
        }
        for _ in 0..50 {
            if !pid_alive(&pid) {
                let _ = std::fs::remove_file(format!("{}/run/app.pid", app.dir));
                return;
            }
            sleep(0.2);
        }
        let _ = process::signal(&group, libc::SIGKILL);
        let _ = std::fs::remove_file(format!("{}/run/app.pid", app.dir));
    }

    // --- commands ---------------------------------------------------------------------

    fn add(&self, args: &[String]) -> i32 {
        let (mut name, mut path, mut port, mut command, mut autostart) =
            (String::new(), String::new(), String::new(), String::new(), "no");
        let mut node_id = String::new();
        let mut at = 0;
        while at < args.len() {
            let arg = args[at].as_str();
            let value_of = |at: usize| -> String {
                if at + 1 >= args.len() {
                    usage();
                }
                args[at + 1].clone()
            };
            match arg {
                "--node" => {
                    node_id = value_of(at);
                    at += 2;
                }
                "--path" => {
                    path = value_of(at);
                    at += 2;
                }
                "--port" => {
                    port = value_of(at);
                    at += 2;
                }
                "--command" => {
                    command = value_of(at);
                    at += 2;
                }
                "--autostart" => {
                    autostart = "yes";
                    at += 1;
                }
                _ if arg.starts_with("--node=") => {
                    node_id = arg["--node=".len()..].to_string();
                    at += 1;
                }
                _ if arg.starts_with("--path=") => {
                    path = arg["--path=".len()..].to_string();
                    at += 1;
                }
                _ if arg.starts_with("--port=") => {
                    port = arg["--port=".len()..].to_string();
                    at += 1;
                }
                _ if arg.starts_with("--command=") => {
                    command = arg["--command=".len()..].to_string();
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
                    name = arg.to_string();
                    at += 1;
                }
            }
        }
        if name.is_empty() || path.is_empty() {
            usage();
        }
        if !valid_name(&name) {
            self.err(&format!("invalid name '{name}': 2-31 characters, a-z, 0-9 and '-', starting with a letter"));
            return 2;
        }
        if !Path::new(&path).is_dir() {
            self.err(&format!("{path} is not a folder"));
            return 1;
        }
        let path = absolute(&path);
        let package = format!("{path}/package.json");
        if command.is_empty() && !Path::new(&package).is_file() {
            self.err(&format!("{path} has no package.json - not an npm project (or give --command)"));
            return 1;
        }
        let engine = if std::fs::read(&package).is_ok_and(|t| t.windows(6).any(|w| w == b"\"vite\"")) { "vite" } else { "npm" };
        let mut node = String::new();
        if !node_id.is_empty() && node_id != "default" {
            let _ = std::fs::create_dir_all(&self.nodes);
            self.distro_links();
            match self.node_path(&node_id) {
                Some(p) => node = p,
                None => {
                    self.err(&format!("Node.js {node_id} is not installed (see: lamppost app nodes)"));
                    return 1;
                }
            }
        }
        let Some(_lock) = self.a.lock() else { return 1 };
        let dir = format!("{}/{name}", self.a.root);
        if std::fs::symlink_metadata(&dir).is_ok() {
            self.err(&format!("an app named '{name}' already exists"));
            return 1;
        }
        if !port.is_empty() {
            if let Err(why) = self.a.port_usable(&port, None) {
                self.err(&format!("port {port} cannot be used: {why}"));
                return 1;
            }
        } else {
            match self.a.next_port(BASE_PORT) {
                Some(p) => port = p.to_string(),
                None => {
                    self.err(&format!("no free port found from {BASE_PORT} upwards"));
                    return 1;
                }
            }
        }
        if std::fs::create_dir_all(format!("{dir}/logs")).is_err() || std::fs::create_dir_all(format!("{dir}/run")).is_err() {
            return 1;
        }
        let command = if command.is_empty() { DEFAULT_COMMAND.to_string() } else { command };
        let ini = format!(
            "[instance]\nengine = {engine}\nkind = process\npath = {path}\nport = {port}\ncommand = {command}\nnode = {node}\nautostart = {autostart}\ncreated = {}\n",
            now_iso()
        );
        if std::fs::write(format!("{dir}/instance.ini"), ini).is_err() {
            return 1;
        }
        println!("Added {name}: {path} on http://127.0.0.1:{port}/");
        if !Path::new(&format!("{path}/node_modules")).is_dir() && Path::new(&package).is_file() {
            println!("Install its packages before the first start: cd {path} && npm install");
        }
        0
    }

    fn start(&self, names: &[String]) -> i32 {
        let mut rc = 0;
        for n in self.names_or_all(names) {
            let Ok(app) = self.use_app(&n) else {
                rc = 1;
                continue;
            };
            if self.app_pid(&app).is_some() {
                println!("{n} is already running");
                continue;
            }
            println!("Starting {n} (port {})...", app.port);
            let code = self.app_start(&app);
            if code == 3 {
                rc = 3;
            } else if code != 0 && rc != 3 {
                rc = 1;
            }
            if code == 0 {
                println!("{n}: http://127.0.0.1:{}/", app.port);
            }
        }
        rc
    }

    fn stop(&self, names: &[String]) -> i32 {
        let mut rc = 0;
        for n in self.names_or_all(names) {
            let Ok(app) = self.use_app(&n) else {
                rc = 1;
                continue;
            };
            if self.app_pid(&app).is_none() {
                continue;
            }
            println!("Stopping {n}...");
            self.app_stop(&app);
        }
        rc
    }

    fn status(&self, names: &[String]) -> i32 {
        for n in self.names_or_all(names) {
            let Ok(app) = self.use_app(&n) else { continue };
            println!("[{n}]");
            println!("engine = {}", ini_get(&app.ini, "engine"));
            println!("path = {}", app.path);
            println!("port = {}", app.port);
            println!("state = {}", self.state(&app));
            println!("pid = {}", self.app_pid(&app).unwrap_or_default());
            println!("autostart = {}", if ini_true(&app.ini, "autostart") { "yes" } else { "no" });
            println!("url = http://127.0.0.1:{}/", app.port);
            println!();
        }
        0
    }

    fn list(&self) -> i32 {
        let names = self.a.instances();
        if names.is_empty() {
            println!("No apps. Create one with: lamppost app new <name> --template react");
            println!("or add an existing project with: lamppost app add <name> --path <project folder>");
            return 0;
        }
        println!("{:<20} {:<6} {:<8} {:<9} PATH", "NAME", "PORT", "STATE", "AUTOSTART");
        for n in names {
            let Ok(app) = self.use_app(&n) else { continue };
            let auto = if ini_true(&app.ini, "autostart") { "yes" } else { "no" };
            println!("{n:<20} {:<6} {:<8} {auto:<9} {}", app.port, self.state(&app), app.path);
        }
        0
    }

    fn logs(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let app = match self.use_app(&args[0]) {
            Ok(app) => app,
            Err(code) => return code,
        };
        let log = format!("{}/logs/app.log", app.dir);
        if !Path::new(&log).is_file() {
            println!("{} has not written any output yet", app.name);
            return 0;
        }
        let e = Command::new("tail").args(["-n", "100", "-F", &log]).exec();
        eprintln!("lamppost app: tail: {e}");
        126
    }

    fn remove(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let app = match self.use_app(&args[0]) {
            Ok(app) => app,
            Err(code) => return code,
        };
        let Some(_lock) = self.a.lock() else { return 1 };
        if self.app_pid(&app).is_some() {
            println!("Stopping {}...", app.name);
            self.app_stop(&app);
        }
        let Some(target) = self.a.trash(&app.name) else {
            self.err(&format!("could not move {} to the trash", app.dir));
            return 1;
        };
        println!(
            "Removed {}. The project folder {} was not touched; its settings and logs are in {target}.",
            app.name, app.path
        );
        0
    }

    /// The default Node.js (and its npm) apps run with.
    fn node(&self) -> i32 {
        let _ = std::fs::create_dir_all(&self.nodes);
        self.distro_links();
        let node = self.default_path();
        let npm = format!("{}/npm", dirname(if node.is_empty() { "/nonexistent" } else { &node }));
        let version = if executable(&node) { node_version(&node) } else { String::new() };
        let npm_version = if executable(&npm) {
            Command::new(&npm)
                .arg("--version")
                .env("PATH", format!("{}:{}", dirname(&node), std::env::var("PATH").unwrap_or_default()))
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        println!("[node]");
        println!("id = {}", self.default_id());
        println!("path = {node}");
        println!("version = {version}");
        println!("npm = {npm}");
        println!("npm_version = {npm_version}");
        println!("install = {}", install_hint(&self.d.family, self.node_packages()));
        println!("next_port = {}", self.a.next_port(BASE_PORT).map(|p| p.to_string()).unwrap_or_default());
        0
    }

    // --- packages and new projects ---------------------------------------------------
    // npm runs with the same Node.js as the apps, and without colours (the
    // panel shows its output as plain text).

    fn npm(&self, node: &str, dir: &str, args: &[&str]) -> Command {
        let path = format!("{}:{}", dirname(node), std::env::var("PATH").unwrap_or_default());
        let npm = std::env::split_paths(&path).map(|d| d.join("npm")).find(|f| f.is_file()).unwrap_or_else(|| PathBuf::from("npm"));
        let mut c = Command::new(npm);
        c.args(args)
            .current_dir(dir)
            .envs([
                ("NO_COLOR", "1"),
                ("FORCE_COLOR", "0"),
                ("npm_config_color", "false"),
                ("npm_config_fund", "false"),
                ("npm_config_audit", "false"),
                ("npm_config_update_notifier", "false"),
            ])
            .env("PATH", path)
            .stdin(Stdio::null());
        c
    }

    /// npm's summary ("added 8 packages in 4s") on success, all of its
    /// output when it fails - not the next steps create-vite suggests.
    fn npm_quiet(&self, what: &str, node: &str, dir: &str, args: &[&str]) -> bool {
        let (ok, out) = combined(&mut self.npm(node, dir, args));
        if ok {
            let mut summary = out.lines().filter(|l| {
                ["added", "removed", "changed", "up to date"].iter().any(|w| l.starts_with(w))
            });
            if let Some(last) = summary.next_back() {
                println!("{last}");
            }
            return true;
        }
        let lines: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
        for line in &lines[lines.len().saturating_sub(15)..] {
            eprintln!("{line}");
        }
        self.err(what);
        false
    }

    fn install(&self, args: &[String]) -> i32 {
        if args.is_empty() {
            usage();
        }
        let app = match self.use_app(&args[0]) {
            Ok(app) => app,
            Err(code) => return code,
        };
        let mut dev = false;
        let mut packages: Vec<&str> = Vec::new();
        for p in &args[1..] {
            match p.as_str() {
                "--dev" | "-D" => dev = true,
                _ => {
                    if !valid_package(p) {
                        self.err(&format!("'{p}' is not a package name (examples: react-router, @tanstack/react-query, vite@7)"));
                        return 2;
                    }
                    packages.push(p);
                }
            }
        }
        if !Path::new(&format!("{}/package.json", app.path)).is_file() {
            self.err(&format!("{} has no package.json", app.path));
            return 1;
        }
        let node = self.app_node(&app);
        if !executable(&node) {
            self.node_missing();
            return 3;
        }
        if !executable(&format!("{}/npm", dirname(&node))) {
            self.err(&format!(
                "there is no npm next to {node} - install npm ({})",
                install_hint(&self.d.family, self.npm_packages())
            ));
            return 3;
        }
        let list = packages.join(" ");
        let ok = if packages.is_empty() {
            println!("Installing the packages of {}...", app.name);
            self.npm_quiet(&format!("npm install failed in {}", app.path), &node, &app.path, &["install"])
        } else {
            let mut npm_args = vec!["install"];
            if dev {
                println!("Adding {list} to {} (development)...", app.name);
                npm_args.push("--save-dev");
            } else {
                println!("Adding {list} to {}...", app.name);
            }
            npm_args.push("--");
            npm_args.extend(&packages);
            self.npm_quiet(&format!("npm could not install {list}"), &node, &app.path, &npm_args)
        };
        if !ok {
            return 1;
        }
        let what = if packages.is_empty() { "the packages in package.json".to_string() } else { list };
        println!("Done: {what} installed in {}", app.path);
        0
    }

    fn new_app(&self, args: &[String]) -> i32 {
        let (mut name, mut template, mut port, mut node_id) = (String::new(), String::new(), String::new(), "default".to_string());
        let mut parent = std::env::var("PWD").ok().filter(|p| p.starts_with('/')).unwrap_or_else(|| {
            std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
        });
        let mut autostart = false;
        let mut at = 0;
        while at < args.len() {
            let arg = args[at].as_str();
            let value_of = |at: usize| -> String {
                if at + 1 >= args.len() {
                    usage();
                }
                args[at + 1].clone()
            };
            match arg {
                "--node" => {
                    node_id = value_of(at);
                    at += 2;
                }
                "--template" => {
                    template = value_of(at);
                    at += 2;
                }
                "--in" => {
                    parent = value_of(at);
                    at += 2;
                }
                "--port" => {
                    port = value_of(at);
                    at += 2;
                }
                "--autostart" => {
                    autostart = true;
                    at += 1;
                }
                _ if arg.starts_with("--node=") => {
                    node_id = arg["--node=".len()..].to_string();
                    at += 1;
                }
                _ if arg.starts_with("--template=") => {
                    template = arg["--template=".len()..].to_string();
                    at += 1;
                }
                _ if arg.starts_with("--in=") => {
                    parent = arg["--in=".len()..].to_string();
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
                    name = arg.to_string();
                    at += 1;
                }
            }
        }
        if name.is_empty() || template.is_empty() {
            usage();
        }
        if !valid_name(&name) {
            self.err(&format!("invalid name '{name}': 2-31 characters, a-z, 0-9 and '-', starting with a letter"));
            return 2;
        }
        if !TEMPLATES.contains(&template.as_str()) {
            self.err(&format!("unknown template '{template}' (templates: {})", TEMPLATES.join(" ")));
            return 2;
        }
        if std::fs::symlink_metadata(format!("{}/{name}", self.a.root)).is_ok() {
            self.err(&format!("an app named '{name}' already exists"));
            return 1;
        }
        // everything that can be wrong is checked before anything is downloaded
        if !port.is_empty()
            && let Err(why) = self.a.port_usable(&port, None)
        {
            self.err(&format!("port {port} cannot be used: {why}"));
            return 1;
        }
        if std::fs::create_dir_all(&parent).is_err() {
            return 1;
        }
        let parent = absolute(&parent);
        let dir = format!("{parent}/{name}");
        if std::fs::symlink_metadata(&dir).is_ok() {
            self.err(&format!("{dir} exists already - LAMPPost does not overwrite folders"));
            return 1;
        }
        let _ = std::fs::create_dir_all(&self.nodes);
        self.distro_links();
        let Some(node) = self.node_path(&node_id) else {
            self.err(&format!("Node.js {node_id} is not installed (see: lamppost app nodes)"));
            return 1;
        };
        if !executable(&node) {
            self.node_missing();
            return 3;
        }
        if !executable(&format!("{}/npm", dirname(&node))) {
            self.err(&format!(
                "there is no npm next to {node} - install npm ({})",
                install_hint(&self.d.family, self.npm_packages())
            ));
            return 3;
        }
        println!("Creating {dir} from the Vite template '{template}' (downloads from the npm registry)...");
        if !self.npm_quiet(
            "npm create vite failed",
            &node,
            &parent,
            &["create", "-y", "vite@latest", &name, "--", "--template", &template, "--no-interactive"],
        ) {
            return 1;
        }
        if !Path::new(&format!("{dir}/package.json")).is_file() {
            self.err(&format!("npm create vite did not create {dir}"));
            return 1;
        }
        println!("Installing its packages...");
        let installed = self.npm_quiet(&format!("npm install failed in {dir}"), &node, &dir, &["install"]);
        // the project exists now: add it either way, so a failed download (no
        // network) is repaired with "install" instead of starting over
        let mut add = vec![name.clone(), "--path".into(), dir.clone(), "--node".into(), node_id.clone()];
        if !port.is_empty() {
            add.extend(["--port".into(), port.clone()]);
        }
        if autostart {
            add.push("--autostart".into());
        }
        let code = self.add(&add);
        if code != 0 {
            return code;
        }
        if !installed {
            self.err(&format!("{name} was created and added, but its packages are missing. Install them with: lamppost app install {name}"));
            return 1;
        }
        0
    }

    // --- Node.js versions: commands ---------------------------------------------------

    fn nodes(&self, args: &[String]) -> i32 {
        let installed_only = args.first().map(String::as_str) == Some("--installed");
        let _ = std::fs::create_dir_all(&self.nodes);
        self.distro_links();
        let default = self.default_id();
        let yes_no = |b: bool| if b { "yes" } else { "no" };
        if executable(&self.d.node_bin) {
            let n = &self.d.node_bin;
            print!(
                "[distribution]\nid = distribution\nversion = {}\nsource = distribution\npath = {n}\napps = {}\ndefault = {}\n\n",
                node_version(n),
                self.apps_using(n),
                yes_no(default == "distribution")
            );
        }
        for id in addon::sorted_dirs(&self.nodes) {
            let path = format!("{}/{id}/bin/node", self.nodes);
            if !executable(&path) {
                continue;
            }
            let source = if id.starts_with("distro-") {
                "distribution"
            } else if id.starts_with('v') {
                "nodejs.org"
            } else {
                continue;
            };
            print!(
                "[{id}]\nid = {id}\nversion = {}\nsource = {source}\npath = {path}\napps = {}\ndefault = {}\n\n",
                node_version(&path),
                self.apps_using(&path),
                yes_no(default == id)
            );
        }
        if installed_only {
            return 0;
        }
        // nodejs.org is asked in the background while the distribution is asked
        let official = node_arch().map(|_| std::thread::spawn(official_releases));
        // the distribution's newer versions (Fedora packages them side by
        // side); older ones than its default are left out
        let default_major = node_version(if self.d.node_bin.is_empty() { "/nonexistent" } else { &self.d.node_bin })
            .split('.')
            .next()
            .unwrap_or("")
            .to_string();
        if self.d.family == "rpm" && lamppost_tools::distro::in_path("dnf") {
            let out = Command::new("dnf")
                .args(["-q", "repoquery", "--qf", "%{name} %{version}\n", "nodejs[0-9]*"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            let mut latest: std::collections::BTreeMap<u64, (String, String)> = std::collections::BTreeMap::new();
            for line in out.lines() {
                let mut f = line.split_whitespace();
                let (Some(name), Some(version)) = (f.next(), f.next()) else { continue };
                let Some(major) = name.strip_prefix("nodejs").filter(|m| !m.is_empty() && m.bytes().all(|c| c.is_ascii_digit()))
                else {
                    continue;
                };
                let Ok(major) = major.parse::<u64>() else { continue };
                let newer = latest.get(&major).is_none_or(|(_, v)| version_cmp(version, v) != std::cmp::Ordering::Less);
                if newer {
                    latest.insert(major, (name.to_string(), version.to_string()));
                }
            }
            for (major, (name, version)) in latest {
                if let Ok(dm) = default_major.parse::<u64>()
                    && major <= dm
                {
                    continue;
                }
                let installed = Command::new("rpm").args(["-q", &name]).stdout(Stdio::null()).stderr(Stdio::null()).status();
                if installed.is_ok_and(|s| s.success()) {
                    continue;
                }
                print!(
                    "[available:distro-{major}]\nid = distro-{major}\nversion = {version}\nsource = distribution\npackages = {name} {name}-npm\n\n"
                );
            }
        }
        // official builds
        let releases = official.and_then(|t| t.join().ok());
        if let Some(releases) = releases {
            if releases.is_empty() {
                print!("[status]\nnodejs_org = unreachable\n\n");
            }
            for (version, lts) in releases {
                if Path::new(&format!("{}/v{version}", self.nodes)).is_dir() {
                    continue;
                }
                print!("[available:v{version}]\nid = v{version}\nversion = {version}\nsource = nodejs.org\nlts = {lts}\n\n");
            }
        }
        0
    }

    fn node_install(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let spec = &args[0];
        if std::fs::create_dir_all(&self.nodes).is_err() {
            return 1;
        }
        let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
        let starts_digit = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
        let version;
        if let Some(major) = spec.strip_prefix("distro-").filter(|m| starts_digit(m)) {
            if !all_digits(major) {
                usage();
            }
            if self.d.family == "brew" {
                println!("Installing node@{major} with Homebrew...");
                let ok = Command::new(&self.d.brew_bin).args(["install", &format!("node@{major}")]).status();
                if !ok.is_ok_and(|s| s.success()) {
                    self.err("the installation did not complete");
                    return 1;
                }
            } else if self.d.family != "rpm" {
                self.err(&format!(
                    "this distribution packages one Node.js only; get other versions from nodejs.org (lamppost app node-install {major})"
                ));
                return 1;
            } else {
                println!("Installing nodejs{major} and nodejs{major}-npm (asks for your password)...");
                let ok = Command::new("pkexec")
                    .args(["dnf", "install", "-y", &format!("nodejs{major}"), &format!("nodejs{major}-npm")])
                    .status();
                if !ok.is_ok_and(|s| s.success()) {
                    self.err("the installation did not complete");
                    return 1;
                }
            }
            self.distro_links();
            let own_major = node_version(if self.d.node_bin.is_empty() { "/nonexistent" } else { &self.d.node_bin });
            let own_major = own_major.split('.').next().unwrap_or("");
            if !executable(&format!("{}/distro-{major}/bin/node", self.nodes)) && own_major != major {
                self.err(&format!("Node.js {major} is installed, but its node program was not found"));
                return 1;
            }
            println!("Node.js {major} is ready: distro-{major}");
            return 0;
        }
        // v[0-9]*.*.* | [0-9]*.*.* - a full version
        let bare = spec.strip_prefix('v').unwrap_or(spec);
        let two_dots = |s: &str| s.find('.').is_some_and(|i| s[i + 1..].contains('.'));
        if starts_digit(bare) && (spec.starts_with('v') || starts_digit(spec)) && two_dots(&bare[1..]) {
            version = bare.to_string();
        } else if starts_digit(spec) {
            if !all_digits(spec) {
                usage();
            }
            let prefix = format!("{spec}.");
            match official_releases().into_iter().find(|(v, _)| v.starts_with(&prefix)) {
                Some((v, _)) => version = v,
                None => {
                    self.err(&format!("nodejs.org has no Node.js {spec} (or it could not be reached)"));
                    return 1;
                }
            }
        } else {
            usage();
        }
        let parts: Vec<&str> = version.split('.').collect();
        if parts.len() != 3 || !parts.iter().all(|p| all_digits(p)) {
            self.err(&format!("not a Node.js version: {spec}"));
            return 2;
        }
        if Path::new(&format!("{}/v{version}", self.nodes)).is_dir() {
            println!("Node.js {version} is installed already: v{version}");
            return 0;
        }
        let Some(arch) = node_arch() else {
            self.err(&format!("nodejs.org has no {} build for {}", self.os(), machine()));
            return 1;
        };
        let file = format!("node-v{version}-{}-{arch}.tar.xz", self.os());
        let base = format!("https://nodejs.org/dist/v{version}");
        let tmp = format!("{}/.download.{:06x}", self.nodes, std::process::id() & 0xFF_FFFF);
        if std::fs::create_dir(&tmp).is_err() {
            return 1;
        }
        println!("Downloading Node.js {version} from nodejs.org...");
        let fetch = |url: &str, to: &str, seconds: &str| {
            Command::new("curl").args(["-fsSL", "--max-time", seconds, "-o", to, url]).status().is_ok_and(|s| s.success())
        };
        if !fetch(&format!("{base}/{file}"), &format!("{tmp}/{file}"), "600")
            || !fetch(&format!("{base}/SHASUMS256.txt"), &format!("{tmp}/SHASUMS256.txt"), "30")
        {
            let _ = std::fs::remove_dir_all(&tmp);
            self.err(&format!("the download from {base} failed"));
            return 1;
        }
        let sums = std::fs::read_to_string(format!("{tmp}/SHASUMS256.txt")).unwrap_or_default();
        let expected = sums
            .lines()
            .find_map(|l| {
                let mut f = l.split_whitespace();
                let (sum, name) = (f.next()?, f.next()?);
                (name == file).then(|| sum.to_string())
            })
            .unwrap_or_default();
        let actual = sha256_of(&format!("{tmp}/{file}"));
        if expected.is_empty() || expected != actual {
            let _ = std::fs::remove_dir_all(&tmp);
            self.err("the download does not match the SHA-256 sum nodejs.org publishes - nothing was installed");
            return 1;
        }
        if !Command::new("tar").args(["-xJf", &format!("{tmp}/{file}"), "-C", &tmp]).status().is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_dir_all(&tmp);
            self.err(&format!("could not unpack {file}"));
            return 1;
        }
        let unpacked = format!("{tmp}/node-v{version}-{}-{arch}", self.os());
        let moved = std::fs::rename(&unpacked, format!("{}/v{version}", self.nodes)).is_ok();
        let _ = std::fs::remove_dir_all(&tmp);
        if !moved {
            return 1;
        }
        println!("Node.js {version} is ready: v{version} (checksum verified)");
        0
    }

    fn node_remove(&self, args: &[String]) -> i32 {
        if args.len() != 1 {
            usage();
        }
        let id = &args[0];
        let starts_digit = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
        if let Some(major) = id.strip_prefix("distro-").filter(|m| starts_digit(m)) {
            if self.d.family == "brew" {
                self.err(&format!("{id} belongs to Homebrew - remove it with: brew uninstall node@{major}"));
            } else {
                self.err(&format!(
                    "{id} belongs to your distribution - remove it with: sudo dnf remove nodejs{major} nodejs{major}-npm"
                ));
            }
            return 1;
        }
        if !id.strip_prefix('v').is_some_and(starts_digit) {
            usage();
        }
        let Some(path) = self.node_path(id) else {
            self.err(&format!("Node.js {id} is not installed"));
            return 1;
        };
        if self.default_id() == *id {
            self.err(&format!("Node.js {id} is the default - make another version the default first"));
            return 1;
        }
        let used = self.apps_using(&path);
        if used != 0 {
            self.err(&format!("{used} app(s) still use Node.js {id} - give them another version first"));
            return 1;
        }
        // program files only, downloaded again in a minute - so really removed
        if std::fs::remove_dir_all(format!("{}/{id}", self.nodes)).is_err() {
            return 1;
        }
        println!("Removed Node.js {id}");
        0
    }

    fn use_node(&self, args: &[String]) -> i32 {
        if args.len() != 2 {
            usage();
        }
        let app = match self.use_app(&args[0]) {
            Ok(app) => app,
            Err(code) => return code,
        };
        let id = &args[1];
        if id == "default" {
            if !ini_set(&app.ini, "node", "") {
                return 1;
            }
            println!(
                "{} follows the default Node.js ({}, {})",
                app.name,
                node_version(&self.default_path()),
                self.default_id()
            );
            return 0;
        }
        self.distro_links();
        let Some(path) = self.node_path(id) else {
            self.err(&format!("Node.js {id} is not installed (see: lamppost app nodes)"));
            return 1;
        };
        if !ini_set(&app.ini, "node", &path) {
            return 1;
        }
        let restart = if self.app_pid(&app).is_some() { " - restart it to switch" } else { "" };
        println!("{} runs with Node.js {} ({id}){restart}", app.name, node_version(&path));
        0
    }

    fn default_node(&self, args: &[String]) -> i32 {
        if args.len() > 1 {
            usage();
        }
        let _ = std::fs::create_dir_all(&self.nodes);
        self.distro_links();
        let Some(id) = args.first().filter(|i| !i.is_empty()) else {
            println!("{} ({})", self.default_id(), node_version(&self.default_path()));
            return 0;
        };
        let Some(path) = self.node_path(id) else {
            self.err(&format!("Node.js {id} is not installed (see: lamppost app nodes)"));
            return 1;
        };
        if id == "default" {
            usage();
        }
        if std::fs::write(format!("{}/default.ini", self.nodes), format!("[node]\ndefault = {id}\n")).is_err() {
            return 1;
        }
        println!(
            "The default Node.js is now {} ({id}). Apps without their own choice use it from their next start.",
            node_version(&path)
        );
        0
    }
}

/// `cd <path> && pwd`: absolute, as the shell sees it.
fn absolute(path: &str) -> String {
    let p = PathBuf::from(path);
    let p = if p.is_absolute() {
        p
    } else {
        let cwd = std::env::var_os("PWD")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        cwd.join(p)
    };
    addon::normalize(&p).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert!(node_satisfies("22.12.0", "^20.19.0 || >=22.12.0"));
        assert!(node_satisfies("20.19.1", "^20.19.0 || >=22.12.0"));
        assert!(!node_satisfies("20.18.0", "^20.19.0 || >=22.12.0"));
        assert!(!node_satisfies("21.0.0", "^20.19.0 || >=22.12.0"));
        assert!(node_satisfies("16.0.0", "*"));
        assert!(node_satisfies("16.0.0", ""));
    }

    #[test]
    fn packages() {
        for p in ["react", "@tanstack/react-query", "vite@7", "left-pad@^1.3.0"] {
            assert!(valid_package(p), "{p}");
        }
        for p in ["", "../x", "--save", "git+https://x", "evil; rm -rf /", "React"] {
            assert!(!valid_package(p), "{p}");
        }
    }
}
