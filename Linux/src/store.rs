//! What is kept between launches: small JSON files in ~/.local/share/search/,
//! named as the Mac app names its own.

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::PathBuf, time::SystemTime};

static PROFILE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The profile this Search is (`--profile NAME`, the Mac's Profiles): a folder of its own under
/// profiles/, so its own spaces, tabs, history, bookmarks, cookies and site data. Empty for
/// Personal, which stays where everything was before profiles.
pub fn profile() -> &'static str {
    PROFILE.get().map_or("", String::as_str)
}

pub fn set_profile(name: &str) {
    let name = profile_name(name);
    if !name.is_empty() {
        let _ = PROFILE.set(name);
    }
}

/// A name fit for a folder and a launcher's command line: no slashes, quotes, $, ` or %, no dot
/// first, no control characters; Personal is no profile.
pub fn profile_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"' | '\'' | '`' | '$' | '%')).take(40).collect();
    let name = name.trim().trim_start_matches('.').trim();
    if name.eq_ignore_ascii_case("personal") { String::new() } else { name.to_string() }
}

/// Another profile is another program to the desktop: its own window, icon in the Dock and instance.
pub fn app_id(base: &str) -> String {
    app_id_for(base, profile())
}

pub fn app_id_for(base: &str, profile: &str) -> String {
    match profile {
        "" => base.to_string(),
        name => format!("{base}.Profile_{}", name.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("_{b:02x}") }).collect::<String>()),
    }
}

fn place(base: PathBuf) -> PathBuf {
    let dir = match profile() {
        "" => base,
        name => base.join("profiles").join(name),
    };
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn dir() -> PathBuf {
    place(gtk::glib::user_data_dir().join("search"))
}

pub fn cache_dir() -> PathBuf {
    place(gtk::glib::user_cache_dir().join("search"))
}

/// A new profile's folder, so it is listed before it first runs.
pub fn make_profile(name: &str) {
    let _ = fs::create_dir_all(gtk::glib::user_data_dir().join("search").join("profiles").join(name));
}

/// The profile's own launcher, as Chrome makes one for each: so the desktop names its window
/// "Search – Work", gives it Search's icon, and can start it from the app grid. Written when the
/// profile runs; Personal has the one Search is installed with.
pub fn profile_launcher(exe: &std::path::Path, base: &str) {
    let name = profile();
    if name.is_empty() {
        return;
    }
    let id = app_id(base);
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Search – {name}\nComment=Search with the {name} profile's tabs, history and cookies\nExec=\"{}\" --profile \"{name}\" %U\nIcon={base}\nTerminal=false\nCategories=Network;WebBrowser;\nStartupNotify=true\nStartupWMClass={id}\n",
        exe.display()
    );
    let place = gtk::glib::user_data_dir().join("applications");
    let file = place.join(format!("{id}.desktop"));
    if fs::read_to_string(&file).ok().as_deref() != Some(entry.as_str()) {
        let _ = fs::create_dir_all(&place);
        let _ = fs::write(file, entry);
    }
}

/// The profiles there are besides Personal, by name.
pub fn profiles() -> Vec<String> {
    let Ok(all) = fs::read_dir(gtk::glib::user_data_dir().join("search").join("profiles")) else { return vec![] };
    let mut names: Vec<String> = all.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| profile_name(n) == *n && !n.is_empty()).collect();
    names.sort();
    names
}

/// Every profile, Personal ("") first: the order the one window goes through them (onewindow.rs).
pub fn all_profiles() -> Vec<String> {
    std::iter::once(String::new()).chain(profiles()).collect()
}

