//! Sync through a folder (the Mac's Sync and SyncMerge): Search writes small files into a folder
//! you choose, in Dropbox, Nextcloud, Syncthing or on a shared disk, and whatever carries that
//! folder between computers does the rest. No account, no server.
//!
//! In the folder, "Search Sync/linux-profile-<profile>/<device>.json": one file per computer,
//! written only by that one, the whole merged view as it last had it, item by item with a stamp
//! and the device that set it, a deletion kept as an entry with no value. A pass stamps what
//! changed here since the last pass (its base), merges every computer's file, the latest stamp
//! winning, then the device, then a deletion, then the larger text, the same answer everywhere,
//! applies what changed and writes this computer's file if it changed. The Mac's format and
//! rules, in a scope of its own: the Mac's items are another model's.
//!
//! What syncs: the settings in SETTINGS and the bookmarks. Never history, passwords, cookies,
//! open tabs, extensions, the downloads folder or window sizes.
//! shortcut: no pins, spaces or pin folders yet; they are kept per space here, the Mac's per profile.

use crate::{store, Browser};
use gtk::{gio, glib, prelude::*};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{cell::Cell, cell::RefCell, collections::BTreeMap, path::PathBuf, rc::Rc};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Entry {
    /// The item's JSON; None for one deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v: Option<String>,
    /// When it was set, seconds since 1970, or later (see stamp).
    pub t: f64,
    /// The device that set it.
    pub d: String,
}

pub type Map = BTreeMap<String, Entry>;

/// One computer's file in one scope's folder.
#[derive(Serialize, Deserialize)]
struct File {
    format: u32,
    device: String,
    #[serde(default)]
    name: Option<String>,
    scope: String,
    written: f64,
    items: Map,
}

/// What this computer last agreed on, and in which folder.
#[derive(Serialize, Deserialize, Default)]
struct Base {
    folder: String,
    items: Option<Map>,
}

const FORMAT: u32 = 1;
/// How long a deletion is remembered.
const TOMBSTONE_LIFE: f64 = 365.0 * 24.0 * 3600.0;
/// Every bookmark gone at once is a file that didn't read far likelier than a choice: not deleted everywhere.
const WHOLE_KINDS: [&str; 1] = ["bm:"];
const WHOLE_KIND_FLOOR: usize = 5;

/// The settings that follow you: how Search looks and behaves, not what belongs to this computer.
const SETTINGS: [&str; 16] = [
    "engine", "custom_engine", "suggest", "commands", "keywords", "new_tab_next", "close_after", "sleep_after",
    "shield", "privacy_signal", "bookmarks_bar", "autoscroll", "single_keys", "dusk_all", "home_theme", "webmail",
];

/// Whether `a` beats `b` for the same item: total, so every computer agrees.
fn wins(a: &Entry, b: &Entry) -> bool {
    if a.t != b.t {
        return a.t > b.t;
    }
    if a.d != b.d {
        return a.d > b.d;
    }
    match (&a.v, &b.v) {
        (None, None) => false,
        (None, _) => true,
        (_, None) => false,
        (Some(x), Some(y)) => x > y,
    }
}

fn merge(maps: &[&Map]) -> Map {
    let mut out = Map::new();
    for map in maps {
        for (key, entry) in map.iter() {
            if out.get(key).is_none_or(|held| wins(entry, held)) {
                out.insert(key.clone(), entry.clone());
            }
        }
    }
    out
}

/// Only these are this build's to find missing and delete; anything else is carried along.
fn understood(key: &str) -> bool {
    key.starts_with("bm:") || key.strip_prefix("set:").is_some_and(|k| SETTINGS.contains(&k))
}

