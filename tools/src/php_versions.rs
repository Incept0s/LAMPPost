//! More PHP versions next to the distribution's ("lamppost php").
//!
//! Strictly opt-in: nothing here touches the system until "lamppost php add
//! <version>" is run. That adds ONE extra package source, limited to PHP
//! packages that install next to the distribution's PHP:
//!
//!   Fedora   Remi's RPM repository      (only php<NN> and php<NN>-* packages)
//!   Debian   packages.sury.org          (pinned below the distribution; only
//!   Ubuntu   the ondrej/php PPA          php-common is taken from it besides
//!                                        the php<N.N>-* packages)
//!   macOS    no extra source: Homebrew's own php@8.3 ... formulae, which are
//!            keg-only and so never replace "php"; installed as you, no root
//!
//! The distribution's PHP stays the default and keeps running LAMPPost's own
//! pages. Each extra version runs its own PHP-FPM (as you, on its own socket
//! in tmp/); which folder of htdocs uses which version is in php/versions.ini
//! and becomes apache/conf/extra/httpd-php-versions.conf.
//!
//! Root is needed for the package manager only: "lamppost __root-php" runs
//! through pkexec and receives nothing but a verb and a version number.
//!
//! This was src/php-versions.sh; tests/php.sh and
//! tests/container/php-versions.sh hold it to the same output.
use crate::distro::{self, Distro, version_cmp};
use crate::process::{self, pid_alive, pid_is, read_pid};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

const REPO_RPM: &str = "/etc/yum.repos.d/lamppost-php.repo";
const REPO_DEB: &str = "/etc/apt/sources.list.d/lamppost-php.sources";
const PIN_DEB: &str = "/etc/apt/preferences.d/lamppost-php";
const KEY_DEB: &str = "/usr/share/keyrings/lamppost-php.gpg";
const ROOT_STATE: &str = "/var/lib/lamppost-php";
const REMI_KEYS: [&str; 2] = [
    "/etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2025",
    "/etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2026",
];
/// LAMPPost's own pages in htdocs: always the distribution's PHP.
const OWN_FOLDERS: [&str; 2] = ["dashboard", "adminer"];
const ALL_VERSIONS: [&str; 13] =
    ["5.6", "7.0", "7.1", "7.2", "7.3", "7.4", "8.0", "8.1", "8.2", "8.3", "8.4", "8.5", "8.6"];

const USAGE: &str = "lamppost php - more PHP versions next to your distribution's (or Homebrew's)

  lamppost php list                              installed versions and what uses them
  lamppost php add <version>                     install one (8.3, 7.4 ...; asks first)
  lamppost php remove <version> [--force]
  lamppost php use <version> --folder <folder>   one folder of htdocs
  lamppost php use distribution --folder <folder>
  lamppost php default <version|distribution>    everything else in htdocs";

/// Which version serves what (php/versions.ini): the default ("distribution"
/// or a version) and folders of htdocs with their own choice.
struct State {
    default: String,
    folders: BTreeMap<String, String>,
}

impl State {
    fn folders_of(&self, version: &str) -> String {
        self.folders.iter().filter(|(_, v)| *v == version).map(|(f, _)| f.as_str()).collect::<Vec<_>>().join(",")
    }
}

pub struct PhpVersions<'a> {
    prefix: &'a str,
    d: &'a Distro,
    own: std::cell::OnceCell<String>,
}

// --- versions ----------------------------------------------------------------

/// 5.6, 7.0 ... 7.4, 8.0 ... 9.9
pub fn valid(v: &str) -> bool {
    let b = v.as_bytes();
    match b {
        [b'5', b'.', b'6'] => true,
        [b'7', b'.', minor] => (b'0'..=b'4').contains(minor),
        [b'8' | b'9', b'.', minor] => minor.is_ascii_digit(),
        _ => false,
    }
}

/// 7.4 is older than 8.0
fn older(a: &str, b: &str) -> bool {
    let number = |v: &str| v.replacen('.', "", 1).parse::<i64>().unwrap_or(0);
    number(a) < number(b)
}

/// A folder below htdocs: no "..", no odd characters.
pub fn valid_folder(folder: &str) -> bool {
    let part_ok = |p: &str| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c));
    folder.split('/').all(part_ok) && !format!("/{folder}/").contains("/../") && !format!("/{folder}/").contains("/./")
}

/// The year php.net's security fixes for a branch end (31 December) is over.
/// The package sources keep patching old branches for a while, but not forever.
fn eol(v: &str) -> bool {
    use chrono::Datelike;
    let year = match v {
        "5.6" => 2018,
        "7.0" | "7.1" => 2019,
        "7.2" => 2020,
        "7.3" => 2021,
        "7.4" => 2022,
        "8.0" => 2023,
        "8.1" => 2025,
        "8.2" => 2026,
        "8.3" => 2027,
        "8.4" => 2028,
        "8.5" => 2029,
        "8.6" => 2030,
        _ => return false,
    };
    chrono::Local::now().year() > year
}

fn in_words(word: &str, list: &[String]) -> bool {
    list.iter().any(|w| w == word)
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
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

/// Runs a program quietly; true when it succeeds.
fn quiet(command: &mut Command) -> bool {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn output(command: &mut Command) -> String {
    command
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// `readlink -f`, "" when it cannot be resolved.
fn resolved(path: &str) -> String {
    std::fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Writes a file next to `path` and renames it over it (as mktemp + mv:
/// readable for its owner only).
fn replace_file(path: &str, text: &str) -> bool {
    static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    for _ in 0..100 {
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let tmp = format!("{path}.{:06x}", (stamp ^ (std::process::id() << 8) ^ n) & 0xFF_FFFF);
        let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp);
        match file {
            Ok(mut file) => {
                let written = file.write_all(text.as_bytes()).is_ok() && std::fs::rename(&tmp, path).is_ok();
                if !written {
                    let _ = std::fs::remove_file(&tmp);
                    eprintln!("lamppost: could not write {path}");
                }
                return written;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                eprintln!("lamppost: {tmp}: {e}");
                return false;
            }
        }
    }
    false
}

/// `install [-D] -m <mode> <source> <target>`: a fresh copy, owned by whoever runs this.
fn install_file(source: &str, target: &str, mode: u32, parents: bool) -> bool {
    if parents && let Some(dir) = Path::new(target).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let bytes = match std::fs::read(source) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("lamppost: {source}: {e}");
            return false;
        }
    };
    let _ = std::fs::remove_file(target);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(target)
        .and_then(|mut f| f.write_all(&bytes))
        .and_then(|()| std::fs::set_permissions(target, std::fs::Permissions::from_mode(mode)));
    if let Err(e) = written {
        eprintln!("lamppost: {target}: {e}");
        return false;
    }
    true
}

/// /etc/os-release, as the shell reads it: KEY=value, quotes removed.
fn os_release() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(text) = std::fs::read_to_string("/etc/os-release") else { return out };
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once('=') else { continue };
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            continue;
        }
        let value = value.trim();
        let value = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"')) || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value[1..value.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\").replace("\\$", "$").replace("\\`", "`")
        } else {
            value.to_string()
        };
        out.insert(key.to_string(), value);
    }
    out
}

