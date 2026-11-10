//! INI files the way Python's configparser read them for LAMPPost (no
//! interpolation): "[Section]", "key = value" or "key: value", keys in any
//! case, "#" and ";" comment lines, indented lines continue a value.
//! Sections keep the order of the file (the FTP users do).

pub struct Ini {
    sections: Vec<(String, Vec<(String, String)>)>,
}

impl Ini {
    /// None when the file cannot be read.
    pub fn load(path: &std::path::Path) -> Option<Ini> {
        let bytes = std::fs::read(path).ok()?;
        Some(Ini::parse(&String::from_utf8_lossy(&bytes)))
    }

    pub fn parse(text: &str) -> Ini {
        let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
        let mut current: Option<usize> = None;
        let mut last_key: Option<usize> = None;
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() {
                last_key = None;
                continue;
            }
            if line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            // an indented line continues the value above it
            if raw.starts_with([' ', '\t'])
                && let (Some(section), Some(index)) = (current, last_key)
            {
                let value = &mut sections[section].1[index].1;
                value.push('\n');
                value.push_str(line);
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                // a section that appears twice goes on where it was
                current = Some(match sections.iter().position(|(n, _)| n == name) {
                    Some(at) => at,
                    None => {
                        sections.push((name.to_string(), Vec::new()));
                        sections.len() - 1
                    }
                });
                last_key = None;
                continue;
            }
            let split = match (line.find('='), line.find(':')) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let (Some(at), Some(section)) = (split, current) else { continue };
            let keys = &mut sections[section].1;
            let key = line[..at].trim().to_lowercase();
            let value = line[at + 1..].trim().to_string();
            last_key = Some(match keys.iter().position(|(k, _)| *k == key) {
                Some(index) => {
                    keys[index].1 = value;
                    index
                }
                None => {
                    keys.push((key, value));
                    keys.len() - 1
                }
            });
        }
        Ini { sections }
    }

    /// The section names, in the order of the file.
    pub fn sections(&self) -> impl Iterator<Item = &str> {
        self.sections.iter().map(|(name, _)| name.as_str())
    }

    pub fn has_section(&self, section: &str) -> bool {
        self.sections.iter().any(|(name, _)| name == section)
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        let key = key.to_lowercase();
        let (_, keys) = self.sections.iter().find(|(name, _)| name == section)?;
        keys.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configparser_rules() {
        let ini = Ini::parse(
            "# comment\n[server]\nPort = 2121\nbanner: Hello = you\n\n[user:ada]\npassword = a;b # not a comment\n\
             permissions = elr\n  more\n[server]\naddress = ::1\n",
        );
        assert_eq!(ini.get("server", "port"), Some("2121"));
        assert_eq!(ini.get("server", "banner"), Some("Hello = you"));
        assert_eq!(ini.get("server", "address"), Some("::1"));
        assert_eq!(ini.get("user:ada", "password"), Some("a;b # not a comment"));
        assert_eq!(ini.get("user:ada", "permissions"), Some("elr\nmore"));
        assert_eq!(ini.get("Server", "port"), None);
        assert_eq!(ini.sections().collect::<Vec<_>>(), ["server", "user:ada"]);
    }
}