/// The items as they are here now, over what was last agreed. Joining a folder others use
/// stamps 0, so theirs win where both have an item and nothing only here is lost.
fn stamp(current: &BTreeMap<String, String>, base: &Map, device: &str, now: f64, joining: bool) -> Map {
    let clock = if joining { 0.0 } else { now.max(base.values().map(|e| e.t).fold(0.0, f64::max) + 0.001) };
    let mut out = base.clone();
    for (key, value) in current {
        if base.get(key).and_then(|e| e.v.as_ref()) != Some(value) {
            out.insert(key.clone(), Entry { v: Some(value.clone()), t: clock, d: device.into() });
        }
    }
    let lost: Vec<&str> = WHOLE_KINDS
        .into_iter()
        .filter(|kind| !current.keys().any(|k| k.starts_with(kind)) && base.iter().filter(|(k, e)| k.starts_with(kind) && e.v.is_some()).count() >= WHOLE_KIND_FLOOR)
        .collect();
    for (key, entry) in base {
        if entry.v.is_some() && !current.contains_key(key) && understood(key) && !lost.iter().any(|kind| key.starts_with(kind)) {
            out.insert(key.clone(), Entry { v: None, t: clock, d: device.into() });
        }
    }
    out
}

/// One pass: what comes back is the new base, this computer's file, and its live items.
fn pass(current: &BTreeMap<String, String>, base: Option<&Map>, theirs: &[Map], device: &str, now: f64) -> Map {
    let mine = stamp(current, base.unwrap_or(&Map::new()), device, now, base.is_none() && !theirs.is_empty());
    let mut all = vec![&mine];
    all.extend(theirs);
    merge(&all).into_iter().filter(|(_, e)| e.v.is_some() || e.t >= now - TOMBSTONE_LIFE).collect()
}

fn live(map: &Map) -> BTreeMap<String, String> {
    map.iter().filter_map(|(k, e)| Some((k.clone(), e.v.clone()?))).collect()
}

/// Another computer's file, if this build reads it for this scope.
fn decode(data: &[u8], scope: &str) -> Option<File> {
    let mut file: File = serde_json::from_slice(data).ok()?;
    if file.format != FORMAT || file.scope != scope || file.device.is_empty() {
        return None;
    }
    file.items.retain(|_, e| e.t.is_finite() && e.t >= 0.0 && !e.d.is_empty());
    Some(file)
}

/// This computer, as its files are named: made once, kept with the profile.
fn device() -> String {
    let file = store::dir().join("sync-device");
    if let Some(id) = std::fs::read_to_string(&file).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return id;
    }
    let id = glib::uuid_string_random().to_string();
    let _ = std::fs::write(&file, &id);
    id
}

fn scope() -> String {
    format!("linux-profile-{}", if store::profile().is_empty() { "personal" } else { store::profile() })
}

thread_local! {
    /// Something synced changed here, or in the folder: a pass at the next tick.
    static DIRTY: Cell<bool> = const { Cell::new(true) };
    /// The folder watched, and its watch.
    static WATCH: RefCell<Option<(PathBuf, gio::FileMonitor)>> = const { RefCell::new(None) };
}

/// Something synced changed here.
pub fn changed() {
    DIRTY.set(true);
}

impl Browser {
    /// A pass a moment after anything synced changes here or in the folder, and every half minute.
    pub fn sync_start(self: &Rc<Self>) {
        let (b, ticks) = (Rc::downgrade(self), Cell::new(0u32));
        glib::timeout_add_seconds_local(3, move || {
            let Some(b) = b.upgrade() else { return glib::ControlFlow::Break };
            ticks.set(ticks.get() + 1);
            if DIRTY.replace(false) || ticks.get() % 10 == 0 {
                b.sync_pass();
            }
            glib::ControlFlow::Continue
        });
    }

    fn sync_items(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let s = serde_json::to_value(&*self.settings.borrow()).unwrap_or_default();
        for key in SETTINGS {
            if let Some(v) = s.get(key) {
                out.insert(format!("set:{key}"), v.to_string());
            }
        }
        for m in self.bookmarks.borrow().iter() {
            out.insert(format!("bm:{}", m.url), json!({"title": m.title, "folder": m.folder}).to_string());
        }
        out
    }

