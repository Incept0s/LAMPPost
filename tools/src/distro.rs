//! Where this system keeps the programs LAMPPost starts - what src/distro.sh
//! detects, found the same way: Fedora, Debian and Homebrew (macOS) put the
//! same software in different places, so nothing is hard-coded.
//!
//! src/distro.sh stays for install.sh, uninstall.sh and the addons; the two
//! must find the same programs (tests/cli.sh compares them).
use std::path::Path;
use std::process::{Command, Stdio};

/// Everything distro.sh exports, under the same names. A program that was not
/// found is an empty string, as in the shell.
#[derive(Clone, Debug, Default)]
pub struct Distro {
    pub os: String,
    pub family: String,
    pub brew_prefix: String,
    pub brew_bin: String,
    pub bash_bin: String,
    pub apache_bin: String,
    pub apache_moddir: String,
    pub mime_types: String,
    pub phpfpm_bin: String,
    pub php_bin: String,
    pub mariadbd_bin: String,
    pub mariadb_install_db: String,
    pub mariadb_client: String,
    pub mariadb_basedir: String,
    pub pma_dir: String,
    pub pma_conf: String,
    pub tomcat_home: String,
    pub tomcat_conf: String,
    pub tomcat_webapps: String,
    pub java_bin: String,
    pub python_bin: String,
    pub python_system: String,
    pub openssl_bin: String,
    pub tool_path: String,
    pub web_group: String,
    pub pg_bindir: String,
    pub sqlite_bin: String,
    pub mariadb_dump: String,
    pub node_bin: String,
    pub npm_bin: String,
    pub valkey_server: String,
    pub valkey_cli: String,
}

