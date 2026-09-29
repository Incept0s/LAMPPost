//! lamppost-node's apps as the panel sees them: read from their folders in
//! /opt/lamppost/apps (instance.ini, run/app.pid, /proc), never by running a
//! program per poll. Adding, starting and stopping is left to "lamppost app".
use crate::ini::Ini;
use crate::modules::{cmdline_contains, read_pid};
use crate::settings::path;
use std::path::{Path, PathBuf};

pub fn root() -> PathBuf {
    path("apps")
}

pub struct WebApp {
    pub name: String,
    pub dir: PathBuf,
    /// the project folder
    pub path: String,
    pub port: Option<u16>,
    pub command: String,
    /// the node binary from instance.ini; empty: the distribution's
    pub node: String,
    pub autostart: bool,
    // live state
    pub pid: Option<i32>,
    /// "Starting", "Stopping" ... while lamppost-node works on it
    pub busy: Option<&'static str>,
}

impl WebApp {
    fn load(dir: &Path) -> Option<WebApp> {
        let name = dir.file_name()?.to_string_lossy().to_string();
        if !crate::databases::valid_name(&name) {
            return None;
        }
        let file = dir.join("instance.ini");
        if !file.is_file() {
            return None;
        }
        let ini = Ini::load(&file);
        let get = |key: &str| ini.get("instance", key).unwrap_or("").to_string();
        Some(WebApp {
            dir: dir.to_path_buf(),
            path: get("path"),
            port: get("port").parse().ok(),
            command: get("command"),
            node: get("node"),
            autostart: ini.get_bool("instance", "autostart", false),
            pid: None,
            busy: None,
            name,
        })
    }

    pub fn running(&self) -> bool {
        self.pid.is_some()
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port.unwrap_or_default())
    }

    /// Its own Node.js choice points at a version that is gone.
    pub fn node_missing(&self) -> bool {
        !self.node.is_empty() && !Path::new(&self.node).exists()
    }

    /// "Node 26.10.0", "Node 24 (distribution)" - from the path, no program run
    pub fn node_label(&self) -> Option<String> {
        if self.node.is_empty() {
            return None;
        }
        let id = Path::new(&self.node).parent()?.parent()?.file_name()?.to_string_lossy().to_string();
        Some(match (id.strip_prefix('v'), id.strip_prefix("distro-")) {
            (Some(version), _) => format!("Node {version}"),
            (_, Some(major)) => format!("Node {major} (distribution)"),
            _ => format!("Node: {}", self.node),
        })
    }

    pub fn log_file(&self) -> PathBuf {
        self.dir.join("logs/app.log")
    }

    /// lamppost-node starts every app under "bash -c ... lamppost-app <folder> ...",
    /// so its command line names the app's folder.
    fn refresh(&mut self) {
        self.pid = read_pid(&self.dir.join("run/app.pid"))
            .filter(|pid| cmdline_contains(*pid, &format!("lamppost-app {} ", self.dir.display())));
    }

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

/// Read the app folders again, keeping what only the panel knows (busy).
pub fn refresh(apps: &mut Vec<WebApp>) {
    let mut fresh: Vec<WebApp> = std::fs::read_dir(root())
        .map(|dir| dir.flatten().filter_map(|entry| WebApp::load(&entry.path())).collect())
        .unwrap_or_default();
    fresh.sort_by(|a, b| a.name.cmp(&b.name));
    for app in &mut fresh {
        app.busy = apps.iter().find(|old| old.name == app.name).and_then(|old| old.busy);
        app.refresh();
    }
    *apps = fresh;
}

/// "lamppost app node": the Node.js and npm apps run with.
#[derive(Clone, Default)]
pub struct NodeInfo {
    /// the default version's id: distribution, distro-24, v26.10.0
    pub id: String,
    pub path: String,
    pub version: String,
    pub npm_version: String,
    pub install: String,
    pub next_port: Option<u16>,
}