    fn sync_apply(&self, live: &BTreeMap<String, String>, before: &BTreeMap<String, String>) {
        let changed: Vec<(&str, Value)> = SETTINGS
            .into_iter()
            .filter_map(|k| {
                let key = format!("set:{k}");
                let v = live.get(&key).filter(|v| before.get(&key) != Some(*v))?;
                Some((k, serde_json::from_str(v).ok()?))
            })
            .collect();
        if !changed.is_empty() {
            let mut s = serde_json::to_value(&*self.settings.borrow()).unwrap_or_default();
            for (k, v) in changed {
                s[k] = v;
            }
            if let Ok(new) = serde_json::from_value(s) {
                *self.settings.borrow_mut() = new;
                self.save_settings();
                self.settings_synced();
            }
        }
        let marks = |m: &BTreeMap<String, String>| m.iter().filter(|(k, _)| k.starts_with("bm:")).map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>();
        if marks(live) != marks(before) {
            // This computer's order for the ones it has, the new ones after.
            let mut list: Vec<store::Bookmark> = Vec::new();
            let mark = |url: &str, text: &str| -> Option<store::Bookmark> {
                let v: Value = serde_json::from_str(text).ok()?;
                Some(store::Bookmark { url: url.into(), title: v["title"].as_str()?.into(), folder: v["folder"].as_str().unwrap_or("").into() })
            };
            let had: Vec<String> = self.bookmarks.borrow().iter().map(|m| m.url.clone()).collect();
            for url in had.iter().chain(live.keys().filter_map(|k| k.strip_prefix("bm:")).map(String::from).collect::<Vec<_>>().iter()) {
                if list.iter().any(|m| m.url == *url) {
                    continue;
                }
                if let Some(m) = live.get(&format!("bm:{url}")).and_then(|text| mark(url, text)) {
                    list.push(m);
                }
            }
            *self.bookmarks.borrow_mut() = list;
            self.bookmarks_changed();
        }
    }

    /// What a setting changed from elsewhere needs done here, as its own switch does.
    fn settings_synced(&self) {
        let (autoscroll, keys, signal, bar) = {
            let s = self.settings.borrow();
            (s.autoscroll, s.single_keys, s.privacy_signal, s.bookmarks_bar)
        };
        self.apply_settings();
        self.set_autoscroll(autoscroll);
        self.set_single_keys(keys);
        self.set_privacy_signal(signal);
        self.state_of("bookmarks-bar", bar);
        self.marks_bar.set_visible(bar);
        self.restyle();
        for page in self.pages() {
            self.tune(&page, None);
        }
        self.sync();
    }