/// A profile's folder, Personal's the one everything was in before profiles.
pub fn profile_dir(name: &str) -> PathBuf {
    let root = gtk::glib::user_data_dir().join("search");
    if name.is_empty() { root } else { root.join("profiles").join(name) }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub fn read<T: DeserializeOwned + Default>(name: &str) -> T {
    let file = dir().join(name);
    let Ok(data) = fs::read(&file) else { return T::default() };
    serde_json::from_slice(&data).unwrap_or_else(|_| {
        // A file that is there but won't read is set aside, never overwritten:
        // that is how yesterday's tabs would really disappear. One that can't be
        // moved isn't written over for the rest of the run (the Mac's InstalledList).
        if fs::rename(&file, dir().join(format!("{name}.unreadable-{}", now()))).is_err() && file.exists() {
            eprintln!("search: {name} didn't read and couldn't be set aside; not written over");
            HELD.lock().unwrap_or_else(|e| e.into_inner()).push(file);
            return T::default();
        }
        // The newest copy Backups kept that does read, put back in its place (the Mac's Store.recover).
        backups::recover(&dir(), name, |data| serde_json::from_slice::<T>(data).is_ok()).and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    })
}

/// Files that didn't read and couldn't be set aside: never written over.
static HELD: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

pub fn write<T: Serialize>(name: &str, value: &T) {
    if HELD.lock().unwrap_or_else(|e| e.into_inner()).contains(&dir().join(name)) {
        return;
    }
    let Ok(data) = serde_json::to_vec(value) else { return };
    // Written beside and moved over, so a crash midway leaves the old file.
    let part = dir().join(format!("{name}.part"));
    backups::before(&dir(), name, data.len());
    if fs::write(&part, &data).is_ok() && fs::rename(part, dir().join(name)).is_ok() {
        backups::wrote(&dir(), name, &data);
    }
}

/// Copies of the files that hold the shape of somebody's browser, in Backups/ beside them (the
/// Mac's Backups): latest/NAME, what was last written; YYYY-MM-DD/NAME, the file before that day's
/// first write, the last 14 days; shrunk/STEM.MS.json, the file before it shrank under a quarter,
/// the last 30. Read back only when a file doesn't read (`read`); they hold tab addresses, so they
/// go when history is cleared (`wipe`). Never synced.
pub mod backups {
    use std::{fs, path::Path};

    const DAYS: usize = 14;
    const MOST: usize = 30;

    pub fn keeps(name: &str) -> bool {
        matches!(name, "spaces.json" | "session.json" | "windows.json")
    }

    fn stem(name: &str) -> &str {
        name.strip_suffix(".json").unwrap_or(name)
    }

    fn today() -> String {
        gtk::glib::DateTime::now_local().and_then(|d| d.format("%Y-%m-%d")).map(String::from).unwrap_or_default()
    }

    fn millis() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
    }

    fn day_folders(folder: &Path) -> Vec<String> {
        let mut days: Vec<String> = fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.len() == 10 && n.starts_with(|c: char| c.is_ascii_digit())).collect();
        days.sort();
        days
    }

    /// `name` in `dir` is about to be replaced by `size` bytes: the copies that calls for.
    pub fn before(dir: &Path, name: &str, size: usize) {
        before_on(dir, name, size, &today());
    }

    pub(super) fn before_on(dir: &Path, name: &str, size: usize, today: &str) {
        let file = dir.join(name);
        let Some(old) = fs::metadata(&file).ok().map(|m| m.len() as usize).filter(|_| keeps(name)) else { return };
        let folder = dir.join("Backups");
        let day = folder.join(today);
        if !day.join(name).exists() {
            let fresh = !day.exists();
            let _ = fs::create_dir_all(&day);
            let _ = fs::copy(&file, day.join(name));
            if fresh {
                let days = day_folders(&folder);
                for old in &days[..days.len().saturating_sub(DAYS)] {
                    let _ = fs::remove_dir_all(folder.join(old));
                }
            }
        }
        if old > 1024 && size * 4 < old {
            let shrunk = folder.join("shrunk");
            let _ = fs::create_dir_all(&shrunk);
            let _ = fs::copy(&file, shrunk.join(format!("{}.{}.json", stem(name), millis())));
            let mut all: Vec<_> = fs::read_dir(&shrunk).into_iter().flatten().flatten().map(|e| e.path()).collect();
            all.sort_by_key(|p| std::cmp::Reverse(stamp(p)));
            for old in all.iter().skip(MOST) {
                let _ = fs::remove_file(old);
            }
        }
    }

    /// `name` was just written with `data`: the same bytes in latest/.
    pub fn wrote(dir: &Path, name: &str, data: &[u8]) {
        if keeps(name) {
            let latest = dir.join("Backups").join("latest");
            let _ = fs::create_dir_all(&latest);
            let part = latest.join(format!("{name}.part"));
            if fs::write(&part, data).is_ok() {
                let _ = fs::rename(part, latest.join(name));
            }
        }
    }

    /// A shrunk copy's stamp (ms); a day's copy is that day's start, as it holds the file before it.
    fn stamp(copy: &Path) -> u128 {
        let name = copy.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if let Some(ms) = name.strip_suffix(".json").and_then(|n| n.rsplit_once('.')).and_then(|(_, ms)| ms.parse().ok()) {
            return ms;
        }
        let day = copy.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
        let parts: Vec<i32> = day.split('-').filter_map(|p| p.parse().ok()).collect();
        match parts[..] {
            [y, m, d] => gtk::glib::DateTime::from_local(y, m, d, 0, 0, 0.0).map_or(0, |t| t.to_unix().max(0) as u128 * 1000),
            _ => 0,
        }
    }

    /// Every kept copy of `name`, newest first: latest, then the shrunk and the days' by their time.
    fn copies(dir: &Path, name: &str) -> Vec<std::path::PathBuf> {
        let folder = dir.join("Backups");
        let prefix = format!("{}.", stem(name));
        let mut rest: Vec<_> = fs::read_dir(folder.join("shrunk")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix))).collect();
        rest.extend(day_folders(&folder).into_iter().map(|d| folder.join(d).join(name)).filter(|p| p.exists()));
        rest.sort_by_key(|p| std::cmp::Reverse(stamp(p)));
        std::iter::once(folder.join("latest").join(name)).filter(|p| p.exists()).chain(rest).collect()
    }

    /// A kept file that didn't read and was set aside: the newest copy that `reads`, put back in
    /// its place, and what it holds. None when there is none.
    pub fn recover(dir: &Path, name: &str, reads: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
        if !keeps(name) {
            return None;
        }
        let data = copies(dir, name).into_iter().filter_map(|c| fs::read(c).ok()).find(|d| reads(d))?;
        eprintln!("search: {name} didn't read; the last copy that does was put back");
        let part = dir.join(format!("{name}.part"));
        if fs::write(&part, &data).is_ok() {
            let _ = fs::rename(part, dir.join(name));
        }
        Some(data)
    }

    /// History cleared from `since` (seconds) on, or all of it: the days' copies from that day,
    /// latest/ and shrunk/, which may hold any time's tabs; with all of it, every copy and the files
    /// set aside for not reading.
    pub fn wipe(dir: &Path, since: Option<i64>) {
        let folder = dir.join("Backups");
        let Some(since) = since else {
            let _ = fs::remove_dir_all(&folder);
            for name in fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()) {
                if name.split_once(".unreadable-").is_some_and(|(was, _)| keeps(was)) {
                    let _ = fs::remove_file(dir.join(name));
                }
            }
            return;
        };
        let first = gtk::glib::DateTime::from_unix_local(since).and_then(|d| d.format("%Y-%m-%d")).map(String::from).unwrap_or_default();
        for day in day_folders(&folder).into_iter().filter(|d| *d >= first) {
            let _ = fs::remove_dir_all(folder.join(day));
        }
        for sub in ["latest", "shrunk"] {
            let _ = fs::remove_dir_all(folder.join(sub));
        }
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
    /// The folder a pinned tab is in, among the pinned rows (the Mac's PinFolders).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Where a pinned tab was when pinned (the Mac's PinDef.home): what it syncs as.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub home: String,
    /// The tab group a tab not pinned is in (groups.rs), by the group's id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// Renamed by hand: `title` is the name you gave it (the Mac's Entry.name).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
    /// Silenced by hand (the Mac's Entry.muted).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// A closed tab's own history, back, forward and where it was scrolled, for Reopen Closed Tab
    /// (the Mac's keepsake): in memory only, never written, as it can hold what was typed.
    #[serde(skip)]
    pub state: Option<webkit::WebViewSessionState>,
    /// Closed together with the others of the same number, to come back together; 0 alone.
    #[serde(skip)]
    pub batch: u32,
}