impl Distro {
    /// The variables in distro.sh's export order, for programs started from here.
    pub fn vars(&self) -> [(&'static str, &str); 32] {
        [
            ("LAMPPOST_OS", &self.os),
            ("LAMPPOST_FAMILY", &self.family),
            ("BREW_PREFIX", &self.brew_prefix),
            ("BREW_BIN", &self.brew_bin),
            ("BASH_BIN", &self.bash_bin),
            ("APACHE_BIN", &self.apache_bin),
            ("APACHE_MODDIR", &self.apache_moddir),
            ("MIME_TYPES", &self.mime_types),
            ("PHPFPM_BIN", &self.phpfpm_bin),
            ("PHP_BIN", &self.php_bin),
            ("MARIADBD_BIN", &self.mariadbd_bin),
            ("MARIADB_INSTALL_DB", &self.mariadb_install_db),
            ("MARIADB_CLIENT", &self.mariadb_client),
            ("MARIADB_BASEDIR", &self.mariadb_basedir),
            ("PMA_DIR", &self.pma_dir),
            ("PMA_CONF", &self.pma_conf),
            ("TOMCAT_HOME", &self.tomcat_home),
            ("TOMCAT_CONF", &self.tomcat_conf),
            ("TOMCAT_WEBAPPS", &self.tomcat_webapps),
            ("JAVA_BIN", &self.java_bin),
            ("PYTHON_BIN", &self.python_bin),
            ("PYTHON_SYSTEM", &self.python_system),
            ("OPENSSL_BIN", &self.openssl_bin),
            ("TOOL_PATH", &self.tool_path),
            ("WEB_GROUP", &self.web_group),
            ("PG_BINDIR", &self.pg_bindir),
            ("SQLITE_BIN", &self.sqlite_bin),
            ("MARIADB_DUMP", &self.mariadb_dump),
            ("NODE_BIN", &self.node_bin),
            ("NPM_BIN", &self.npm_bin),
            ("VALKEY_SERVER", &self.valkey_server),
            ("VALKEY_CLI", &self.valkey_cli),
        ]
    }

    pub fn is_macos(&self) -> bool {
        self.os == "macos"
    }

    /// Looks again (after packages were installed).
    #[cfg(target_os = "macos")]
    pub fn detect() -> Distro {
        let brew_prefix = ["/opt/homebrew", "/usr/local"]
            .into_iter()
            .find(|c| executable(&format!("{c}/bin/brew")))
            .unwrap_or("")
            .to_string();
        let b = if brew_prefix.is_empty() { "/nonexistent".to_string() } else { brew_prefix.clone() };
        let at = |path: &str| format!("{b}/{path}");
        let tomcat_home = first_dir(&[&at("opt/tomcat/libexec")]);
        let python = first_file(&[&at("bin/python3")]);
        let mut pg_bindir = String::new();
        for candidate in version_sorted_desc(glob_dirs(&at("opt"), "postgresql@", "/bin")) {
            if executable(&format!("{candidate}/postgres")) && executable(&format!("{candidate}/pg_ctl")) {
                pg_bindir = candidate;
                break;
            }
        }
        Distro {
            os: "macos".into(),
            family: "brew".into(),
            brew_bin: if brew_prefix.is_empty() { String::new() } else { format!("{brew_prefix}/bin/brew") },
            bash_bin: first_file(&[&at("bin/bash")]),
            apache_bin: first_file(&[&at("opt/httpd/bin/httpd")]),
            apache_moddir: first_dir(&[&at("opt/httpd/lib/httpd/modules")]),
            mime_types: at("etc/httpd/mime.types"),
            phpfpm_bin: first_file(&[&at("opt/php/sbin/php-fpm")]),
            php_bin: first_file(&[&at("opt/php/bin/php")]),
            valkey_server: first_file(&[&at("opt/valkey/bin/valkey-server"), &at("opt/redis/bin/redis-server")]),
            valkey_cli: first_file(&[&at("opt/valkey/bin/valkey-cli"), &at("opt/redis/bin/redis-cli")]),
            mariadbd_bin: first_file(&[&at("opt/mariadb/bin/mariadbd"), &at("opt/mariadb/sbin/mariadbd")]),
            mariadb_install_db: first_file(&[&at("opt/mariadb/bin/mariadb-install-db")]),
            mariadb_client: first_file(&[&at("opt/mariadb/bin/mariadb")]),
            mariadb_dump: first_file(&[&at("opt/mariadb/bin/mariadb-dump")]),
            mariadb_basedir: first_dir(&[&at("opt/mariadb")]),
            pma_dir: first_dir(&[&at("share/phpmyadmin")]),
            pma_conf: Some(at("etc/phpmyadmin.config.inc.php")).filter(|f| Path::new(f).is_file()).unwrap_or_default(),
            tomcat_conf: if tomcat_home.is_empty() { String::new() } else { format!("{tomcat_home}/conf") },
            tomcat_webapps: if tomcat_home.is_empty() { String::new() } else { format!("{tomcat_home}/webapps") },
            tomcat_home,
            pg_bindir,
            sqlite_bin: first_file(&[&at("opt/sqlite/bin/sqlite3"), "/usr/bin/sqlite3"]),
            node_bin: first_file(&[&at("bin/node")]),
            npm_bin: first_file(&[&at("bin/npm")]),
            java_bin: first_file(&[&at("opt/openjdk/bin/java")]),
            python_system: python.clone(),
            python_bin: python,
            openssl_bin: first_file(&[&at("opt/openssl@3/bin/openssl"), "/usr/bin/openssl"]),
            tool_path: format!("{b}/bin:/usr/local/bin:/usr/bin:/bin"),
            web_group: String::new(),
            brew_prefix,
        }
    }

    /// Looks again (after packages were installed).
    #[cfg(not(target_os = "macos"))]
    pub fn detect() -> Distro {
        // package family: rpm (Fedora, RHEL) or deb (Debian, Ubuntu)
        let family = if in_path("rpm") {
            "rpm"
        } else if in_path("dpkg-query") {
            "deb"
        } else {
            "unknown"
        };
        let mut phpfpm_bin = first_file(&["/usr/bin/php-fpm", "/usr/sbin/php-fpm"]);
        let mut php_bin = first_file(&["/usr/bin/php"]);
        if phpfpm_bin.is_empty() {
            // Debian names the binary after the PHP version (php-fpm8.3)
            let mut fpm: Vec<String> = ["/usr/sbin", "/usr/bin"]
                .iter()
                .flat_map(|dir| glob_files(dir, "php-fpm"))
                .collect();
            fpm.sort_by(|a, b| version_cmp(a, b));
            if fpm.len() > 1 {
                // several versions ("lamppost php add" installs more): the
                // distribution's own is the one its php-fpm package depends on
                let own = debian_php_fpm_dependency();
                phpfpm_bin = first_file(&[&format!("/usr/sbin/php-fpm{}", own.get(3..6).unwrap_or(""))]);
            }
            if phpfpm_bin.is_empty() {
                phpfpm_bin = fpm.last().cloned().unwrap_or_default();
            }
            // the php command of the same version (/usr/bin/php follows the newest)
            let own = phpfpm_bin.rsplit_once("php-fpm").map(|(_, v)| v).unwrap_or(&phpfpm_bin);
            if !own.is_empty() && executable(&format!("/usr/bin/php{own}")) {
                php_bin = format!("/usr/bin/php{own}");
            }
        }
        let mut pg_bindir = String::new();
        let mut candidates = vec!["/usr/bin".to_string()];
        candidates.extend(version_sorted_desc(glob_dirs("/usr/lib/postgresql", "", "/bin")));
        for candidate in candidates {
            if executable(&format!("{candidate}/postgres")) && executable(&format!("{candidate}/pg_ctl")) {
                pg_bindir = candidate;
                break;
            }
        }
        let python = first_file(&["/usr/bin/python3"]);
        Distro {
            os: "linux".into(),
            family: family.into(),
            brew_prefix: String::new(),
            brew_bin: String::new(),
            mariadb_basedir: String::new(),
            bash_bin: "/bin/bash".into(),
            apache_bin: first_file(&["/usr/bin/httpd", "/usr/sbin/httpd", "/usr/sbin/apache2"]),
            apache_moddir: first_dir(&["/usr/lib64/httpd/modules", "/usr/lib/httpd/modules", "/usr/lib/apache2/modules"]),
            mime_types: "/etc/mime.types".into(),
            phpfpm_bin,
            php_bin,
            valkey_server: first_file(&[
                "/usr/bin/valkey-server",
                "/usr/sbin/valkey-server",
                "/usr/bin/redis-server",
                "/usr/sbin/redis-server",
            ]),
            valkey_cli: first_file(&["/usr/bin/valkey-cli", "/usr/bin/redis-cli"]),
            mariadbd_bin: first_file(&["/usr/bin/mariadbd", "/usr/sbin/mariadbd", "/usr/sbin/mysqld"]),
            mariadb_install_db: first_file(&["/usr/bin/mariadb-install-db", "/usr/bin/mysql_install_db"]),
            mariadb_client: first_file(&["/usr/bin/mariadb", "/usr/bin/mysql"]),
            mariadb_dump: first_file(&["/usr/bin/mariadb-dump", "/usr/bin/mysqldump"]),
            // phpMyAdmin (Fedora spells it with capitals, Debian does not)
            pma_dir: first_dir(&["/usr/share/phpMyAdmin", "/usr/share/phpmyadmin"]),
            pma_conf: ["/etc/phpMyAdmin/config.inc.php", "/etc/phpmyadmin/config.inc.php"]
                .into_iter()
                .find(|f| Path::new(f).is_file())
                .unwrap_or("")
                .into(),
            tomcat_home: first_dir(&["/usr/share/tomcat", "/usr/share/tomcat10", "/usr/share/tomcat9"]),
            tomcat_conf: first_dir(&["/etc/tomcat", "/etc/tomcat10", "/etc/tomcat9"]),
            tomcat_webapps: first_dir(&[
                "/var/lib/tomcat/webapps",
                "/var/lib/tomcat10/webapps",
                "/var/lib/tomcat9/webapps",
            ]),
            pg_bindir,
            sqlite_bin: first_file(&["/usr/bin/sqlite3"]),
            // Node.js and npm (lamppost-node): the distribution's, not a version manager's
            node_bin: first_file(&["/usr/bin/node", "/usr/bin/nodejs"]),
            npm_bin: first_file(&["/usr/bin/npm"]),
            java_bin: first_file(&["/usr/bin/java"]),
            python_system: python.clone(),
            python_bin: python,
            openssl_bin: first_file(&["/usr/bin/openssl"]),
            tool_path: "/usr/local/bin:/usr/bin".into(),
            // the group that may read phpMyAdmin's configuration
            web_group: ["apache", "www-data"].into_iter().find(|g| group_exists(g)).unwrap_or("").into(),
        }
    }
}

/// `[ -x path ]`: exists and may be executed (or searched) by this user.
pub fn executable(path: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(path) else { return false };
    // SAFETY: c is a valid NUL-terminated string
    !path.is_empty() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
}

fn first_file(candidates: &[&str]) -> String {
    candidates.iter().find(|c| executable(c)).map(|c| c.to_string()).unwrap_or_default()
}

fn first_dir(candidates: &[&str]) -> String {
    candidates.iter().find(|c| Path::new(c).is_dir()).map(|c| c.to_string()).unwrap_or_default()
}

/// `command -v <name>`: an executable file of that name in $PATH.
pub fn in_path(name: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|dir| {
        let file = dir.join(name);
        file.is_file() && executable(&file.to_string_lossy())
    })
}