    pub fn sync_pass(self: &Rc<Self>) {
        let folder = self.settings.borrow().sync_folder.clone();
        if folder.is_empty() {
            WATCH.take();
            return;
        }
        let scope = scope();
        let dir = PathBuf::from(&folder).join("Search Sync").join(&scope);
        // A folder that has gone (a disk not there) is waited for, never made again in its place.
        if !std::path::Path::new(&folder).is_dir() || std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let device = device();
        let mine = dir.join(format!("{device}.json"));
        let theirs: Vec<Map> = std::fs::read_dir(&dir)
            .map(|all| all.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json") && *p != mine).filter_map(|p| decode(&std::fs::read(p).ok()?, &scope)).filter(|f| f.device != device).map(|f| f.items).collect())
            .unwrap_or_default();
        let base: Base = store::read("sync-base.json");
        let base = (base.folder == folder).then_some(base.items).flatten();
        let now = glib::real_time() as f64 / 1e6;
        let current = self.sync_items();
        let merged = pass(&current, base.as_ref(), &theirs, &device, now);
        let live = live(&merged);
        if live != current {
            self.sync_apply(&live, &current);
            // What applying it wrote is no change of this computer's.
            DIRTY.set(false);
        }
        if base.as_ref() != Some(&merged) || !mine.exists() {
            let file = File { format: FORMAT, device, name: Some(glib::host_name().to_string()), scope, written: now, items: merged.clone() };
            let part = mine.with_extension("part");
            if serde_json::to_vec_pretty(&file).is_ok_and(|data| std::fs::write(&part, data).is_ok()) && std::fs::rename(&part, &mine).is_ok() {
                store::write("sync-base.json", &Base { folder: folder.clone(), items: Some(merged) });
            }
        }
        self.sync_watch(&dir, &mine);
    }

    /// Another computer's file changing in the folder brings a pass.
    fn sync_watch(&self, dir: &std::path::Path, mine: &std::path::Path) {
        if WATCH.with_borrow(|w| w.as_ref().is_some_and(|(d, _)| d == dir)) {
            return;
        }
        let Ok(monitor) = gio::File::for_path(dir).monitor_directory(gio::FileMonitorFlags::NONE, crate::NO_CANCEL) else { return };
        let mine = mine.to_path_buf();
        monitor.connect_changed(move |_, file, _, _| {
            if file.path().is_some_and(|p| p != mine && p.extension().is_some_and(|x| x == "json")) {
                DIRTY.set(true);
            }
        });
        WATCH.replace(Some((dir.to_path_buf(), monitor)));
    }

    /// Settings › General › Sync: the folder, chosen, or none.
    pub fn set_sync_folder(self: &Rc<Self>, folder: String) {
        self.settings.borrow_mut().sync_folder = folder;
        self.save_settings();
        WATCH.take();
        self.sync_pass();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(v: Option<&str>, t: f64, d: &str) -> Entry {
        Entry { v: v.map(String::from), t, d: d.into() }
    }

    fn items(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn merging() {
        // The latest stamp, then the device, then a deletion, then the larger text.
        assert!(wins(&e(Some("a"), 2.0, "x"), &e(Some("b"), 1.0, "y")));
        assert!(wins(&e(Some("a"), 1.0, "y"), &e(Some("b"), 1.0, "x")));
        assert!(wins(&e(None, 1.0, "x"), &e(Some("b"), 1.0, "x")));
        assert!(wins(&e(Some("b"), 1.0, "x"), &e(Some("a"), 1.0, "x")));
        let a: Map = [("set:engine".to_string(), e(Some("\"ddg\""), 5.0, "A"))].into();
        let b: Map = [("set:engine".to_string(), e(Some("\"google\""), 6.0, "B"))].into();
        assert_eq!(merge(&[&a, &b]), merge(&[&b, &a]));
        assert_eq!(merge(&[&a, &b])["set:engine"].v.as_deref(), Some("\"google\""));

        // Joining: what the folder has wins; what only this one has is kept.
        let here = items(&[("set:engine", "\"ddg\""), ("bm:https://a/", "{}")]);
        let merged = pass(&here, None, &[b.clone()], "A", 100.0);
        assert_eq!(live(&merged), items(&[("set:engine", "\"google\""), ("bm:https://a/", "{}")]));

        // An edit here after that beats what was there, whatever the clock says.
        let edited = items(&[("set:engine", "\"ddg\""), ("bm:https://a/", "{}")]);
        let next = pass(&edited, Some(&merged), &[b.clone()], "A", 1.0);
        assert_eq!(live(&next)["set:engine"], "\"ddg\"");
        assert!(next["set:engine"].t > 6.0);

        // A bookmark removed here goes everywhere as a deletion; an item this build can't read is carried.
        let mut with_unknown = next.clone();
        with_unknown.insert("future:x".into(), e(Some("1"), 7.0, "C"));
        let removed = pass(&items(&[("set:engine", "\"ddg\"")]), Some(&with_unknown), &[], "A", 200.0);
        assert_eq!(removed["bm:https://a/"].v, None);
        assert_eq!(removed["future:x"].v.as_deref(), Some("1"));
    }

    #[test]
    fn whole_kinds_and_old_deletions() {
        // Every bookmark gone at once is not taken as five deletions.
        let base: Map = (0..5).map(|i| (format!("bm:https://{i}/"), e(Some("{}"), 1.0, "A"))).collect();
        let after = stamp(&BTreeMap::new(), &base, "A", 10.0, false);
        assert!(after.values().all(|e| e.v.is_some()));
        // A deletion older than a year is forgotten.
        let old: Map = [("bm:x".to_string(), e(None, 0.0, "A"))].into();
        assert!(pass(&BTreeMap::new(), Some(&old), &[], "A", TOMBSTONE_LIFE + 10.0).is_empty());
        // A file of another scope or format is not read.
        let file = br#"{"format":1,"device":"B","scope":"app","written":1,"items":{}}"#;
        assert!(decode(file, "linux-profile-personal").is_none());
        assert!(decode(file, "app").is_some());
    }
}
