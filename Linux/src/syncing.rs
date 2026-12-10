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
//! What syncs: the settings in SETTINGS, the bookmarks, the spaces (name, colour, gradient, sites)
//! and each space's pinned tabs, by where each was when pinned, with the folder it is in. Never
//! history, passwords, cookies, other tabs, extensions, the downloads folder or window sizes, nor
//! which folders are folded.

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
/// Every bookmark (pin, space) gone at once is a file that didn't read far likelier than a choice:
/// not deleted everywhere.
const WHOLE_KINDS: [&str; 3] = ["bm:", "pin:", "space:"];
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
    ["bm:", "pin:", "space:", "order:"].iter().any(|kind| key.starts_with(kind)) || key.strip_prefix("set:").is_some_and(|k| SETTINGS.contains(&k))
}

/// A list's order applied to what is there: the order's first, then `fallback`'s, then the rest
/// as they come, each once.
fn ordered(there: &[String], order: &[String], fallback: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in order.iter().chain(fallback).chain(there) {
        if there.contains(id) && !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

fn strings(live: &BTreeMap<String, String>, key: &str) -> Vec<String> {
    live.get(key).and_then(|v| serde_json::from_str(v).ok()).unwrap_or_default()
}

/// The spaces the merged items say there are, in their order, each with its tabs as here; one
/// deleted elsewhere goes, but never the one in front.
fn merged_spaces(live: &BTreeMap<String, String>, local: &[store::Space], front: &str) -> Vec<store::Space> {
    let found: Vec<String> = live.keys().filter_map(|k| k.strip_prefix("space:")).map(String::from).collect();
    let mut there = found.clone();
    if !front.is_empty() && !there.iter().any(|id| id == front) {
        there.push(front.into());
    }
    let mine: Vec<String> = local.iter().map(|s| s.id.clone()).collect();
    let list: Vec<store::Space> = ordered(&there, &strings(live, "order:spaces"), &mine)
        .into_iter()
        .filter_map(|id| {
            let mut space = local.iter().find(|s| s.id == id).cloned().unwrap_or_else(|| store::Space { id: id.clone(), active: -1, ..store::Space::default() });
            if let Some(v) = live.get(&format!("space:{id}")).and_then(|v| serde_json::from_str::<Value>(v).ok()) {
                space.name = v["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Space").into();
                space.colour = (v["colour"].as_u64().unwrap_or(0) as usize).min(crate::spaces::COLOURS.len() - 1);
                space.gradient = serde_json::from_value(v["gradient"].clone()).unwrap_or_default();
                space.gradient_colours = serde_json::from_value(v["colours"].clone()).unwrap_or_default();
                space.gradient_angle = v["angle"].as_u64().and_then(|a| u16::try_from(a % 360).ok());
                space.grain = v["grain"].as_bool().unwrap_or(false);
                space.sites = serde_json::from_value(v["sites"].clone()).unwrap_or_default();
            }
            (!space.name.is_empty()).then_some(space)
        })
        .collect();
    if list.is_empty() { local.to_vec() } else { list }
}

/// Each bookmark without an id, or with one another has, given one, as the Mac keeps a UUID on
/// each: so two of one address, in two folders or under two names, are two items. Made from what
/// the bookmark is, so computers that already had the same bookmarks give them the same ids.
/// Whether any was given.
fn give_ids(marks: &mut [store::Bookmark]) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut gave = false;
    for m in marks.iter_mut() {
        if !m.id.is_empty() && seen.insert(m.id.clone()) {
            continue;
        }
        let id = (0u32..)
            .map(|n| {
                let hash = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, format!("{}\n{}\n{}\n{n}", m.url, m.title, m.folder)).unwrap_or_default().to_uppercase();
                format!("{}-{}-{}-{}-{}", &hash[..8], &hash[8..12], &hash[12..16], &hash[16..20], &hash[20..32])
            })
            .find(|id| !seen.contains(id))
            .unwrap_or_default();
        seen.insert(id.clone());
        m.id = id;
        gave = true;
    }
    gave
}

/// An item of the build before ids: keyed by its address, with no "url" in it.
fn old_mark(key: &str, value: &str) -> bool {
    key.strip_prefix("bm:").is_some_and(|url| url.contains(':')) && serde_json::from_str::<Value>(value).is_ok_and(|v| v.get("url").is_none())
}

