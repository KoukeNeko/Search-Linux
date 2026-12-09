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
    /// When the tab was last looked at (seconds), so time left alone goes on counting while Search is quit.
    #[serde(default)]
    pub touched: u64,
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
    /// The folder it is in, "Work / Docs" when nested; empty at the top.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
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
    /// The address for the engine "custom", with %s where the words go.
    pub custom_engine: String,
    pub tabs_on_top: bool,
    pub folded: bool,
    /// Sites the ad blocker is off for.
    pub shield_paused: Vec<String>,
    pub width: i32,
    pub height: i32,
    /// Last time's tabs come back when Search opens.
    pub restore: bool,
    pub new_tab_next: bool,
    /// The ad blocker, everywhere it isn't paused.
    pub shield: bool,
    pub third_party_cookies: bool,
    pub javascript: bool,
    pub zoom: f64,
    pub offer_passwords: bool,
    /// Empty for the Downloads folder.
    pub download_dir: String,
    /// allow, no-sound or never: video and sound starting by themselves.
    pub autoplay: String,
    /// AdBlock-syntax lists' addresses, added to the block list.
    pub filter_lists: Vec<String>,
    /// A word before the search words, and where it sends them: (yt, https://…%s).
    pub keywords: Vec<(String, String)>,
    /// Sites drawn dark by Search.
    pub dusk: Vec<String>,
    /// Minutes before a tab not looked at sleeps; 0 never.
    pub sleep_after: u32,
    /// Where mailto: links go: empty for the desktop's mail program.
    pub webmail: String,
    pub bookmarks_bar: bool,
    /// The search engine's suggestions under the field: what you type goes to it, so off at first.
    pub suggest: bool,
    /// Typing "settings", "history" and the like runs that command.
    pub commands: bool,
    /// A click of the middle button on a page scrolls it towards the pointer, as on Windows.
    pub autoscroll: bool,
    /// On a page: J, K, D, V, / and Space as the Mac's single-key navigation.
    pub single_keys: bool,
    /// Telling when a Wi-Fi network wants you to sign in first.
    pub captive_portal: bool,
    /// Hours before a tab left alone closes, kept in the archive; 0 never.
    pub close_after: u32,
    /// The new tab's background: empty, or a gradient's name (home.rs).
    pub home_theme: String,
    /// Global Privacy Control: pages read navigator.globalPrivacyControl as true.
    pub privacy_signal: bool,
    /// Keys you chose for a command: (action, keys), "" for none.
    pub shortcuts: Vec<(String, String)>,
}

/// archive.json: tabs Search closed by itself, for 30 days.
#[derive(Serialize, Deserialize, Clone)]
pub struct Archived {
    pub url: String,
    pub title: String,
    pub closed: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            engine: "google".into(),
            custom_engine: String::new(),
            tabs_on_top: false,
            folded: false,
            shield_paused: vec![],
            width: 1200,
            height: 800,
            restore: true,
            new_tab_next: false,
            shield: true,
            third_party_cookies: false,
            javascript: true,
            zoom: 1.0,
            offer_passwords: true,
            download_dir: String::new(),
            autoplay: "no-sound".into(),
            filter_lists: vec![],
            keywords: vec![],
            dusk: vec![],
            sleep_after: 60,
            webmail: String::new(),
            bookmarks_bar: false,
            suggest: false,
            commands: true,
            autoscroll: false,
            single_keys: false,
            captive_portal: false,
            close_after: 0,
            home_theme: String::new(),
            privacy_signal: true,
            shortcuts: vec![],
        }
    }
}

/// spaces.json: named sets of tabs. The one in use is in session.json.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Space {
    pub name: String,
    #[serde(default)]
    pub tabs: Vec<Entry>,
    #[serde(default)]
    pub active: i32,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Spaces {
    pub current: usize,
    pub list: Vec<Space>,
}

impl Default for Spaces {
    fn default() -> Self {
        Spaces { current: 0, list: vec![Space { name: "Personal".into(), ..Space::default() }] }
    }
}

/// Counts the visit, the newest first, and keeps the file small.
pub fn visit(history: &mut Vec<Visit>, url: &str, title: &str) {
    let count = history.iter().position(|v| v.url == url).map_or(0, |i| history.remove(i).count);
    history.insert(0, Visit { url: url.into(), title: title.into(), count: count + 1, last: now() });
    history.truncate(5000);
}