/// A tab group (the Mac's TabGroup): a named run of ordinary tabs in a space's row, its tabs
/// naming it by `id`. Kept with the row it is in, session.json's or a space's.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// A group saved without its folded state is an open one.
    #[serde(default)]
    pub collapsed: bool,
    /// Which of spaces::COLOURS washes it; 0 none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub colour: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Entry {
    pub fn home(&self) -> &str {
        if self.home.is_empty() { &self.url } else { &self.home }
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct Session {
    pub tabs: Vec<Entry>,
    pub active: i32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
}

/// A row as Start with a fresh window leaves it (the Mac's Session.fresh): its pins, the tabs in
/// its groups with the groups, and the tabs you named; none in front, so a new tab opens beside them.
pub fn fresh(row: Session) -> Session {
    let tabs: Vec<Entry> = row.tabs.into_iter().filter(|t| t.pin.is_some() || t.named || row.groups.iter().any(|g| g.id == t.group)).collect();
    let groups = row.groups.into_iter().filter(|g| tabs.iter().any(|t| t.group == g.id)).collect();
    Session { tabs, active: -1, groups }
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
    /// What sync knows it by, as the Mac's Bookmark.id: given when it first syncs (syncing.rs).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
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
    /// View › Show Toolbar off (the Mac's 93f71d90, as Arc's): the address and the page's buttons
    /// at the sidebar's top, the page the window's whole height. With the tabs down the side only.
    pub hide_toolbar: bool,
    /// The sidebar as icons only, the titles as tooltips (the Mac's SideIcons).
    pub tabs_icons: bool,
    /// A tab's memory in place of its title while the pointer rests on it (the Mac's Show Tab
    /// Memory on Hover).
    pub tab_memory: bool,
    /// Sites the ad blocker is off for.
    pub shield_paused: Vec<String>,
    pub width: i32,
    pub height: i32,
    /// Last time's tabs come back when Search opens.
    pub restore: bool,
    pub new_tab_next: bool,
    /// A local .md or .markdown file opens as a document to preview and edit (markdown.rs).
    pub local_markdown: bool,
    /// The ad blocker, everywhere it isn't paused.
    pub shield: bool,
    pub third_party_cookies: bool,
    pub javascript: bool,
    pub zoom: f64,
    pub offer_passwords: bool,
    /// Your own password (polkit) before a saved one is filled into a page (the Mac's Ask for Touch
    /// ID before filling); off at first.
    pub ask_before_filling: bool,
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
    /// Every light page drawn dark, as the Mac's Settings › Appearance does, but the sites in dusk_off.
    pub dusk_all: bool,
    pub dusk_off: Vec<String>,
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
    /// Folders of pinned tabs drawn folded in the sidebar.
    pub folded_folders: Vec<String>,
    /// Answers kept for a site's questions (permissions.rs): ("https://site camera", allowed).
    pub site_choices: Vec<(String, bool)>,
    /// Coding agents may connect to agent.sock (agent.rs), each asking you first.
    pub agents: bool,
    /// The new tab's solid colour (#RRGGBB), picture (kept in Theme/), and how far either, or a
    /// gradient, is from the plain ground, 0 to 1 (the Mac's HomeTuning).
    pub home_solid: String,
    pub home_picture: String,
    pub home_intensity: f64,
    /// Your own details, offered under a form's boxes (passwords.rs); empty, never offered.
    pub me_card: MeCard,
    /// Other addresses of yours, offered beside your card (the Mac's SavedAddress).
    pub addresses: Vec<MeCard>,
    pub proxy: Proxy,
    /// Payment cards kept in the keyring and offered under a card box (cards.rs); off at first.
    pub cards: bool,
    /// A peek stays with the tab it came from, hidden behind others (extras.rs); off, another tab puts it away.
    pub peek_stays: bool,
    /// Ctrl+W closes a grouped tab on the first press, where it puts its page away first (groups.rs).
    pub close_grouped_tabs: bool,
    /// A video being watched floats out when you leave its tab (float.rs).
    pub floats_on_leave: bool,
    /// Sites whose videos never float out by themselves (the Mac's Grounded).
    pub grounded: Vec<String>,
    /// Sites whose windows open with no click just before (the Mac's BlockedPopups, Always Allow).
    pub popups_allowed: Vec<String>,
    /// Sync through this folder (syncing.rs); empty, off.
    pub sync_folder: String,
    /// Past the last space the first, before the first the last (the Mac's Wrap spaces at the ends).
    pub wrap_spaces: bool,
    /// The field shows the site alone at rest, a link before it copying the whole address (the
    /// Mac's Show only the site in the address bar).
    pub site_only_address: bool,
    /// Each page of a split has a row of its own: back, forward, reload, its site and close.
    pub pane_toolbars: bool,
    /// A GitHub pull request's state beside its tab's title (pull_request.rs).
    pub pull_request_status: bool,
    /// Pages at 120 Hz (the Mac's FastPages): "never", "on-power" or "always" (framerate.rs).
    pub fast_pages: String,
    /// The address field from any app, on a key the desktop gives (hotkey.rs, the Mac's Launcher).
    pub launcher: bool,
}

/// Settings › Privacy › Proxy (proxy.rs): mode "" (the desktop's own), "http" or "socks5". Its
/// password is in the keyring, never here.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Proxy {
    pub mode: String,
    pub host: String,
    pub port: String,
    pub user: String,
}