#[cfg(not(target_os = "macos"))]
fn group_exists(name: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(name) else { return false };
    // SAFETY: c is a valid NUL-terminated string; only the pointer is checked
    !unsafe { libc::getgrnam(c.as_ptr()) }.is_null()
}

/// `<dir>/<prefix>[0-9]*`: the files whose name is the prefix and then a digit.
#[cfg(not(target_os = "macos"))]
fn glob_files(dir: &str, prefix: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.strip_prefix(prefix).and_then(|rest| rest.chars().next()).is_some_and(|c| c.is_ascii_digit()))
        .map(|name| format!("{dir}/{name}"))
        .collect()
}

/// `<dir>/<prefix>*<suffix>`: the names that a shell glob would list (the
/// existence of the suffix path is checked later, as in the shell).
fn glob_dirs(dir: &str, prefix: &str, suffix: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with(prefix) && !name.starts_with('.'))
        .filter(|name| Path::new(&format!("{dir}/{name}{suffix}")).exists())
        .map(|name| format!("{dir}/{name}{suffix}"))
        .collect()
}

fn version_sorted_desc(mut list: Vec<String>) -> Vec<String> {
    list.sort_by(|a, b| version_cmp(b, a));
    list
}

/// `sort -V` for the names here: runs of digits compare as numbers.
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let da = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let db = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let na = std::str::from_utf8(&a[..da]).unwrap_or("0").trim_start_matches('0');
                let nb = std::str::from_utf8(&b[..db]).unwrap_or("0").trim_start_matches('0');
                let order = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
                a = &a[da..];
                b = &b[db..];
            }
            (Some(x), Some(y)) => {
                if x != y {
                    return x.cmp(y);
                }
                a = &a[1..];
                b = &b[1..];
            }
        }
    }
}

