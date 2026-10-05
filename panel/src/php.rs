//! More PHP versions next to the distribution's, as "lamppost php list --ini"
//! reports them. Adding, removing and choosing is left to "lamppost php".
use crate::ini::Ini;

#[derive(Clone, Default)]
pub struct Version {
    pub version: String,
    pub running: bool,
    /// php.net no longer fixes security problems in it
    pub eol: bool,
    /// folders of htdocs set to it
    pub folders: Vec<String>,
}

#[derive(Clone, Default)]
pub struct Info {
    /// the distribution's PHP, "8.4"
    pub distribution: String,
    /// "distribution" or an added version
    pub default: String,
    /// the package source more versions come from; empty: not on this system
    pub source: String,
    pub source_added: bool,
    pub installed: Vec<Version>,
    /// (version, past its end of life)
    pub available: Vec<(String, bool)>,
    /// folders set back to the distribution's PHP while another is the default
    pub distribution_folders: Vec<String>,
    /// the folders of htdocs a version can be chosen for
    pub htdocs: Vec<String>,
}

impl Info {
    /// What a folder is set to: None follows the default.
    pub fn choice(&self, folder: &str) -> Option<&str> {
        if self.distribution_folders.iter().any(|f| f == folder) {
            return Some("distribution");
        }
        self.installed.iter().find(|v| v.folders.iter().any(|f| f == folder)).map(|v| v.version.as_str())
    }

    /// "8.4" for "distribution", the version itself otherwise.
    pub fn number<'a>(&'a self, version: &'a str) -> &'a str {
        if version == "distribution" { &self.distribution } else { version }
    }

    /// Every folder with a choice or in htdocs, sorted.
    pub fn folders(&self) -> Vec<String> {
        let mut all = self.htdocs.clone();
        all.extend(self.distribution_folders.iter().cloned());
        all.extend(self.installed.iter().flat_map(|v| v.folders.iter().cloned()));
        all.sort();
        all.dedup();
        all
    }
}

fn words(text: &str, separator: char) -> Vec<String> {
    text.split(separator).map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

pub fn parse(text: &str) -> Info {
    let ini = Ini::parse(text);
    let get = |key: &str| ini.get("php", key).unwrap_or("").to_string();
    let eol = words(&get("available_eol"), ' ');
    Info {
        distribution: get("distribution"),
        default: get("default"),
        source: get("source"),
        source_added: ini.get_bool("php", "source_added", false),
        installed: words(&get("installed"), ' ')
            .into_iter()
            .map(|version| {
                let section = format!("version:{version}");
                Version {
                    running: ini.get_bool(&section, "running", false),
                    eol: ini.get_bool(&section, "eol", false),
                    folders: words(ini.get(&section, "folders").unwrap_or(""), ','),
                    version,
                }
            })
            .collect(),
        available: words(&get("available"), ' ')
            .into_iter()
            .map(|version| {
                let past = eol.contains(&version);
                (version, past)
            })
            .collect(),
        distribution_folders: words(&get("distribution_folders"), ','),
        htdocs: words(&get("htdocs"), ' '),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_output() {
        let info = parse(
            "[php]\ndistribution = 8.4\ndefault = 8.3\nsource = Remi's RPM repository (rpms.remirepo.net)\n\
             source_added = yes\ninstalled = 7.4 8.3\navailable = 8.0 8.5\navailable_eol = 8.0\n\
             distribution_folders = shop\nhtdocs = blog legacy shop\n\n\
             [version:7.4]\nversion = 7.4\nrunning = yes\neol = yes\nfolders = legacy,old/site\n\n\
             [version:8.3]\nversion = 8.3\nrunning = no\neol = no\nfolders = \n\n[folders]\nlegacy = 7.4\n",
        );
        assert_eq!(info.distribution, "8.4");
        assert!(info.source_added);
        assert_eq!(info.installed.len(), 2);
        assert!(info.installed[0].eol && info.installed[0].running);
        assert_eq!(info.available, [("8.0".to_string(), true), ("8.5".to_string(), false)]);
        assert_eq!(info.choice("legacy"), Some("7.4"));
        assert_eq!(info.choice("shop"), Some("distribution"));
        assert_eq!(info.choice("blog"), None);
        assert_eq!(info.number("distribution"), "8.4");
        assert_eq!(info.folders(), ["blog", "legacy", "old/site", "shop"]);
    }
}