/// What Contacts' "My Card" gives the Mac app, kept here as you write it.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct MeCard {
    pub name: String,
    pub organization: String,
    pub email: String,
    pub tel: String,
    pub street: String,
    pub city: String,
    pub region: String,
    pub postal: String,
    pub country: String,
}

impl MeCard {
    /// "1 Main St, Springfield": what a list says of an address.
    pub fn one_line(&self) -> String {
        [self.street.lines().next().unwrap_or(""), self.city.as_str()].into_iter().map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
    }

    /// Everything for a form, by kind as autocomplete names it.
    pub fn fields(&self) -> serde_json::Map<String, serde_json::Value> {
        let name = self.name.trim();
        let (given, family) = name.rsplit_once(' ').map_or((name, ""), |(g, f)| (g.trim(), f.trim()));
        let lines: Vec<&str> = self.street.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        // The number without its country's code, for a box that asks for it so.
        let national = self.tel.trim().strip_prefix('+').and_then(|t| t.split_once([' ', '-', '.'])).map_or(self.tel.trim(), |(_, rest)| rest.trim());
        let line2 = lines.get(1..).map(|l| l.join(", ")).unwrap_or_default();
        [
            ("name", name), ("given-name", given), ("family-name", family), ("organization", self.organization.trim()),
            ("email", self.email.trim()), ("tel", self.tel.trim()), ("tel-national", national),
            ("street-address", lines.join("\n").as_str()), ("address-line1", lines.first().copied().unwrap_or("")), ("address-line2", line2.as_str()),
            ("address-level2", self.city.trim()), ("address-level1", self.region.trim()), ("postal-code", self.postal.trim()),
            ("country", self.country.trim()), ("country-name", self.country.trim()),
        ]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.to_string(), v.into()))
        .collect()
    }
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
            hide_toolbar: false,
            tabs_icons: false,
            tab_memory: false,
            shield_paused: vec![],
            width: 1200,
            height: 800,
            restore: true,
            new_tab_next: false,
            local_markdown: false,
            shield: true,
            third_party_cookies: false,
            javascript: true,
            zoom: 1.0,
            offer_passwords: true,
            ask_before_filling: false,
            download_dir: String::new(),
            autoplay: "no-sound".into(),
            filter_lists: vec![],
            keywords: vec![],
            dusk: vec![],
            dusk_all: false,
            dusk_off: vec![],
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
            folded_folders: vec![],
            site_choices: vec![],
            agents: false,
            home_solid: "#E8DFD0".into(),
            home_picture: String::new(),
            home_intensity: 1.0,
            me_card: MeCard::default(),
            addresses: vec![],
            proxy: Proxy::default(),
            cards: false,
            peek_stays: false,
            close_grouped_tabs: false,
            floats_on_leave: true,
            grounded: vec![],
            popups_allowed: vec![],
            sync_folder: String::new(),
            wrap_spaces: false,
            site_only_address: false,
            pane_toolbars: false,
            pull_request_status: false,
            fast_pages: "never".into(),
            launcher: false,
        }
    }
}

