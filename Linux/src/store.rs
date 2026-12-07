//! What is kept between launches: small JSON files in ~/.local/share/search/,
//! named as the Mac app names its own.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf, time::SystemTime};

pub fn dir() -> PathBuf {
    let dir = gtk::glib::user_data_dir().join("search");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn read<T: DeserializeOwned + Default>(name: &str) -> T {
    let file = dir().join(name);
    let Ok(data) = fs::read(&file) else { return T::default() };
    serde_json::from_slice(&data).unwrap_or_else(|_| {
        // A file that is there but won't read is set aside, never overwritten:
        // that is how yesterday's tabs would really disappear.
        let _ = fs::rename(&file, dir().join(format!("{name}.unreadable-{}", now())));
        T::default()
    })
}

pub fn write<T: Serialize>(name: &str, value: &T) {
    let Ok(data) = serde_json::to_vec(value) else { return };
    // Written beside and moved over, so a crash midway leaves the old file.
    let part = dir().join(format!("{name}.part"));
    if fs::write(&part, data).is_ok() {
        let _ = fs::rename(part, dir().join(name));
    }
}

/// session.json: what was open last time.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Entry {
    pub url: String,
    pub title: String,
    /// A pinned tab's letter, as the Mac app writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Session {
    pub tabs: Vec<Entry>,
    pub active: i32,
}

/// history.json
#[derive(Serialize, Deserialize, Clone)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub count: u32,
    pub last: u64,
}

/// bookmarks.json
#[derive(Serialize, Deserialize, Clone)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

/// hidden.json: what was hidden on each site, by its selector.
#[derive(Serialize, Deserialize, Clone)]
pub struct Veil {
    pub selector: String,
    pub label: String,
    pub date: u64,
}
pub type Hidden = BTreeMap<String, Vec<Veil>>;

/// downloads.json
#[derive(Serialize, Deserialize, Clone)]
pub struct Keep {
    pub name: String,
    pub path: String,
    pub url: String,
    pub date: u64,
}

/// settings.json (the Mac app keeps these in its preferences).
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub engine: String,
    pub tabs_on_top: bool,
    pub folded: bool,
    /// Sites the ad blocker is off for.
    pub shield_paused: Vec<String>,
    pub width: i32,
    pub height: i32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { engine: "google".into(), tabs_on_top: false, folded: false, shield_paused: vec![], width: 1200, height: 800 }
    }
}

/// Counts the visit, the newest first, and keeps the file small.
pub fn visit(history: &mut Vec<Visit>, url: &str, title: &str) {
    let count = history.iter().position(|v| v.url == url).map_or(0, |i| history.remove(i).count);
    history.insert(0, Visit { url: url.into(), title: title.into(), count: count + 1, last: now() });
    history.truncate(5000);
}