/// The bookmarks the merged items say there are: this computer's order for the ones it has, the
/// new ones after. An item of the build before ids is the bookmark at its address, taken in when
/// none has that address and given an id as here (the next pass deletes the old item); one an
/// old build wrote under an id, without "url", keeps the address this computer has for it.
fn merged_marks(live: &BTreeMap<String, String>, local: &[store::Bookmark]) -> Vec<store::Bookmark> {
    let mark = |id: &str| -> Option<store::Bookmark> {
        let v: Value = serde_json::from_str(live.get(&format!("bm:{id}"))?).ok()?;
        let url = v["url"].as_str().map(String::from).or_else(|| local.iter().find(|m| m.id == id).map(|m| m.url.clone()))?;
        Some(store::Bookmark { id: id.into(), url, title: v["title"].as_str()?.into(), folder: v["folder"].as_str().unwrap_or("").into() })
    };
    let ids: Vec<String> = live.iter().filter(|(k, v)| !old_mark(k, v)).filter_map(|(k, _)| k.strip_prefix("bm:")).map(String::from).collect();
    let mut list: Vec<store::Bookmark> = ordered(&ids, &[], &local.iter().map(|m| m.id.clone()).collect::<Vec<_>>()).iter().filter_map(|id| mark(id)).collect();
    for (key, value) in live.iter().filter(|(k, v)| old_mark(k, v)) {
        let (Some(url), Ok(v)) = (key.strip_prefix("bm:"), serde_json::from_str::<Value>(value)) else { continue };
        if let (false, Some(title)) = (list.iter().any(|m| m.url == url), v["title"].as_str()) {
            list.push(store::Bookmark { id: String::new(), url: url.into(), title: title.into(), folder: v["folder"].as_str().unwrap_or("").into() });
        }
    }
    give_ids(&mut list);
    list
}

/// A space's pins as the merged items say: (home, folder), in order.
fn merged_pins(live: &BTreeMap<String, String>, space: &str, local: &[String]) -> Vec<(String, String)> {
    let prefix = format!("pin:{space}:");
    let there: Vec<String> = live.keys().filter_map(|k| k.strip_prefix(&prefix)).map(String::from).collect();
    ordered(&there, &strings(live, &format!("order:pins:{space}")), local)
        .into_iter()
        .map(|home| {
            let folder = live.get(&format!("{prefix}{home}")).and_then(|v| serde_json::from_str::<Value>(v).ok()).and_then(|v| v["folder"].as_str().map(String::from)).unwrap_or_default();
            (home, folder)
        })
        .collect()
}

/// A space that isn't in front, its pins made as the items say, its other tabs as they were.
fn repin(space: &mut store::Space, want: &[(String, String)]) {
    let front = usize::try_from(space.active).ok().and_then(|i| space.tabs.get(i)).map(|e| (e.home().to_string(), e.pin.is_some()));
    let (pins, rest): (Vec<store::Entry>, Vec<store::Entry>) = std::mem::take(&mut space.tabs).into_iter().partition(|t| t.pin.is_some());
    space.tabs = want
        .iter()
        .map(|(home, folder)| {
            let mut entry = pins.iter().find(|p| p.home() == home).cloned().unwrap_or_else(|| new_pin(home));
            entry.folder.clone_from(folder);
            entry
        })
        .chain(rest)
        .collect();
    space.active = front.and_then(|(home, pin)| space.tabs.iter().position(|e| e.home() == home && e.pin.is_some() == pin)).map_or(if space.tabs.is_empty() { -1 } else { 0 }, |i| i as i32);
}