pub fn parse_node(text: &str) -> NodeInfo {
    let ini = Ini::parse(text);
    let get = |key: &str| ini.get("node", key).unwrap_or("").to_string();
    NodeInfo {
        id: get("id"),
        path: get("path"),
        version: get("version"),
        npm_version: get("npm_version"),
        install: get("install"),
        next_port: get("next_port").parse().ok(),
    }
}

/// A Node.js version from "lamppost app nodes".
#[derive(Clone, Default)]
pub struct Runtime {
    /// default, distro-24, v26.10.0
    pub id: String,
    pub version: String,
    /// "distribution" or "nodejs.org"
    pub source: String,
    /// installed: its node binary; available: empty
    pub path: String,
    /// installed: how many apps use it
    pub apps: usize,
    /// available from nodejs.org: its long-term-support name, if any
    pub lts: String,
    /// installed: apps without their own choice use this one
    pub default: bool,
}

/// "lamppost app nodes": (installed, available), newest version first.
pub fn parse_nodes(text: &str) -> (Vec<Runtime>, Vec<Runtime>) {
    let (mut installed, mut available) = (Vec::new(), Vec::new());
    let mut current: Option<(bool, Runtime)> = None;
    let finish = |current: Option<(bool, Runtime)>, installed: &mut Vec<Runtime>, available: &mut Vec<Runtime>| {
        if let Some((is_available, runtime)) = current
            && !runtime.id.is_empty()
        {
            if is_available { available.push(runtime) } else { installed.push(runtime) }
        }
    };
    for line in text.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            finish(current.take(), &mut installed, &mut available);
            current = Some((section.starts_with("available:"), Runtime::default()));
        } else if let (Some((_, runtime)), Some((key, value))) = (current.as_mut(), line.split_once('=')) {
            let value = value.trim().to_string();
            match key.trim() {
                "id" => runtime.id = value,
                "version" => runtime.version = value,
                "source" => runtime.source = value,
                "path" => runtime.path = value,
                "apps" => runtime.apps = value.parse().unwrap_or(0),
                "lts" => runtime.lts = value,
                "default" => runtime.default = value == "yes",
                _ => {}
            }
        }
    }
    finish(current, &mut installed, &mut available);
    let newest_first = |a: &Runtime, b: &Runtime| version_key(&b.version).cmp(&version_key(&a.version));
    installed.sort_by(newest_first);
    available.sort_by(newest_first);
    (installed, available)
}

fn version_key(version: &str) -> Vec<u32> {
    version.split('.').map(|part| part.parse().unwrap_or(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_output() {
        let text = "[distribution]\nid = distribution\nversion = 22.23.1\nsource = distribution\npath = /usr/bin/node\napps = 2\ndefault = yes\n\n\
                    [v26.10.0]\nid = v26.10.0\nversion = 26.10.0\nsource = nodejs.org\npath = /x/bin/node\napps = 0\n\n\
                    [available:distro-24]\nid = distro-24\nversion = 24.18.0\nsource = distribution\n\n\
                    [available:v24.21.0]\nid = v24.21.0\nversion = 24.21.0\nsource = nodejs.org\nlts = Krypton\n";
        let (installed, available) = parse_nodes(text);
        assert_eq!(installed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["v26.10.0", "distribution"]);
        assert_eq!(installed[1].apps, 2);
        assert!(installed[1].default && !installed[0].default);
        assert_eq!(available[0].id, "v24.21.0");
        assert_eq!(available[0].lts, "Krypton");
    }

    #[test]
    fn node_output() {
        let info = parse_node("[node]\npath = /usr/bin/node\nversion = 22.23.1\nnpm = /usr/bin/npm\nnpm_version = 10.9.8\nnext_port = 5174\n");
        assert_eq!(info.version, "22.23.1");
        assert_eq!(info.next_port, Some(5174));
        let none = parse_node("[node]\npath = \nversion = \nnext_port = 5173\n");
        assert!(none.version.is_empty());
    }
}