/// spaces.json: named sets of tabs. The one in use is in session.json.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Space {
    /// What sync calls it (syncing.rs), given at its first pass.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub tabs: Vec<Entry>,
    #[serde(default)]
    pub active: i32,
    /// Its tab groups, while it isn't the space in use.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    /// Which of spaces::COLOURS washes its window; 0 none.
    #[serde(default)]
    pub colour: usize,
    /// Sites whose links open in this space (spaces.rs), "notion.so".
    #[serde(default)]
    pub sites: Vec<String>,
    /// Two or three of spaces::COLOURS washing it top to bottom in the colour's place (the Mac's
    /// SpaceGradient); empty for the colour alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gradient: Vec<usize>,
    /// Its stops as any colours, "#rrggbb", in `gradient`'s place when there are two or three.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gradient_colours: Vec<String>,
    /// The way the gradient runs, in degrees as CSS has them (0 up, 90 right); None the Mac's 135.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gradient_angle: Option<u16>,
    /// A faint, still grain over the gradient.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grain: bool,
    /// Signed out of the other spaces, with cookies, site data and a history of its own (the
    /// Mac's sharesSignIns false; spaces.rs); a space from before is signed in with the others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_sign_ins: bool,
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
    // A name and password written into the address are never kept (the Mac's History).
    let url = crate::address::without_credentials(url);
    let url = url.as_str();
    let (count, known) = history.iter().position(|v| v.url == url).map_or((0, String::new()), |i| {
        let was = history.remove(i);
        (was.count, was.title)
    });
    // A page with no title yet keeps the one it had; retitle gives it the new one when it comes.
    let title = if title.is_empty() { known } else { title.into() };
    history.insert(0, Visit { url: url.into(), title, count: count + 1, last: now() });
    history.truncate(5000);
}