impl<'a> PhpVersions<'a> {
    pub fn new(prefix: &'a str, d: &'a Distro) -> PhpVersions<'a> {
        PhpVersions { prefix, d, own: std::cell::OnceCell::new() }
    }

    fn path(&self, rest: &str) -> String {
        format!("{}/{rest}", self.prefix)
    }

    fn state_file(&self) -> String {
        self.path("php/versions.ini")
    }

    fn apache_file(&self) -> String {
        self.path("apache/conf/extra/httpd-php-versions.conf")
    }

    /// The distribution's PHP: "8.4" ("" without PHP-FPM).
    fn own(&self) -> &str {
        self.own.get_or_init(|| {
            let program = if self.d.phpfpm_bin.is_empty() { "false" } else { &self.d.phpfpm_bin };
            let text = output(Command::new(program).arg("-v"));
            // sed -n '1s/^PHP \([0-9]*\.[0-9]*\).*/\1/p'
            let Some(rest) = text.lines().next().and_then(|l| l.strip_prefix("PHP ")) else { return String::new() };
            let major = rest.bytes().take_while(u8::is_ascii_digit).count();
            if rest.as_bytes().get(major) != Some(&b'.') {
                return String::new();
            }
            let minor = rest[major + 1..].bytes().take_while(u8::is_ascii_digit).count();
            rest[..major + 1 + minor].to_string()
        })
    }

    fn fpm_bin(&self, v: &str) -> String {
        match self.d.family.as_str() {
            "brew" => format!("{}/opt/php@{v}/sbin/php-fpm", self.d.brew_prefix),
            "deb" => format!("/usr/sbin/php-fpm{v}"),
            _ => format!("/opt/remi/php{}/root/usr/sbin/php-fpm", v.replacen('.', "", 1)),
        }
    }

    fn cli_bin(&self, v: &str) -> String {
        match self.d.family.as_str() {
            "brew" => format!("{}/opt/php@{v}/bin/php", self.d.brew_prefix),
            "deb" => format!("/usr/bin/php{v}"),
            _ => format!("/opt/remi/php{}/root/usr/bin/php", v.replacen('.', "", 1)),
        }
    }

    /// An extra version (not the distribution's) is installed.
    fn installed(&self, v: &str) -> bool {
        v != self.own() && distro::executable(&self.fpm_bin(v))
    }

    /// The extra versions, oldest first.
    fn installed_list(&self) -> Vec<String> {
        let mut candidates: Vec<(String, String)> = Vec::new();
        let names = |dir: &str| -> Vec<String> {
            std::fs::read_dir(dir)
                .map(|entries| entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
                .unwrap_or_default()
        };
        for name in names("/usr/sbin") {
            if let Some(v) = name.strip_prefix("php-fpm")
                && v.starts_with(|c: char| c.is_ascii_digit())
            {
                candidates.push((format!("/usr/sbin/{name}"), v.to_string()));
            }
        }
        for name in names("/opt/remi") {
            let digits = name.strip_prefix("php").unwrap_or("");
            if digits.len() == 2 && digits.bytes().all(|c| c.is_ascii_digit()) {
                candidates.push((format!("/opt/remi/{name}/root/usr/sbin/php-fpm"), format!("{}.{}", &digits[..1], &digits[1..])));
            }
        }
        if !self.d.brew_prefix.is_empty() {
            for name in names(&format!("{}/opt", self.d.brew_prefix)) {
                if let Some(v) = name.strip_prefix("php@")
                    && v.starts_with(|c: char| c.is_ascii_digit())
                {
                    candidates.push((format!("{}/opt/{name}/sbin/php-fpm", self.d.brew_prefix), v.to_string()));
                }
            }
        }
        let own = self.own().to_string();
        let mut list: Vec<String> = candidates
            .into_iter()
            .filter(|(file, v)| distro::executable(file) && valid(v) && *v != own)
            .map(|(_, v)| v)
            .collect();
        list.sort_by(|a, b| version_cmp(a, b));
        list
    }

    /// What can be added here: the source's oldest version differs.
    fn offered(&self) -> Vec<String> {
        let family = self.d.family.as_str();
        ALL_VERSIONS
            .iter()
            .filter(|v| !(family == "rpm" && older(v, "7.4"))) // Remi's Fedora repository starts at 7.4
            .filter(|v| !(family == "brew" && (older(v, "8.1") || eol(v)))) // Homebrew drops a version soon after its end of life
            .filter(|v| **v != self.own() && !self.installed(v))
            .map(|v| v.to_string())
            .collect()
    }

    // --- the package source --------------------------------------------------

    /// (OS_ID, OS_CODENAME): Ubuntu's relatives (Mint, Pop!_OS ...) use Ubuntu's packages.
    fn os(&self) -> (String, String) {
        let release = os_release();
        let get = |key: &str| release.get(key).cloned().unwrap_or_default();
        let mut id = get("ID");
        let codename = [get("UBUNTU_CODENAME"), get("DEBIAN_CODENAME"), get("VERSION_CODENAME")]
            .into_iter()
            .find(|c| !c.is_empty())
            .unwrap_or_default();
        if id != "ubuntu" && id != "debian" && self.d.family == "deb" {
            if !get("UBUNTU_CODENAME").is_empty() {
                id = "ubuntu".into();
            } else if format!(" {} ", get("ID_LIKE")).contains(" debian ") {
                id = "debian".into();
            }
        }
        (id, codename)
    }

    fn source_name(&self) -> Option<&'static str> {
        let (id, _) = self.os();
        match (self.d.family.as_str(), id.as_str()) {
            ("rpm", "fedora") => Some("Remi's RPM repository (rpms.remirepo.net)"),
            ("deb", "debian") => Some("the DEB.SURY.ORG PHP repository (packages.sury.org)"),
            ("deb", "ubuntu") => Some("the ondrej/php PPA (ppa.launchpadcontent.net)"),
            ("brew", _) => Some("Homebrew (the php@<version> formulae)"),
            _ => None,
        }
    }

    /// Homebrew needs no extra source: its own formulae are always "added".
    fn source_added(&self) -> bool {
        self.d.family == "brew" || exists(REPO_RPM) || exists(REPO_DEB)
    }

    fn packages(&self, v: &str, required: bool) -> Vec<String> {
        let t = v.replacen('.', "", 1);
        if self.d.family == "deb" {
            if required {
                return vec![format!("php{v}-fpm"), format!("php{v}-cli")];
            }
            ["mysql", "gd", "mbstring", "intl", "xml", "zip", "curl", "pgsql", "sqlite3", "opcache", "readline"]
                .iter()
                .map(|e| format!("php{v}-{e}"))
                .collect()
        } else {
            if required {
                return vec![format!("php{t}-php-fpm"), format!("php{t}-php-cli")];
            }
            ["mysqlnd", "gd", "mbstring", "intl", "xml", "pecl-zip", "sodium", "opcache", "pgsql", "process", "pdo"]
                .iter()
                .map(|e| format!("php{t}-php-{e}"))
                .collect()
        }
    }

    // --- root: the package manager (pkexec lamppost __root-php <verb> [version]) ---

    /// Writes the package source, limited to PHP packages.
    fn root_source(&self) -> bool {
        let keys = self.path("php/keys");
        let (id, codename) = self.os();
        match (self.d.family.as_str(), id.as_str()) {
            ("rpm", "fedora") => {
                if exists(REPO_RPM) {
                    return true;
                }
                if !install_file(&format!("{keys}/remi2025.asc"), REMI_KEYS[0], 0o644, false)
                    || !install_file(&format!("{keys}/remi2026.asc"), REMI_KEYS[1], 0o644, false)
                {
                    return false;
                }
                write_new(
                    REPO_RPM,
                    r#"# Added by LAMPPost ("lamppost php add"); removed again by "lamppost php
# remove" of the last extra version and by LAMPPost's uninstall.sh.
#
# Remi's RPM repository, limited by "includepkgs" to the PHP packages that
# install next to Fedora's PHP (php83, php83-php-fpm ...). Nothing else is
# ever taken from it, so it cannot replace a Fedora package.
[lamppost-php]
name=PHP versions for LAMPPost (Remi's RPM repository, side-by-side PHP only)
mirrorlist=https://rpms.remirepo.net/fedora/$releasever/remi/$basearch/httpsmirror
enabled=1
gpgcheck=1
gpgkey=file:///etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2025 file:///etc/pki/rpm-gpg/RPM-GPG-KEY-lamppost-remi2026
includepkgs=php[0-9][0-9],php[0-9][0-9]-*
"#,
                )
            }
            ("deb", "debian" | "ubuntu") => {
                if exists(REPO_DEB) {
                    return true;
                }
                if codename.is_empty() {
                    eprintln!("lamppost: this system does not name its release (os-release)");
                    return false;
                }
                let (key, uri, pin) = if id == "ubuntu" {
                    ("ondrej.gpg", "https://ppa.launchpadcontent.net/ondrej/php/ubuntu", "release o=LP-PPA-ondrej-php")
                } else {
                    ("sury.gpg", "https://packages.sury.org/php/", "origin packages.sury.org")
                };
                if !install_file(&format!("{keys}/{key}"), KEY_DEB, 0o644, true) {
                    return false;
                }
                write_new(
                    REPO_DEB,
                    &format!(
                        "# Added by LAMPPost (\"lamppost php add\"); removed again by \"lamppost php
# remove\" of the last extra version and by LAMPPost's uninstall.sh.
# {PIN_DEB} keeps it below the distribution's packages.
Types: deb
URIs: {uri}
Suites: {codename}
Components: main
Signed-By: {KEY_DEB}
"
                    ),
                ) && write_new(
                    PIN_DEB,
                    &format!(
                        "# Added by LAMPPost with {REPO_DEB}.
# Priority 100: a package from this source is only installed when asked for
# (php8.3-fpm ...) or needed by one of those; it never replaces a package of
# the distribution on an upgrade.
Package: *
Pin: {pin}
Pin-Priority: 100

# The one exception: the distribution's php-common refuses other versions'
# packages, this source's php-common accepts all of them.
Package: php-common
Pin: {pin}
Pin-Priority: 500
"
                    ),
                )
            }
            _ => {
                eprintln!("lamppost: more PHP versions are available on Fedora, Debian and Ubuntu only");
                false
            }
        }
    }

    fn root_add(&self, v: &str) -> bool {
        let required = self.packages(v, true);
        let optional = self.packages(v, false);
        if !self.root_source() {
            return false;
        }
        if self.d.family == "deb" {
            let php_before = resolved("/usr/bin/php");
            if !run(Command::new("apt-get").args(["update", "-qq"])) {
                return false;
            }
            let available: Vec<&String> =
                optional.iter().filter(|p| quiet(Command::new("apt-cache").arg("show").arg(p))).collect();
            let _ = std::fs::create_dir_all(ROOT_STATE);
            let before = dpkg_packages();
            if !run(Command::new("apt-get")
                .env("DEBIAN_FRONTEND", "noninteractive")
                .args(["install", "-y", "--no-install-recommends"])
                .args(&required)
                .args(&available))
            {
                return false;
            }
            // remember what came with it, for a clean removal
            let state = format!("{ROOT_STATE}/packages");
            let mut all: Vec<String> = std::fs::read_to_string(&state)
                .map(|t| t.lines().map(String::from).collect())
                .unwrap_or_default();
            all.extend(dpkg_packages().into_iter().filter(|p| before.binary_search(p).is_err()));
            all.sort();
            all.dedup();
            let mut text = all.join("\n");
            text.push('\n');
            if let Err(e) = std::fs::write(&state, text) {
                eprintln!("lamppost: {state}: {e}");
            }
            // LAMPPost starts this PHP-FPM itself, as the user: no system service
            if distro::in_path("systemctl") {
                quiet(Command::new("systemctl").args(["disable", &format!("php{v}-fpm.service")]));
                if Path::new("/run/systemd/system").is_dir() {
                    quiet(Command::new("systemctl").args(["stop", &format!("php{v}-fpm.service")]));
                }
            }
            // "php" stays the distribution's version, whatever was added
            if !php_before.is_empty()
                && resolved("/usr/bin/php") != php_before
                && quiet(Command::new("update-alternatives").args(["--set", "php", &php_before]))
            {
                let _ = std::fs::File::create(format!("{ROOT_STATE}/alternatives"));
            }
        } else if !run(Command::new("dnf")
            .args(["install", "-y", "--setopt=install_weak_deps=False", "--skip-unavailable"])
            .args(&required)
            .args(&optional))
        {
            return false;
        }
        if !distro::executable(&self.fpm_bin(v)) {
            eprintln!("lamppost: PHP {v} was not installed - the package source does not offer it for this system");
            self.root_cleanup();
            return false;
        }
        true
    }

    fn root_remove(&self, v: &str) -> bool {
        let removed = if self.d.family == "deb" {
            run(Command::new("apt-get")
                .env("DEBIAN_FRONTEND", "noninteractive")
                .args(["purge", "-y", &format!("php{v}-*")]))
        } else {
            let t = v.replacen('.', "", 1);
            run(Command::new("dnf").args(["remove", "-y", &format!("php{t}"), &format!("php{t}-*")]))
        };
        removed && self.root_cleanup()
    }

    /// Once no extra version is left: the package source, its keys and what
    /// came with it go too, and the system is as it was before the first "add".
    fn root_cleanup(&self) -> bool {
        if !self.installed_list().is_empty() {
            return true;
        }
        if self.d.family == "deb" {
            for f in [REPO_DEB, PIN_DEB, KEY_DEB] {
                let _ = std::fs::remove_file(f);
            }
            run(Command::new("apt-get").args(["update", "-qq"]));
            // php-common back to the distribution's version
            let madison = output(Command::new("apt-cache").args(["madison", "php-common"]));
            let own: String = madison
                .lines()
                .next()
                .and_then(|l| l.split('|').nth(1))
                .map(|f| f.replace(' ', ""))
                .unwrap_or_default();
            if !own.is_empty()
                && deb_installed("php-common")
                && output(Command::new("dpkg-query").args(["-W", "-f=${Version}", "php-common"])) != own
            {
                run(Command::new("apt-get")
                    .env("DEBIAN_FRONTEND", "noninteractive")
                    .args(["install", "-y", "--allow-downgrades", &format!("php-common={own}")]));
            }
            // helper packages that only this source has (an old library, for example)
            if let Ok(text) = std::fs::read_to_string(format!("{ROOT_STATE}/packages")) {
                for p in text.lines().map(str::trim).filter(|p| !p.is_empty()) {
                    if !deb_installed(p) {
                        continue;
                    }
                    if !output(Command::new("apt-cache").args(["madison", p])).is_empty() {
                        continue; // the distribution has it too
                    }
                    run(Command::new("apt-get").env("DEBIAN_FRONTEND", "noninteractive").args(["purge", "-y", p]));
                }
            }
            if exists(&format!("{ROOT_STATE}/alternatives")) {
                quiet(Command::new("update-alternatives").args(["--auto", "php"]));
            }
            let _ = std::fs::remove_dir_all(ROOT_STATE);
        } else {
            for f in [REPO_RPM, REMI_KEYS[0], REMI_KEYS[1]] {
                let _ = std::fs::remove_file(f);
            }
            // the keys dnf imported - unless Remi's own repository package uses them
            if !quiet(Command::new("rpm").args(["-q", "remi-release"])) {
                let keys = output(Command::new("rpm").args([
                    "-q",
                    "gpg-pubkey",
                    "--qf",
                    "%{NAME}-%{VERSION}-%{RELEASE} %{SUMMARY}\n",
                ]));
                let remi = regex::Regex::new("Remi.s RPM repository").expect("a valid pattern");
                let ids: Vec<&str> =
                    keys.lines().filter(|l| remi.is_match(l)).filter_map(|l| l.split_whitespace().next()).collect();
                if !ids.is_empty() {
                    let _ = Command::new("rpm").arg("-e").args(&ids).stderr(Stdio::null()).status();
                }
            }
        }
        true
    }

    /// `lamppost __root-php <add|remove|purge-all> [version]`, as root.
    pub fn root(&self, args: &[String]) -> i32 {
        // SAFETY: geteuid() has no preconditions
        if unsafe { libc::geteuid() } != 0 {
            eprintln!("lamppost: __root-php must run as root");
            return 1;
        }
        let verb = args.first().map(String::as_str).unwrap_or("");
        let v = args.get(1).map(String::as_str).unwrap_or("");
        match verb {
            "add" | "remove" => {
                if !valid(v) {
                    eprintln!("lamppost: '{v}' is not a PHP version");
                    return 2;
                }
                if v == self.own() {
                    eprintln!("lamppost: PHP {v} is the distribution's own");
                    return 2;
                }
                let done = if verb == "add" { self.root_add(v) } else { self.root_remove(v) };
                i32::from(!done)
            }
            "purge-all" => {
                for v in self.installed_list() {
                    if !self.root_remove(&v) {
                        return 1;
                    }
                }
                i32::from(!self.root_cleanup())
            }
            _ => {
                eprintln!("lamppost: unknown __root-php verb");
                2
            }
        }
    }

    // --- which folder uses which version (php/versions.ini) ----------------------

    fn load(&self) -> State {
        let mut state = State { default: "distribution".into(), folders: BTreeMap::new() };
        let Ok(bytes) = std::fs::read(self.state_file()) else { return state };
        let text = String::from_utf8_lossy(&bytes);
        let mut section = String::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.len() >= 2 && line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].to_string();
                continue;
            }
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let (key, value) = line.split_once('=').unwrap_or((line, line));
            let key = key.trim_end_matches(' ');
            let value = value.trim_start_matches(' ');
            if section == "php" && key == "default" {
                if valid(value) {
                    state.default = value.to_string();
                }
            } else if section == "folders" && valid_folder(key) && (valid(value) || value == "distribution") {
                state.folders.insert(key.to_string(), value.to_string());
            }
        }
        state
    }

    fn save(&self, state: &State) -> bool {
        let mut text = format!(
            "# Which PHP version serves what - written by \"lamppost php\".\n[php]\ndefault = {}\n\n[folders]\n",
            state.default
        );
        for (folder, v) in &state.folders {
            text.push_str(&format!("{folder} = {v}\n"));
        }
        replace_file(&self.state_file(), &text)
    }

    /// The extra versions something is set to, installed ones only.
    fn used(&self, state: &State) -> Vec<String> {
        let mut list: Vec<String> = std::iter::once(&state.default)
            .chain(state.folders.values())
            .filter(|v| *v != "distribution" && !v.is_empty())
            .cloned()
            .collect();
        list.sort_by(|a, b| version_cmp(a, b));
        list.dedup();
        list.into_iter().filter(|v| self.installed(v)).collect()
    }

    // --- PHP-FPM, one per version --------------------------------------------------

    fn conf(&self, v: &str) -> String {
        self.path(&format!("php/versions/{v}/php-fpm.conf"))
    }

    fn sock(&self, v: &str) -> String {
        self.path(&format!("tmp/php-fpm-{v}.sock"))
    }

    fn pid(&self, v: &str) -> Option<String> {
        let pid = read_pid(Path::new(&self.path(&format!("tmp/php-fpm-{v}.pid"))));
        pid_is(&pid, &self.conf(v)).then_some(pid)
    }

    /// Derived from the version, rewritten at every start.
    fn write_conf(&self, v: &str) {
        let conf = self.conf(v);
        if let Some(dir) = Path::new(&conf).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::create_dir_all(self.path("php/logs"));
        let p = self.prefix;
        let tool_path = if self.d.tool_path.is_empty() { "/usr/local/bin:/usr/bin" } else { &self.d.tool_path };
        let mut text = format!(
            "; PHP {v} for LAMPPost - generated by \"lamppost php\", rewritten at every start.
; Settings for all versions: {p}/php/php.ini
[global]
pid = {p}/tmp/php-fpm-{v}.pid
error_log = {p}/php/logs/php-fpm-{v}.log
daemonize = yes
[lamppost-{v}]
listen = {sock}
listen.mode = 0600
pm = ondemand
pm.max_children = 10
pm.process_idle_timeout = 60s
catch_workers_output = yes
",
            sock = self.sock(v)
        );
        // workers only while there are requests: an unused version costs one idle process
        if !older(v, "7.3") {
            text.push_str("decorate_workers_output = no\n");
        }
        text.push_str(&format!(
            "env[LAMPPOST] = 1\nenv[PATH] = {tool_path}\nphp_admin_value[error_log] = {p}/php/logs/php_error_log\nphp_admin_flag[log_errors] = on\n"
        ));
        // php.ini says -1 (PHP 7.1 and newer); older versions need a number
        if older(v, "7.1") {
            text.push_str("php_admin_value[serialize_precision] = 17\n");
        }
        if let Err(e) = std::fs::write(&conf, text) {
            eprintln!("lamppost: {conf}: {e}");
        }
    }

    fn start(&self, v: &str) -> bool {
        if self.pid(v).is_some() {
            return true;
        }
        let _ = std::fs::remove_file(self.path(&format!("tmp/php-fpm-{v}.pid")));
        let _ = std::fs::remove_file(self.sock(v));
        self.write_conf(v);
        let started = run(Command::new(self.fpm_bin(v))
            .arg("--fpm-config")
            .arg(self.conf(v))
            .arg("-c")
            .arg(self.path("php/php.ini")));
        if !started {
            eprintln!("  PHP {v} did not start - see {}/php/logs/php-fpm-{v}.log", self.prefix);
        }
        started
    }

    fn stop(&self, v: &str) {
        if let Some(pid) = self.pid(v) {
            if let Err(e) = process::signal(&pid, libc::SIGQUIT) {
                eprintln!("lamppost: kill: {e}");
            }
            for _ in 0..25 {
                if !pid_alive(&pid) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        let _ = std::fs::remove_file(self.path(&format!("tmp/php-fpm-{v}.pid")));
        let _ = std::fs::remove_file(self.sock(v));
    }

    /// With Apache: every version something is set to.
    pub fn start_used(&self) -> bool {
        let state = self.load();
        let mut ok = true;
        for v in self.used(&state) {
            ok &= self.start(&v);
        }
        ok
    }

    /// With Apache: every version's PHP-FPM that has a PID file. False when
    /// the last PID file does not name a version (as the shell reported it).
    pub fn stop_all(&self) -> bool {
        let mut names: Vec<String> = std::fs::read_dir(self.path("tmp"))
            .map(|entries| entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.retain(|n| n.starts_with("php-fpm-") && n.ends_with(".pid") && n.len() >= "php-fpm-.pid".len());
        names.sort();
        let mut last = true;
        for name in names {
            let v = &name["php-fpm-".len()..name.len() - ".pid".len()];
            last = valid(v);
            if last {
                self.stop(v);
            }
        }
        last
    }

    /// Something else is in tmp/php-fpm-*.pid: an added version may run.
    pub fn any_running(&self) -> bool {
        std::fs::read_dir(self.path("tmp")).is_ok_and(|entries| {
            entries.flatten().any(|e| {
                let name = e.file_name();
                let name = name.to_string_lossy();
                name.starts_with("php-fpm-") && name.ends_with(".pid")
            })
        })
    }

    // --- Apache ------------------------------------------------------------------

    fn handler(&self, v: &str) -> String {
        if v == "distribution" {
            format!("SetHandler \"proxy:unix:{}/tmp/php-fpm.sock|fcgi://localhost\"", self.prefix)
        } else {
            format!("SetHandler \"proxy:unix:{}|fcgi://lamppost-php-{v}\"", self.sock(v))
        }
    }

    fn directory(&self, folder: &str, v: &str) -> String {
        let at = if folder.is_empty() { String::new() } else { format!("/{folder}") };
        format!(
            "<Directory \"{}/htdocs{at}\">\n    <FilesMatch \"\\.(php|phar)$\">\n        {}\n    </FilesMatch>\n</Directory>\n",
            self.prefix,
            self.handler(v)
        )
    }

    /// Writes httpd-php-versions.conf and makes httpd.conf load it. A folder
    /// whose version is not installed (any more) falls back to the default.
    pub fn generate(&self) -> bool {
        let state = self.load();
        let file = self.apache_file();
        if let Some(dir) = Path::new(&file).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut text = format!(
            "# PHP versions per folder - generated by \"lamppost php\" from\n# {}. Do not edit: it is rewritten.\n# Everything not named here runs with the distribution's PHP (httpd.conf).\n",
            self.state_file()
        );
        for v in self.used(&state) {
            text.push_str(&format!("\n<Proxy \"fcgi://lamppost-php-{v}\" enablereuse=on max=10>\n</Proxy>\n"));
        }
        if state.default != "distribution" && self.installed(&state.default) {
            text.push_str("\n# the default for everything in htdocs\n");
            text.push_str(&self.directory("", &state.default));
            text.push_str("\n# LAMPPost's own pages always run with the distribution's PHP\n");
            for folder in OWN_FOLDERS {
                text.push_str(&self.directory(folder, "distribution"));
            }
        }
        for (folder, v) in &state.folders {
            if v != "distribution" && !self.installed(v) {
                continue;
            }
            text.push('\n');
            text.push_str(&self.directory(folder, v));
        }
        if !replace_file(&file, &text) {
            return false;
        }
        let httpd_conf = self.path("apache/conf/httpd.conf");
        let included = std::fs::read(&httpd_conf)
            .is_ok_and(|t| t.windows(b"httpd-php-versions.conf".len()).any(|w| w == b"httpd-php-versions.conf"));
        if !included {
            let appended = std::fs::OpenOptions::new().create(true).append(true).open(&httpd_conf).and_then(|mut f| {
                f.write_all(b"\n# PHP versions per folder (\"lamppost php\")\nIncludeOptional conf/extra/httpd-php-versions.conf\n")
            });
            if let Err(e) = appended {
                eprintln!("lamppost: {httpd_conf}: {e}");
                return false;
            }
        }
        true
    }

    fn apache_running(&self) -> bool {
        let pid = read_pid(Path::new(&self.path("apache/logs/httpd.pid")));
        pid_is(&pid, &self.path("apache/conf/httpd.conf"))
    }

    /// After a change: the new configuration, the PHP-FPMs it needs, and
    /// Apache reloads without dropping requests (when it runs).
    fn apply(&self) -> bool {
        if !self.generate() {
            return false;
        }
        if !self.apache_running() {
            return true;
        }
        let state = self.load();
        let used = self.used(&state);
        for v in &used {
            if !self.start(v) {
                return false;
            }
        }
        let conf = self.path("apache/conf/httpd.conf");
        let test = || Command::new(&self.d.apache_bin).arg("-f").arg(&conf).arg("-t").stdin(Stdio::null()).spawn_combined();
        match test() {
            Some((true, _)) => {}
            _ => {
                eprintln!("lamppost: Apache does not accept its configuration - not reloaded:");
                let (_, text) = test().unwrap_or((false, String::new()));
                for line in text.lines() {
                    eprintln!("  {line}");
                }
                return false;
            }
        }
        if !run(Command::new(&self.d.apache_bin).arg("-f").arg(&conf).args(["-k", "graceful"])) {
            return false;
        }
        // versions nothing is set to any more
        for v in self.installed_list() {
            if !in_words(&v, &used) {
                self.stop(&v);
            }
        }
        true
    }

    // --- the php<version> commands -----------------------------------------------

    /// php/bin/php8.3 runs that version with LAMPPost's php.ini.
    fn wrapper(&self, v: &str) {
        let _ = std::fs::create_dir_all(self.path("php/bin"));
        let file = self.path(&format!("php/bin/php{v}"));
        let text = format!(
            "#!/bin/sh\n# PHP {v} with LAMPPost's settings - written by \"lamppost php add {v}\".\nexec \"{}\" -c \"{}/php/php.ini\" \"$@\"\n",
            self.cli_bin(v),
            self.prefix
        );
        let written = std::fs::write(&file, text)
            .and_then(|()| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)));
        if let Err(e) = written {
            eprintln!("lamppost: {file}: {e}");
        }
    }

    // --- commands --------------------------------------------------------------------

    /// The folders of htdocs a version can be chosen for.
    fn htdocs_folders(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.path("htdocs"))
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
        names.retain(|n| valid_folder(n) && !OWN_FOLDERS.contains(&n.as_str()));
        names
    }

    fn cmd_list(&self, args: &[String]) -> i32 {
        let own = self.own().to_string();
        let state = self.load();
        let source = self.source_name().unwrap_or("");
        let installed = self.installed_list();
        if args.first().map(String::as_str) == Some("--ini") {
            let offered = self.offered();
            println!("[php]");
            println!("distribution = {own}");
            println!("default = {}", state.default);
            println!("source = {source}");
            println!("source_added = {}", yes_no(self.source_added()));
            println!("installed = {}", installed.join(" "));
            println!("available = {}", offered.join(" "));
            println!("available_eol = {}", offered.iter().filter(|v| eol(v)).cloned().collect::<Vec<_>>().join(" "));
            println!("distribution_folders = {}", state.folders_of("distribution"));
            println!("htdocs = {}", self.htdocs_folders().join(" "));
            for v in &installed {
                println!();
                println!("[version:{v}]");
                println!("version = {v}");
                println!("running = {}", yes_no(self.pid(v).is_some()));
                println!("eol = {}", yes_no(eol(v)));
                println!("folders = {}", state.folders_of(v));
                println!("command = {}/php/bin/php{v}", self.prefix);
            }
            println!();
            println!("[folders]");
            for (folder, v) in &state.folders {
                println!("{folder} = {v}");
            }
            return 0;
        }
        println!("{:<6} {:<14} Used by", "PHP", "");
        let note = if state.default == "distribution" { "everything else" } else { "LAMPPost's own pages" };
        let folders = state.folders_of("distribution");
        let folders = if folders.is_empty() { String::new() } else { format!(", {folders}") };
        println!("{own:<6} {:<14} {note}{folders}", "distribution");
        for v in &installed {
            let mut folders = state.folders_of(v);
            if state.default == *v {
                folders = if folders.is_empty() { "everything else".into() } else { format!("everything else, {folders}") };
            }
            if folders.is_empty() {
                folders = "-".into();
            }
            let note = if eol(v) { "  (no security fixes from php.net any more)" } else { "" };
            println!("{v:<6} {:<14} {folders}{note}", "added");
        }
        if !source.is_empty() {
            println!();
            let offered: String = self.offered().iter().map(|v| format!("{v} ")).collect();
            println!("Can be added: {offered}");
            println!("  lamppost php add <version>   from {source}");
        }
        0
    }

    fn cmd_add(&self, args: &[String]) -> i32 {
        let v = args.first().map(String::as_str).unwrap_or("");
        let yes = args.get(1).map(String::as_str) == Some("--yes");
        if !valid(v) {
            eprintln!("lamppost: '{v}' is not a PHP version (for example: 8.3)");
            return 2;
        }
        if v == self.own() {
            println!("PHP {v} is your distribution's PHP - it is there already.");
            return 0;
        }
        if self.installed(v) {
            self.wrapper(v);
            println!("PHP {v} is installed already.");
            return 0;
        }
        let Some(source) = self.source_name() else {
            eprintln!("lamppost: more PHP versions are available on Fedora, Debian, Ubuntu and macOS only");
            return 1;
        };
        if !in_words(v, &self.offered()) {
            eprintln!("lamppost: PHP {v} is not offered for this system (see: lamppost php list)");
            return 2;
        }
        if !self.source_added() {
            println!("PHP {v} is not in your distribution. It comes from {source},");
            println!("a package source that is not part of your distribution. LAMPPost adds it");
            println!("limited to PHP packages that install next to your distribution's PHP; it");
            println!("cannot replace other packages. \"lamppost php remove\" of the last added");
            println!("version takes the source away again.");
            if !yes {
                // SAFETY: isatty() has no preconditions
                if unsafe { libc::isatty(0) } != 1 {
                    eprintln!("lamppost: run it with --yes to confirm");
                    return 2;
                }
                eprint!("Add this package source and install PHP {v}? [y/N] ");
                let _ = std::io::stderr().flush();
                let mut answer = String::new();
                let _ = std::io::stdin().lock().read_line(&mut answer);
                // read(1) drops the blanks around the answer
                if !matches!(answer.trim_matches([' ', '\t', '\n']), "y" | "Y" | "yes" | "Yes") {
                    println!("Nothing changed.");
                    return 1;
                }
            }
        }
        if eol(v) {
            println!("Note: php.net no longer fixes security problems in PHP {v}.");
        }
        if self.d.family == "brew" {
            println!("Installing PHP {v} with Homebrew (php@{v})");
            if !run(Command::new(&self.d.brew_bin).arg("install").arg(format!("php@{v}")))
                || !distro::executable(&self.fpm_bin(v))
            {
                eprintln!("lamppost: PHP {v} was not installed - Homebrew may not offer php@{v} any more");
                return 1;
            }
        } else {
            println!("Installing PHP {v} (asks for your password)");
            if !run(Command::new("pkexec").arg(self.path("lamppost")).args(["__root-php", "add", v])) {
                eprintln!("lamppost: PHP {v} was not installed");
                return 1;
            }
        }
        self.wrapper(v);
        println!("PHP {v} is ready:");
        println!("  lamppost php use {v} --folder <folder in htdocs>   one website");
        println!("  lamppost php default {v}                           everything in htdocs");
        println!("  {}/php/bin/php{v}                    in a terminal", self.prefix);
        0
    }

    fn cmd_remove(&self, args: &[String]) -> i32 {
        let v = args.first().map(String::as_str).unwrap_or("");
        let force = args.get(1).map(String::as_str) == Some("--force");
        if !valid(v) {
            eprintln!("lamppost: '{v}' is not a PHP version");
            return 2;
        }
        if !self.installed(v) {
            eprintln!("lamppost: PHP {v} was not added (see: lamppost php list)");
            return 2;
        }
        let mut state = self.load();
        if state.default == v || !state.folders_of(v).is_empty() {
            if !force {
                let default = if state.default == v { "default; " } else { "" };
                eprintln!("lamppost: PHP {v} is in use ({default}{}).", state.folders_of(v));
                eprintln!("  Choose another version first, or use --force: those go back to the default.");
                return 1;
            }
            if state.default == v {
                state.default = "distribution".into();
            }
            state.folders.retain(|_, version| version != v);
            if !self.save(&state) {
                return 1;
            }
        }
        self.apply();
        self.stop(v);
        if self.d.family == "brew" {
            println!("Removing PHP {v} (brew uninstall php@{v})");
            if !run(Command::new(&self.d.brew_bin).arg("uninstall").arg(format!("php@{v}"))) {
                eprintln!("lamppost: PHP {v} was not removed");
                return 1;
            }
        } else {
            println!("Removing PHP {v} (asks for your password)");
            if !run(Command::new("pkexec").arg(self.path("lamppost")).args(["__root-php", "remove", v])) {
                eprintln!("lamppost: PHP {v} was not removed");
                return 1;
            }
        }
        let _ = std::fs::remove_file(self.path(&format!("php/bin/php{v}")));
        let _ = std::fs::remove_dir_all(self.path(&format!("php/versions/{v}")));
        if self.d.family != "brew" && !self.source_added() {
            println!("No added version is left: the extra package source is gone too.");
        }
        println!("PHP {v} removed");
        0
    }

    /// A version that can be chosen ("distribution" too); Err is the exit code.
    fn wanted(&self, v: &str) -> Result<(), i32> {
        if v == "distribution" || v == self.own() {
            return Ok(());
        }
        if !valid(v) {
            eprintln!("lamppost: '{v}' is not a PHP version");
            return Err(2);
        }
        if !self.installed(v) {
            eprintln!("lamppost: PHP {v} is not installed - first: lamppost php add {v}");
            return Err(1);
        }
        Ok(())
    }

    fn shown(&self, v: &str) -> String {
        if v == "distribution" { format!("{} (distribution)", self.own()) } else { v.to_string() }
    }

    fn cmd_use(&self, args: &[String]) -> i32 {
        let mut v = args.first().cloned().unwrap_or_default();
        let mut folder = if args.get(1).map(String::as_str) == Some("--folder") {
            args.get(2).cloned().unwrap_or_default()
        } else {
            String::new()
        };
        if folder.ends_with('/') {
            folder.pop();
        }
        if folder.is_empty() {
            eprintln!("Usage: lamppost php use <version|distribution> --folder <folder in htdocs>");
            return 2;
        }
        if let Err(code) = self.wanted(&v) {
            return code;
        }
        if !valid_folder(&folder) {
            eprintln!("lamppost: '{folder}' is not a folder name LAMPPost can use (letters, digits, . _ -)");
            return 2;
        }
        if !Path::new(&self.path(&format!("htdocs/{folder}"))).is_dir() {
            eprintln!("lamppost: there is no folder {}/htdocs/{folder}", self.prefix);
            return 2;
        }
        let top = folder.split('/').next().unwrap_or("");
        if OWN_FOLDERS.contains(&top) {
            eprintln!("lamppost: {folder} is one of LAMPPost's own pages - they always use the distribution's PHP");
            return 2;
        }
        let mut state = self.load();
        if v == self.own() {
            v = "distribution".into();
        }
        if v == state.default {
            state.folders.remove(&folder); // the default needs no entry
        } else {
            state.folders.insert(folder.clone(), v.clone());
        }
        if !self.save(&state) || !self.apply() {
            return 1;
        }
        println!("http://localhost/{folder}/ now runs with PHP {}", self.shown(&v));
        0
    }

    fn cmd_default(&self, args: &[String]) -> i32 {
        let mut v = args.first().cloned().unwrap_or_default();
        if let Err(code) = self.wanted(&v) {
            return code;
        }
        let mut state = self.load();
        if v == self.own() {
            v = "distribution".into();
        }
        state.default = v.clone();
        // folders that named the new default need no entry of their own
        state.folders.retain(|_, version| *version != v);
        if !self.save(&state) || !self.apply() {
            return 1;
        }
        println!("Everything in htdocs without its own choice now runs with PHP {}", self.shown(&v));
        0
    }

    /// `lamppost php <command> ...`
    pub fn cli(&self, args: &[String]) -> i32 {
        let cmd = args.first().map(String::as_str).filter(|c| !c.is_empty()).unwrap_or("list");
        let rest = args.get(1..).unwrap_or(&[]);
        match cmd {
            "list" => self.cmd_list(rest),
            "add" => self.cmd_add(rest),
            "remove" => self.cmd_remove(rest),
            "use" => self.cmd_use(rest),
            "default" => self.cmd_default(rest),
            _ => {
                eprintln!("{USAGE}");
                2
            }
        }
    }
}