fn new_pin(home: &str) -> store::Entry {
    let title = crate::address::pretty(home);
    let pin = Some(title.chars().next().unwrap_or('•').to_uppercase().to_string());
    store::Entry { url: home.into(), title, pin, home: home.into(), ..store::Entry::default() }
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

/// This computer, as its files are named: made once, kept with the profile, beside a hash of the
/// machine's id, so a home folder copied to another computer joins as another device rather than
/// writing the same file (the Mac's ThisMac, #639).
fn device() -> String {
    let file = store::dir().join("sync-device");
    let kept = std::fs::read_to_string(&file).unwrap_or_default();
    let here = std::fs::read_to_string("/etc/machine-id").ok().map(|id| id.trim().to_string()).filter(|id| !id.is_empty()).and_then(|id| glib::compute_checksum_for_data(glib::ChecksumType::Sha256, format!("search.sync.machine:{id}").as_bytes())).map(|h| h[..16].to_string());
    let (id, write) = device_for(&kept, here.as_deref(), || glib::uuid_string_random().to_string());
    if let Some(write) = write {
        let _ = std::fs::write(&file, write);
    }
    id
}

/// The id kept in `kept` ("id" or "id\nfingerprint") on this machine (`here`), and what to write
/// when it changes: a new one on another machine; the fingerprint added to an id from before.
fn device_for(kept: &str, here: Option<&str>, new: impl FnOnce() -> String) -> (String, Option<String>) {
    let mut lines = kept.lines().map(str::trim);
    let (id, was) = (lines.next().filter(|s| !s.is_empty()), lines.next().filter(|s| !s.is_empty()));
    let line = |id: &str| here.map_or_else(|| id.to_string(), |h| format!("{id}\n{h}"));
    match (id, was, here) {
        (Some(id), Some(was), Some(here)) if was != here => {
            let id = new();
            (id.clone(), Some(line(&id)))
        }
        (Some(id), None, Some(_)) => (id.to_string(), Some(line(id))),
        (Some(id), _, _) => (id.to_string(), None),
        (None, _, _) => {
            let id = new();
            (id.clone(), Some(line(&id)))
        }
    }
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
        {
            let mut marks = self.bookmarks.borrow_mut();
            if give_ids(&mut marks) {
                store::write("bookmarks.json", &*marks);
            }
        }
        for m in self.bookmarks.borrow().iter() {
            out.insert(format!("bm:{}", m.id), json!({"title": m.title, "url": m.url, "folder": m.folder}).to_string());
        }
        let now = self.session();
        {
            let mut spaces = self.spaces.borrow_mut();
            if spaces.list.iter().any(|s| s.id.is_empty()) {
                for space in spaces.list.iter_mut().filter(|s| s.id.is_empty()) {
                    space.id = glib::uuid_string_random().to_string();
                }
                store::write("spaces.json", &*spaces);
            }
        }
        let spaces = self.spaces.borrow();
        out.insert("order:spaces".into(), json!(spaces.list.iter().map(|s| &s.id).collect::<Vec<_>>()).to_string());
        for (i, space) in spaces.list.iter().enumerate() {
            out.insert(format!("space:{}", space.id), json!({"name": space.name, "colour": space.colour, "gradient": space.gradient, "colours": space.gradient_colours, "angle": space.gradient_angle, "grain": space.grain, "sites": space.sites}).to_string());
            let tabs = if i == spaces.current { &now.tabs } else { &space.tabs };
            let mut homes: Vec<&str> = Vec::new();
            for pin in tabs.iter().filter(|t| t.pin.is_some()) {
                if homes.contains(&pin.home()) {
                    continue;
                }
                homes.push(pin.home());
                out.insert(format!("pin:{}:{}", space.id, pin.home()), json!({"folder": pin.folder}).to_string());
            }
            if !homes.is_empty() {
                out.insert(format!("order:pins:{}", space.id), json!(homes).to_string());
            }
        }
        out
    }

    /// Spaces and pins as the merged items say: the other spaces' kept tabs changed, the one in
    /// front's pinned tabs added, moved and closed in place.
    fn spaces_synced(&self, live: &BTreeMap<String, String>) {
        let session = self.session();
        let homes = |tabs: &[store::Entry]| tabs.iter().filter(|t| t.pin.is_some()).map(|t| t.home().to_string()).collect::<Vec<_>>();
        let want = {
            let mut spaces = self.spaces.borrow_mut();
            let front = spaces.list.get(spaces.current).map(|s| s.id.clone()).unwrap_or_default();
            spaces.list = merged_spaces(live, &spaces.list, &front);
            let current = spaces.list.iter().position(|s| s.id == front).unwrap_or(0);
            spaces.current = current;
            for space in spaces.list.iter_mut().enumerate().filter(|(i, _)| *i != current).map(|(_, s)| s) {
                let local = homes(&space.tabs);
                repin(space, &merged_pins(live, &space.id, &local));
            }
            merged_pins(live, &spaces.list[current].id, &homes(&session.tabs))
        };
        let have: Vec<(String, String)> = session.tabs.iter().filter(|t| t.pin.is_some()).map(|t| (t.home().to_string(), t.folder.clone())).collect();
        if have != want {
            // Only the pins a session keeps: a private or an agent's pinned tab is left alone.
            let home = |p: &adw::TabPage| self.tab(p, |t| (!t.private).then(|| t.home.clone())).flatten().filter(|_| !crate::agent::is_agents(p));
            let pins = || self.pages().into_iter().filter(|p| p.is_pinned()).filter_map(|p| Some((home(&p)?, p))).collect::<Vec<_>>();
            self.restoring.set(true);
            for (h, page) in pins() {
                if !want.iter().any(|(w, _)| *w == h) {
                    self.tabs.set_page_pinned(&page, false);
                    self.tabs.close_page(&page);
                }
            }
            for (i, (h, folder)) in want.iter().enumerate() {
                let page = pins().into_iter().find(|(p, _)| p == h).map(|(_, p)| p).unwrap_or_else(|| {
                    let page = self.add_page(h, None, false, None);
                    self.tabs.set_page_pinned(&page, true);
                    self.tab(&page, |t| t.home.clone_from(h));
                    page
                });
                self.tab(&page, |t| t.folder.clone_from(folder));
                self.tabs.reorder_page(&page, i as i32);
            }
            self.restoring.set(false);
            self.folders_changed();
        }
        self.spaces_changed();
        self.save();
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
            let list = merged_marks(live, &self.bookmarks.borrow());
            *self.bookmarks.borrow_mut() = list;
            self.bookmarks_changed();
        }
        let spaced = |m: &BTreeMap<String, String>| m.iter().filter(|(k, _)| ["space:", "pin:", "order:"].iter().any(|p| k.starts_with(p))).map(|(k, v)| (k.clone(), v.clone())).collect::<Vec<_>>();
        if spaced(live) != spaced(before) {
            self.spaces_synced(live);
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
            // What applying it wrote is no change of this computer's; old items taken in are
            // deleted by the next pass, at the next tick.
            DIRTY.set(live.iter().any(|(k, v)| old_mark(k, v)));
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

    #[test]
    fn a_copied_home_is_another_device() {
        let new = || "fresh".to_string();
        assert_eq!(device_for("", Some("m1"), new), ("fresh".into(), Some("fresh\nm1".into())));
        // An id from before the fingerprint keeps itself and takes this machine's.
        assert_eq!(device_for("old\n", Some("m1"), new), ("old".into(), Some("old\nm1".into())));
        assert_eq!(device_for("old\nm1", Some("m1"), new), ("old".into(), None));
        // Copied to another machine: a new id.
        assert_eq!(device_for("old\nm1", Some("m2"), new), ("fresh".into(), Some("fresh\nm2".into())));
        // No machine id to go by: kept as it is.
        assert_eq!(device_for("old\nm1", None, new), ("old".into(), None));
    }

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
    fn spaces_and_pins() {
        let pin = |url: &str, home: &str| store::Entry { url: url.into(), pin: Some("P".into()), home: home.into(), ..store::Entry::default() };
        let tab = |url: &str| store::Entry { url: url.into(), ..store::Entry::default() };
        let space = |id: &str, tabs: Vec<store::Entry>| store::Space { id: id.into(), name: id.into(), tabs, active: 1, ..store::Space::default() };
        let local = [space("a", vec![pin("https://x/2", "https://x/"), tab("https://t/")]), space("b", vec![])];
        let live = items(&[
            ("order:spaces", r#"["c","a"]"#),
            ("space:a", r#"{"name":"Work","colour":2}"#),
            ("space:c", r#"{"name":"New"}"#),
            ("pin:a:https://x/", r#"{"folder":"F"}"#),
            ("pin:a:https://y/", "{}"),
            ("order:pins:a", r#"["https://y/","https://x/"]"#),
        ]);
        // b deleted elsewhere goes, unless in front; c comes; the order is the items'.
        let got = merged_spaces(&live, &local, "a");
        assert_eq!(got.iter().map(|s| (s.id.as_str(), s.name.as_str())).collect::<Vec<_>>(), [("c", "New"), ("a", "Work")]);
        assert_eq!(got[1].colour, 2);
        assert_eq!(merged_spaces(&live, &local, "b").len(), 3);
        // a's pins: y new, x kept on the page it was showing, in its folder; its tab after, still in front.
        let mut a = got[1].clone();
        repin(&mut a, &merged_pins(&live, "a", &[]));
        assert_eq!(a.tabs.iter().map(|e| (e.url.as_str(), e.folder.as_str(), e.pin.is_some())).collect::<Vec<_>>(), [("https://y/", "", true), ("https://x/2", "F", true), ("https://t/", "", false)]);
        assert_eq!(a.active, 2);
    }

    #[test]
    fn bookmarks_of_one_address() {
        let mark = |title: &str, url: &str, folder: &str| store::Bookmark { id: String::new(), title: title.into(), url: url.into(), folder: folder.into() };
        // One address three times, two of them alike in everything, and another.
        let mut marks = vec![mark("Top One", "https://a/", ""), mark("In Work", "https://a/", "Work"), mark("In Work", "https://a/", "Work"), mark("B", "https://b/", "")];
        assert!(give_ids(&mut marks));
        let ids: std::collections::HashSet<&str> = marks.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids.len(), 4);
        // Another computer with the same bookmarks gives the same ids; given once, they stay.
        let mut again = marks.iter().map(|m| store::Bookmark { id: String::new(), ..m.clone() }).collect::<Vec<_>>();
        give_ids(&mut again);
        assert_eq!(again.iter().map(|m| &m.id).collect::<Vec<_>>(), marks.iter().map(|m| &m.id).collect::<Vec<_>>());
        assert!(!give_ids(&mut marks));
        // Through a pass and back, every one is kept, in this computer's order.
        let current: BTreeMap<String, String> = marks.iter().map(|m| (format!("bm:{}", m.id), json!({"title": m.title, "url": m.url, "folder": m.folder}).to_string())).collect();
        let merged = live(&pass(&current, None, &[], "A", 100.0));
        let back = merged_marks(&merged, &marks);
        assert_eq!(back.iter().map(|m| (m.title.as_str(), m.folder.as_str(), m.id.as_str())).collect::<Vec<_>>(), marks.iter().map(|m| (m.title.as_str(), m.folder.as_str(), m.id.as_str())).collect::<Vec<_>>());
        // The build before ids keyed them by address: such an item is the bookmark at it.
        let old = merged_marks(&items(&[("bm:https://a/", r#"{"title":"Old"}"#)]), &[]);
        assert_eq!(old.iter().map(|m| (m.url.as_str(), m.title.as_str(), m.id.is_empty())).collect::<Vec<_>>(), [("https://a/", "Old", false)]);
    }

    #[test]
    fn old_items_migrate() {
        let mark = |title: &str, url: &str, folder: &str| store::Bookmark { id: String::new(), title: title.into(), url: url.into(), folder: folder.into() };
        let now = |marks: &[store::Bookmark]| -> BTreeMap<String, String> { marks.iter().map(|m| (format!("bm:{}", m.id), json!({"title": m.title, "url": m.url, "folder": m.folder}).to_string())).collect() };
        let olds = |list: &[(&str, &str, &str)], t: f64, d: &str| -> Map { list.iter().map(|(url, title, folder)| (format!("bm:{url}"), e(Some(&json!({"title": title, "folder": folder}).to_string()), t, d))).collect() };
        let shown = |marks: &[store::Bookmark]| marks.iter().map(|m| (m.url.clone(), m.title.clone(), m.folder.clone())).collect::<Vec<_>>();
        let old_left = |map: &Map| map.iter().filter(|(k, e)| e.v.as_ref().is_some_and(|v| old_mark(k, v))).count();

        // This computer synced with the build before: its base holds its bookmarks by address.
        let mut local = vec![mark("A", "https://a/", ""), mark("B", "https://b/", "Work")];
        give_ids(&mut local);
        let base = olds(&[("https://a/", "A", ""), ("https://b/", "B", "Work")], 10.0, "A");
        let first = pass(&now(&local), Some(&base), &[], "A", 100.0);
        assert_eq!(old_left(&first), 0, "one pass deletes the old items");
        assert_eq!(shown(&merged_marks(&live(&first), &local)), shown(&local));

        // A computer still on the build before: its file, written before that pass, with A and a new C.
        let peer = olds(&[("https://a/", "A", ""), ("https://c/", "C", "")], 50.0, "B");
        let second = pass(&now(&local), Some(&first), std::slice::from_ref(&peer), "A", 110.0);
        let taken = merged_marks(&live(&second), &local);
        assert_eq!(shown(&taken), [("https://a/".into(), "A".into(), "".into()), ("https://b/".into(), "B".into(), "Work".into()), ("https://c/".into(), "C".into(), "".into())]);
        // The next pass keeps C by its id and deletes the old item; the peer's file again changes nothing.
        let third = pass(&now(&taken), Some(&second), std::slice::from_ref(&peer), "A", 120.0);
        assert_eq!(old_left(&third), 0);
        assert_eq!(shown(&merged_marks(&live(&third), &taken)), shown(&taken));

        // Renamed there later: still one bookmark at that address, not two.
        let renamed = olds(&[("https://a/", "A renamed", "")], 200.0, "B");
        let fourth = pass(&now(&taken), Some(&third), &[renamed], "A", 210.0);
        assert_eq!(merged_marks(&live(&fourth), &taken).iter().filter(|m| m.url == "https://a/").count(), 1);

        // An old build writes an id it read back as an address, without "url": the bookmark keeps its own.
        let id = taken[0].id.clone();
        let echoed: Map = [(format!("bm:{id}"), e(Some(r#"{"title":"A","folder":""}"#), 300.0, "B"))].into();
        let fifth = pass(&now(&taken), Some(&third), &[echoed], "A", 310.0);
        assert_eq!(shown(&merged_marks(&live(&fifth), &taken)), shown(&taken));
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