/// A page's title come after its visit was kept (the Mac's History.retitle): the visit takes it,
/// its count and time as they were. Whether it changed.
pub fn retitle(history: &mut [Visit], url: &str, title: &str) -> bool {
    let url = crate::address::without_credentials(url);
    match history.iter_mut().find(|v| v.url == url) {
        Some(v) if !title.is_empty() && v.title != title => {
            v.title = title.into();
            true
        }
        _ => false,
    }
}

/// Another browser's visits in with ours, newest first: a page both have is one, visited as often as
/// both say. How many pages are new.
pub fn merge_history(history: &mut Vec<Visit>, visits: Vec<Visit>) -> usize {
    let before = history.len();
    for v in visits {
        match history.iter_mut().find(|h| h.url == v.url) {
            Some(h) => {
                h.count += v.count;
                h.last = h.last.max(v.last);
                if h.title.is_empty() {
                    h.title = v.title;
                }
            }
            None => history.push(v),
        }
    }
    let added = history.len() - before;
    history.sort_by_key(|v| std::cmp::Reverse(v.last));
    history.truncate(5000);
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_merges() {
        let v = |url: &str, title: &str, count, last| Visit { url: url.into(), title: title.into(), count, last };
        let mut ours = vec![v("https://a/", "", 2, 50), v("https://b/", "B", 1, 10)];
        assert_eq!(merge_history(&mut ours, vec![v("https://a/", "A", 3, 20), v("https://c/", "C", 1, 30)]), 1);
        let got: Vec<_> = ours.iter().map(|h| (h.url.as_str(), h.title.as_str(), h.count, h.last)).collect();
        assert_eq!(got, [("https://a/", "A", 5, 50), ("https://c/", "C", 1, 30), ("https://b/", "B", 1, 10)]);
    }

    #[test]
    fn title_after_visit() {
        // Kept before the page had a title; the title comes, the visit takes it and is still one visit.
        let mut history = Vec::new();
        visit(&mut history, "https://a/", "");
        assert!(retitle(&mut history, "https://a/", "A page"));
        assert_eq!((history[0].title.as_str(), history[0].count), ("A page", 1));
        assert!(!retitle(&mut history, "https://a/", "A page"));
        assert!(!retitle(&mut history, "https://a/", ""));
        assert!(!retitle(&mut history, "https://b/", "B"));
        assert_eq!(history.len(), 1);
        // Visited again before its title came: it keeps the one it had.
        visit(&mut history, "https://a/", "");
        assert_eq!((history[0].title.as_str(), history[0].count), ("A page", 2));
    }

    #[test]
    fn fresh_keeps_pins_groups_and_names() {
        let e = |url: &str, pin: bool, named: bool, group: &str| Entry { url: url.into(), pin: pin.then(|| "P".into()), named, group: group.into(), ..Entry::default() };
        let g = |id: &str| Group { id: id.into(), name: id.into(), ..Group::default() };
        let row = Session { tabs: vec![e("https://pin/", true, false, ""), e("https://plain/", false, false, ""), e("https://named/", false, true, ""), e("https://grouped/", false, false, "g1"), e("https://lost/", false, false, "gone")], active: 1, groups: vec![g("g1"), g("g2")] };
        let left = fresh(row);
        assert_eq!(left.tabs.iter().map(|t| t.url.as_str()).collect::<Vec<_>>(), ["https://pin/", "https://named/", "https://grouped/"]);
        assert_eq!(left.groups, [g("g1")]);
        assert_eq!(left.active, -1);
        // Named and muted are written only when on, and read back.
        let json = serde_json::to_string(&Entry { named: true, muted: true, ..e("https://a/", false, false, "") }).unwrap();
        let back: Entry = serde_json::from_str(&json).unwrap();
        assert!(back.named && back.muted && back.state.is_none());
        assert!(!serde_json::to_string(&e("https://a/", false, false, "")).unwrap().contains("named"));
    }

    #[test]
    fn backups_bring_back_the_last_copy_that_reads() {
        let dir = std::env::temp_dir().join(format!("search-backups-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let big = format!("{{\"tabs\":[{}],\"active\":0}}", vec!["{\"url\":\"https://a/\",\"title\":\"A\"}"; 40].join(","));
        let write = |data: &str, day: &str| {
            backups::before_on(&dir, "session.json", data.len(), day);
            fs::write(dir.join("session.json"), data).unwrap();
            backups::wrote(&dir, "session.json", data.as_bytes());
        };
        write(&big, "2026-01-01");
        write(&big, "2026-01-02");
        // Replaced by something far smaller: the big one is kept in shrunk/ too.
        write("{\"tabs\":[],\"active\":0}", "2026-01-02");
        assert!(dir.join("Backups/2026-01-02/session.json").exists());
        assert_eq!(fs::read_dir(dir.join("Backups/shrunk")).unwrap().count(), 1);
        // latest/ is what was written last; if it doesn't read, the newest that does comes back.
        fs::write(dir.join("Backups/latest/session.json"), "{broken").unwrap();
        let reads = |d: &[u8]| serde_json::from_slice::<Session>(d).is_ok();
        let back = backups::recover(&dir, "session.json", reads).unwrap();
        assert_eq!(serde_json::from_slice::<Session>(&back).unwrap().tabs.len(), 40);
        assert_eq!(fs::read(dir.join("session.json")).unwrap(), back);
        // Only the files that hold the browser's shape are kept.
        assert!(backups::recover(&dir, "history.json", reads).is_none());
        backups::before_on(&dir, "history.json", 1, "2026-01-03");
        assert!(!dir.join("Backups/2026-01-03").exists());
        // Fifteen days of copies keep the last fourteen.
        for d in 3..=17 {
            write(&big, &format!("2026-01-{d:02}"));
        }
        assert!(!dir.join("Backups/2026-01-03").exists() && dir.join("Backups/2026-01-04").exists());
        backups::wipe(&dir, None);
        assert!(!dir.join("Backups").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_names_and_ids() {
        assert_eq!(profile_name("  Work "), "Work");
        assert_eq!(profile_name("../etc"), "etc");
        assert_eq!(profile_name("a/b\\c"), "abc");
        assert_eq!(profile_name("Personal"), "");
        assert_eq!(profile_name("."), "");
        assert_eq!(profile_name("a\"b$c`d%e'f"), "abcdef");
        assert_eq!(app_id_for("app.x", ""), "app.x");
        assert_eq!(app_id_for("app.x", "Work 2"), "app.x.Profile_Work_202");
        assert_eq!(app_id_for("app.x", "家"), "app.x.Profile__e5_ae_b6");
    }
}