/// Writes a new file (as `cat > file`).
fn write_new(path: &str, text: &str) -> bool {
    match std::fs::write(path, text) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("lamppost: {path}: {e}");
            false
        }
    }
}

/// Every installed Debian package's name, sorted (C order, as root's sort).
fn dpkg_packages() -> Vec<String> {
    let mut list: Vec<String> =
        output(Command::new("dpkg-query").args(["-W", "-f=${Package}\n"])).lines().map(String::from).collect();
    list.sort();
    list
}

fn deb_installed(package: &str) -> bool {
    output(Command::new("dpkg-query").args(["-W", "-f=${Status}", package])).contains("ok installed")
}

/// A command's stdout and stderr in one stream, as `2>&1` gives them.
trait SpawnCombined {
    fn spawn_combined(&mut self) -> Option<(bool, String)>;
}

impl SpawnCombined for Command {
    fn spawn_combined(&mut self) -> Option<(bool, String)> {
        let (mut reader, writer) = std::io::pipe().ok()?;
        self.stdout(writer.try_clone().ok()?).stderr(writer);
        let mut child = self.spawn().ok()?;
        // the parent's copies must close, or the read never ends
        self.stdout(Stdio::null()).stderr(Stdio::null());
        let mut text = String::new();
        let _ = reader.read_to_string(&mut text);
        let ok = child.wait().is_ok_and(|s| s.success());
        Some((ok, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        for v in ["5.6", "7.0", "7.4", "8.0", "8.6", "9.9"] {
            assert!(valid(v), "{v}");
        }
        for v in ["", "5.5", "7.5", "8", "8.10", "10.0", "8.3 ", "a.b"] {
            assert!(!valid(v), "{v}");
        }
        assert!(older("7.4", "8.0"));
        assert!(!older("8.0", "7.4"));
        assert!(older("5.6", "7.1"));
    }

    #[test]
    fn folders() {
        for f in ["shop", "shop/v2", "a.b_c-d", "deep/er/still"] {
            assert!(valid_folder(f), "{f}");
        }
        for f in ["", "../apache", "odd name", "shop/./x", "/etc", "a//b", "shop/", "..", "."] {
            assert!(!valid_folder(f), "{f}");
        }
    }
}
