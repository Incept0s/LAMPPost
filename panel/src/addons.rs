//! The optional addons, lamppost-db and lamppost-node. Each one is a folder
//! in /opt/lamppost/addons/ with an addon.ini; the panel shows its tab only
//! when that file is there and speaks the same addon API as this panel.
use crate::ini::Ini;
use crate::settings::path;

/// The addon API this panel understands
pub const API: &str = "1";

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Addon {
    Missing,
    Ready,
    /// installed, but from a release that speaks another API
    WrongApi { name: String, api: String },
}

pub fn state(addon: &str) -> Addon {
    let file = path(&format!("addons/{addon}/addon.ini"));
    if !file.exists() {
        return Addon::Missing;
    }
    let ini = Ini::load(&file);
    let api = ini.get("addon", "api").unwrap_or("").to_string();
    if api == API {
        Addon::Ready
    } else {
        let name = ini.get("addon", "name").unwrap_or(addon).to_string();
        Addon::WrongApi { name, api }
    }
}

impl Addon {
    /// One line for the panel when the addon cannot be used.
    pub fn notice(&self) -> Option<String> {
        match self {
            Addon::WrongApi { name, api } => Some(format!(
                "{name} uses addon API {}, this panel supports API {API}. Update LAMPPost and {name} to the same release.",
                if api.is_empty() { "unknown" } else { api }
            )),
            _ => None,
        }
    }
}