/// Debian: the "php8.4-fpm" that the php-fpm package depends on, or "".
#[cfg(not(target_os = "macos"))]
fn debian_php_fpm_dependency() -> String {
    let Ok(out) = Command::new("dpkg-query")
        .args(["-W", "-f=${Depends}", "php-fpm"])
        .stderr(Stdio::null())
        .output()
    else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    // grep -o 'php[0-9.]*-fpm' | head -n1
    let mut rest = text.as_ref();
    while let Some(at) = rest.find("php") {
        let after = &rest[at + 3..];
        let digits = after.bytes().take_while(|c| c.is_ascii_digit() || *c == b'.').count();
        if after[digits..].starts_with("-fpm") {
            return format!("php{}-fpm", &after[..digits]);
        }
        rest = &rest[at + 3..];
    }
    String::new()
}

/// macOS: is a Homebrew formula installed? Homebrew links each one as
/// opt/<formula>; for "python3" (an alias) the command itself is the sign.
pub fn brew_has(distro: &Distro, formula: &str) -> bool {
    if formula == "python3" {
        executable(&format!("{}/bin/python3", distro.brew_prefix))
    } else {
        Path::new(&format!("{}/opt/{formula}", distro.brew_prefix)).exists()
    }
}

/// Is a distribution package (Homebrew formula) installed?
pub fn package_installed(distro: &Distro, package: &str) -> bool {
    match distro.family.as_str() {
        "brew" => brew_has(distro, package),
        "deb" => Command::new("dpkg-query")
            .args(["-W", "-f=${Status}", package])
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("ok installed")),
        _ => Command::new("rpm")
            .args(["-q", package])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn versions() {
        assert_eq!(version_cmp("/usr/sbin/php-fpm8.4", "/usr/sbin/php-fpm8.10"), Ordering::Less);
        assert_eq!(version_cmp("/usr/lib/postgresql/9/bin", "/usr/lib/postgresql/17/bin"), Ordering::Less);
        assert_eq!(version_cmp("a7.4", "a7.4"), Ordering::Equal);
        assert_eq!(
            version_sorted_desc(vec!["x/9/bin".into(), "x/17/bin".into(), "x/16/bin".into()]),
            vec!["x/17/bin", "x/16/bin", "x/9/bin"]
        );
    }
}
