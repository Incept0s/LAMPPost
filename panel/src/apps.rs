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
        path: get("path"),
        version: get("version"),
        npm_version: get("npm_version"),
        install: get("install"),
        next_port: get("next_port").parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_output() {
        let info = parse_node("[node]\npath = /usr/bin/node\nversion = 22.23.1\nnpm = /usr/bin/npm\nnpm_version = 10.9.8\nnext_port = 5174\n");
        assert_eq!(info.version, "22.23.1");
        assert_eq!(info.next_port, Some(5174));
        let none = parse_node("[node]\npath = \nversion = \nnext_port = 5173\n");
        assert!(none.version.is_empty());
    }
}
