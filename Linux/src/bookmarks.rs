//! Bookmarks to and from the HTML file every browser reads and writes
//! (the Netscape format: Chrome, Firefox, Safari, and the Mac app's BookmarksExport.swift).

use crate::{address, store, store::Bookmark, Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::gio;
use std::rc::Rc;

impl Browser {
    /// Written down, and the Bookmarks menu shows them as they are now.
    pub fn bookmarks_changed(&self) {
        let marks = self.bookmarks.borrow();
        store::write("bookmarks.json", &*marks);
        self.marks_menu.remove_all();
        let item = |b: &Bookmark| {
            let item = gio::MenuItem::new(Some(&b.title.replace('_', "__")), None);
            item.set_action_and_target_value(Some("win.open-url"), Some(&b.url.to_variant()));
            item
        };
        let mut folders: Vec<&str> = marks.iter().map(|b| b.folder.as_str()).filter(|f| !f.is_empty()).collect();
        folders.sort();
        folders.dedup();
        // Each folder a submenu inside its parent's, parents first (the sort puts them first).
        let mut made: std::collections::HashMap<String, gio::Menu> = std::collections::HashMap::new();
        for folder in folders {
            let mut path = String::new();
            for name in folder.split(" / ") {
                let parent = (!path.is_empty()).then(|| made[&path].clone());
                path = if path.is_empty() { name.to_string() } else { format!("{path} / {name}") };
                if !made.contains_key(&path) {
                    let sub = gio::Menu::new();
                    parent.as_ref().unwrap_or(&self.marks_menu).append_submenu(Some(&name.replace('_', "__")), &sub);
                    made.insert(path.clone(), sub);
                }
            }
            for b in marks.iter().filter(|b| b.folder == folder).take(100) {
                made[folder].append_item(&item(b));
            }
        }
        for b in marks.iter().filter(|b| b.folder.is_empty()).take(50) {
            self.marks_menu.append_item(&item(b));
        }
        self.fill_marks_bar(&marks, &made);
    }

    /// The page in front's bookmark: its name and folder, or taken out. Made first when there is none.
    pub fn edit_bookmark(self: &Rc<Self>) {
        let Some(page) = self.current().filter(|p| !self.url(p).is_empty()) else { return };
        let url = self.url(&page);
        if !self.bookmarks.borrow().iter().any(|k| k.url == url) {
            self.bookmarks.borrow_mut().insert(0, Bookmark { title: page.title().into(), url: url.clone(), folder: String::new() });
            self.bookmarks_changed();
        }
        let Some(mark) = self.bookmarks.borrow().iter().find(|k| k.url == url).cloned() else { return };
        let name = adw::EntryRow::builder().title("Name").text(&mark.title).activates_default(true).build();
        let folder = adw::EntryRow::builder().title("Folder").text(&mark.folder).activates_default(true).build();
        // The folders there are, one click away.
        let mut known: Vec<String> = self.bookmarks.borrow().iter().map(|b| b.folder.clone()).filter(|f| !f.is_empty()).collect();
        known.sort();
        known.dedup();
        if !known.is_empty() {
            let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["navigation-sidebar"]).build();
            for f in &known {
                list.append(&gtk::Label::builder().label(f).xalign(0.0).build());
            }
            let pick = gtk::MenuButton::builder().icon_name("folder-symbolic").tooltip_text("Folders").valign(gtk::Align::Center).css_classes(["flat"]).popover(&gtk::Popover::builder().child(&list).build()).build();
            let (fo, p) = (folder.clone(), pick.clone());
            list.connect_row_activated(move |_, row| {
                if let Some(label) = row.child().and_downcast::<gtk::Label>() {
                    fo.set_text(&label.label());
                }
                p.popdown();
            });
            folder.add_suffix(&pick);
        }
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        rows.append(&name);
        rows.append(&folder);
        let dialog = adw::AlertDialog::builder().heading("Bookmark").body(address::editable(&url)).extra_child(&rows).focus_widget(&folder).build();
        dialog.add_responses(&[("remove", "Remove"), ("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(None, move |_, response| {
            {
                let mut marks = b.bookmarks.borrow_mut();
                match response {
                    "save" => {
                        if let Some(k) = marks.iter_mut().find(|k| k.url == url) {
                            let title = name.text().trim().to_string();
                            k.title = if title.is_empty() { url.clone() } else { title };
                            k.folder = folder.text().split('/').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" / ");
                        }
                    }
                    "remove" => marks.retain(|k| k.url != url),
                    _ => return,
                }
            }
            b.bookmarks_changed();
        });
        dialog.present(Some(&self.window));
    }

    pub fn import_bookmarks(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Bookmarks (HTML)"));
        filter.add_suffix("html");
        filter.add_suffix("htm");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let b = self.clone();
        gtk::FileDialog::builder().title("Import Bookmarks").modal(true).filters(&filters).build().open(Some(&self.window), NO_CANCEL, move |file| {
            let Ok(file) = file else { return };
            let b = b.clone();
            file.load_contents_async(NO_CANCEL, move |loaded| {
                let Ok((bytes, _)) = loaded else { return b.toast("The file couldn't be read") };
                b.add_bookmarks(import(&String::from_utf8_lossy(&bytes)), vec![], &[], "the file");
            });
        });
    }

    /// What isn't here yet goes in, said in a toast; pages already in history are visited more, and
    /// another browser's open tabs come asleep at the end of this space, as on the Mac.
    fn add_bookmarks(&self, found: Vec<Bookmark>, visits: Vec<store::Visit>, tabs: &[(String, String)], from: &str) {
        for (url, title) in tabs {
            self.add_page(url, Some(title), false, None);
        }
        let pages = store::merge_history(&mut self.history.borrow_mut(), visits);
        if pages > 0 {
            self.history_changed.set(true);
            self.save();
        }
        let added = {
            let mut marks = self.bookmarks.borrow_mut();
            let before = marks.len();
            for mark in found {
                if !marks.iter().any(|k| k.url == mark.url) {
                    marks.push(mark);
                }
            }
            marks.len() - before
        };
        self.bookmarks_changed();
        let count = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        let parts: Vec<String> = [count(added, "bookmark", "bookmarks"), count(pages, "page of history", "pages of history"), count(tabs.len(), "open tab", "open tabs")].into_iter().flatten().collect();
        self.toast(&match parts.split_last() {
            None => format!("Nothing new in {from}"),
            Some((last, [])) => format!("{last} imported"),
            Some((last, rest)) => format!("{} and {last} imported", rest.join(", ")),
        });
    }

    /// A Chromium browser's saved passwords into the keyring, under Search's own name (Import.swift):
    /// "v11" ones are locked with the browser's Safe Storage secret, asked of the keyring once.
    fn import_chromium_passwords(self: &Rc<Self>, files: &[std::path::PathBuf]) {
        const SQL: &str = "SELECT origin_url, username_value, hex(password_value) FROM logins WHERE blacklisted_by_user = 0 AND length(password_value) > 0";
        let rows: Vec<(String, String, Vec<u8>)> = files
            .iter()
            .flat_map(|f| crate::sqlite::read(f, SQL))
            .filter_map(|row| {
                let [site, user, blob] = &row[..] else { return None };
                Some((crate::secrets::origin(site)?, user.clone(), unhex(blob)?))
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let locked = rows.iter().any(|(_, _, blob)| blob.starts_with(b"v11"));
        let b = self.clone();
        let go = move |secrets: Vec<String>| {
            let keys: Vec<[u8; 16]> = std::iter::once("peanuts".to_string()).chain(secrets).map(|s| chromium_key(s.as_bytes())).collect();
            let (mut seen, total) = (std::collections::HashSet::new(), rows.len());
            let mut logins: Vec<(String, String, String)> = rows
                .into_iter()
                .filter_map(|(site, user, blob)| keys.iter().find_map(|k| chromium_unwrap(&blob, k)).filter(|p| !p.is_empty()).map(|p| (site, user, p)))
                .filter(|(site, user, _)| seen.insert((site.clone(), user.clone())))
                .collect();
            // Not read: the key wasn't the one, or the same user on a site twice.
            let unread = total - logins.len();
            logins.reverse();
            b.save_imported(logins, 0, unread);
        };
        if locked {
            crate::secrets::foreign(&["chrome_libsecret_os_crypt_password_v2", "chrome_libsecret_os_crypt_password_v1"], go);
        } else {
            go(vec![]);
        }
    }

    /// The Mac's Import, for bookmarks: each other browser found here, every profile of it.
    pub fn import_from_browsers(self: &Rc<Self>) {
        let found = other_browsers();
        if found.is_empty() {
            return self.toast("No other browser's bookmarks or history were found");
        }
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        let dialog = adw::AlertDialog::builder().heading("Import").body("Bookmarks, history, open tabs and passwords from another browser on this computer, all its profiles. What is here already isn't added twice; the tabs come asleep at the end of this space.").extra_child(&list).build();
        dialog.add_response("cancel", "Cancel");
        for found in found {
            let mut what: Vec<String> = vec![];
            match found.marks.len() {
                0 => {}
                1 => what.push("1 bookmark".into()),
                n => what.push(format!("{n} bookmarks")),
            }
            if !found.files.is_empty() {
                what.push("history".into());
            }
            match found.tabs.len() {
                0 => {}
                1 => what.push("1 open tab".into()),
                n => what.push(format!("{n} open tabs")),
            }
            if !found.logins.is_empty() {
                what.push("passwords".into());
            }
            let what = what.join(", ");
            let what = what[..1].to_uppercase() + &what[1..];
            let row = adw::ActionRow::builder().title(found.name.as_str()).subtitle(what).activatable(true).build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let (b, d) = (self.clone(), dialog.clone());
            row.connect_activated(move |_| {
                d.close();
                if !found.marks.is_empty() || !found.files.is_empty() || !found.tabs.is_empty() {
                    b.add_bookmarks(found.marks.clone(), found.files.iter().flat_map(|f| visits(f)).collect(), &found.tabs, &found.name);
                }
                b.import_chromium_passwords(&found.logins);
            });
            list.append(&row);
        }
        dialog.present(Some(&self.window));
    }

    pub fn export_bookmarks(self: &Rc<Self>) {
        let html = export(&self.bookmarks.borrow());
        let b = self.clone();
        gtk::FileDialog::builder().title("Export Bookmarks").initial_name("Bookmarks.html").modal(true).build().save(Some(&self.window), NO_CANCEL, move |file| {
            let Ok(file) = file else { return };
            let b = b.clone();
            file.replace_contents_async(html.into_bytes(), None, false, gio::FileCreateFlags::REPLACE_DESTINATION, NO_CANCEL, move |done| {
                b.toast(if done.is_ok() { "Bookmarks exported" } else { "The bookmarks couldn't be written" });
            });
        });
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&amp;", "&")
}

pub fn export(bookmarks: &[Bookmark]) -> String {
    let mut out = String::from("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n");
    let mut open: Vec<&str> = Vec::new();
    // The top first, then each folder before the ones inside it.
    let mut order: Vec<&str> = bookmarks.iter().map(|b| b.folder.as_str()).collect();
    order.sort();
    order.dedup();
    for folder in order {
        let path: Vec<&str> = if folder.is_empty() { vec![] } else { folder.split(" / ").collect() };
        let same = open.iter().zip(&path).take_while(|(a, b)| a == b).count();
        while open.len() > same {
            open.pop();
            out += &format!("{}</DL><p>\n", "    ".repeat(open.len() + 1));
        }
        for name in &path[same..] {
            out += &format!("{}<DT><H3>{}</H3>\n{}<DL><p>\n", "    ".repeat(open.len() + 1), escape(name), "    ".repeat(open.len() + 1));
            open.push(name);
        }
        for b in bookmarks.iter().filter(|b| b.folder == folder) {
            out += &format!("{}<DT><A HREF=\"{}\">{}</A>\n", "    ".repeat(open.len() + 1), escape(&b.url), escape(&b.title));
        }
    }
    while open.pop().is_some() {
        out += &format!("{}</DL><p>\n", "    ".repeat(open.len() + 1));
    }
    out + "</DL><p>\n"
}

/// Other browsers' bookmarks where they keep them (the Mac's Import.swift): a Chromium one keeps a
/// JSON file a profile, a Firefox one an LZ4-packed JSON copy a day. Every profile run together,
/// with the history file each profile has, read when it's imported, and a Firefox's open tabs.
pub struct Found {
    pub name: String,
    pub marks: Vec<Bookmark>,
    /// History files, read when imported.
    pub files: Vec<std::path::PathBuf>,
    /// Open tabs, (address, title).
    // shortcut: a Gecko browser's only; Chromium keeps its open tabs in binary SNSS session files Search has no reader for.
    pub tabs: Vec<(String, String)>,
    /// A Chromium browser's saved passwords, its "Login Data" files, read when imported.
    // shortcut: no Gecko passwords; Firefox's key4.db needs ASN.1 and 3DES/PBES2 Search has no reader for.
    pub logins: Vec<std::path::PathBuf>,
}

pub fn other_browsers() -> Vec<Found> {
    let (home, config) = (gtk::glib::home_dir(), gtk::glib::user_config_dir());
    const CHROMIUM: [(&str, &str, &str); 7] = [
        ("Chrome", "google-chrome", "com.google.Chrome"), ("Chrome Beta", "google-chrome-beta", ""), ("Chromium", "chromium", "org.chromium.Chromium"),
        ("Brave", "BraveSoftware/Brave-Browser", "com.brave.Browser"), ("Edge", "microsoft-edge", "com.microsoft.Edge"), ("Vivaldi", "vivaldi", "com.vivaldi.Vivaldi"), ("Opera", "opera", "com.opera.Opera"),
    ];
    const GECKO: [(&str, &str); 6] = [("Firefox", ".mozilla/firefox"), ("Firefox", ".var/app/org.mozilla.firefox/.mozilla/firefox"), ("Firefox", "snap/firefox/common/.mozilla/firefox"), ("LibreWolf", ".librewolf"), ("Zen", ".zen"), ("Floorp", ".floorp")];
    let mut out: Vec<Found> = vec![];
    let mut add = |name: &str, marks: Vec<Bookmark>, files: Vec<std::path::PathBuf>, tabs: Vec<(String, String)>, logins: Vec<std::path::PathBuf>| {
        let i = out.iter().position(|f| f.name == name).unwrap_or_else(|| {
            out.push(Found { name: name.to_string(), marks: vec![], files: vec![], tabs: vec![], logins: vec![] });
            out.len() - 1
        });
        for mark in marks {
            if !out[i].marks.iter().any(|k| k.url == mark.url) {
                out[i].marks.push(mark);
            }
        }
        out[i].files.extend(files);
        out[i].tabs.extend(tabs);
        out[i].tabs.truncate(500);
        out[i].logins.extend(logins);
    };
    let found = |profiles: &[std::path::PathBuf], name: &str| profiles.iter().map(|p| p.join(name)).filter(|f| f.is_file()).collect::<Vec<_>>();
    for (name, dir, flatpak) in CHROMIUM {
        let mut roots = vec![config.join(dir)];
        if !flatpak.is_empty() {
            roots.push(home.join(".var/app").join(flatpak).join("config").join(dir));
        }
        if dir == "chromium" {
            roots.push(home.join("snap/chromium/common/chromium"));
        }
        let all: Vec<_> = roots.iter().flat_map(|r| profiles(r)).collect();
        let marks = all.iter().filter_map(|p| small_file(&p.join("Bookmarks"))).flat_map(|t| chromium_marks(&String::from_utf8_lossy(&t))).collect();
        add(name, marks, found(&all, "History"), vec![], found(&all, "Login Data"));
    }
    for (name, dir) in GECKO {
        let all = profiles(&home.join(dir));
        let marks = all
            .iter()
            .filter_map(|p| std::fs::read_dir(p.join("bookmarkbackups")).ok()?.flatten().map(|e| e.path()).filter(|f| f.extension().is_some_and(|x| x == "jsonlz4")).max())
            .filter_map(|f| mozlz4(&small_file(&f)?))
            .flat_map(|t| gecko_marks(&String::from_utf8_lossy(&t)))
            .collect();
        // Its session store: the copy kept while it runs, or the one written as it quit, the newer.
        let tabs = all
            .iter()
            .filter_map(|p| [p.join("sessionstore-backups/recovery.jsonlz4"), p.join("sessionstore.jsonlz4")].into_iter().filter(|f| f.is_file()).max_by_key(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok()))
            .filter_map(|f| mozlz4(&small_file(&f)?))
            .flat_map(|t| gecko_tabs(&String::from_utf8_lossy(&t)))
            .collect();
        add(name, marks, found(&all, "places.sqlite"), tabs, vec![]);
    }
    out.retain(|f| !f.marks.is_empty() || !f.files.is_empty() || !f.tabs.is_empty() || !f.logins.is_empty());
    out
}

/// A Gecko session store's open tabs, every ordinary window's in order (ImportGeckoTabs.swift):
/// each tab's page the entry it was on, web pages only. With no window open, the last one closed.
fn gecko_tabs(text: &str) -> Vec<(String, String)> {
    let Ok(top) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    let ordinary = |w: &&serde_json::Value| w["isPrivate"] != true && w["isPopup"] != true;
    let mut windows: Vec<&serde_json::Value> = top["windows"].as_array().into_iter().flatten().filter(ordinary).collect();
    if !windows.iter().any(|w| w["tabs"].as_array().is_some_and(|t| !t.is_empty())) {
        windows = top["_closedWindows"].as_array().into_iter().flatten().filter(ordinary).take(1).collect();
    }
    let mut out = vec![];
    for tab in windows.iter().flat_map(|w| w["tabs"].as_array().into_iter().flatten()) {
        let Some(entries) = tab["entries"].as_array().filter(|e| !e.is_empty()) else { continue };
        let at = tab["index"].as_u64().map_or(entries.len(), |i| (i as usize).clamp(1, entries.len())) - 1;
        let Some(url) = entries[at]["url"].as_str().filter(|u| u.starts_with("http://") || u.starts_with("https://")) else { continue };
        out.push((url.to_string(), entries[at]["title"].as_str().unwrap_or("").to_string()));
    }
    out
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

/// Chromium's key on Linux: PBKDF2-HMAC-SHA1 of its secret, salt "saltysalt", one round, 16
/// bytes, which is the first 16 bytes of one HMAC of the salt and block number 1.
fn chromium_key(secret: &[u8]) -> [u8; 16] {
    use sha1::{Digest, Sha1};
    let mut key = [0u8; 64];
    if secret.len() > 64 {
        key[..20].copy_from_slice(&Sha1::digest(secret));
    } else {
        key[..secret.len()].copy_from_slice(secret);
    }
    let pad = |with: u8| key.map(|b| b ^ with);
    let inner = Sha1::new().chain_update(pad(0x36)).chain_update(b"saltysalt\0\0\0\x01").finalize();
    let outer = Sha1::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    outer[..16].try_into().expect("16 of 20 bytes")
}

/// "v10" or "v11", then AES-128-CBC with an IV of sixteen spaces and PKCS#7; newer builds put a
/// hash of the site, 32 bytes, before the password. None when the key isn't the one.
fn chromium_unwrap(blob: &[u8], key: &[u8; 16]) -> Option<String> {
    use aes::cipher::{generic_array::GenericArray, BlockDecrypt, KeyInit};
    let body = blob.strip_prefix(b"v10").or_else(|| blob.strip_prefix(b"v11"))?;
    if body.is_empty() || body.len() % 16 != 0 {
        return None;
    }
    let aes = aes::Aes128::new(GenericArray::from_slice(key));
    let (mut before, mut out) = ([b' '; 16], Vec::with_capacity(body.len()));
    for chunk in body.chunks(16) {
        let mut block = GenericArray::clone_from_slice(chunk);
        aes.decrypt_block(&mut block);
        out.extend(block.iter().zip(before).map(|(a, b)| a ^ b));
        before.copy_from_slice(chunk);
    }
    let pad = *out.last()?;
    if !(1..=16).contains(&pad) || !out.ends_with(&vec![pad; pad as usize]) {
        return None;
    }
    out.truncate(out.len() - pad as usize);
    match String::from_utf8(out) {
        Ok(text) => Some(text),
        Err(e) => String::from_utf8(e.into_bytes().get(32..)?.to_vec()).ok(),
    }
}

/// A profile's history, newest first: Chromium's History or Firefox's places.sqlite, http(s) only.
fn visits(file: &std::path::Path) -> Vec<store::Visit> {
    // Chromium counts microseconds from 1601, Firefox from 1970.
    let (sql, from_1601) = if file.ends_with("places.sqlite") {
        ("SELECT url, title, visit_count, last_visit_date FROM moz_places WHERE hidden = 0 AND visit_count > 0 AND last_visit_date > 0 ORDER BY last_visit_date DESC LIMIT 5000", 0)
    } else {
        ("SELECT url, title, visit_count, last_visit_time FROM urls WHERE hidden = 0 AND visit_count > 0 ORDER BY last_visit_time DESC LIMIT 5000", 11_644_473_600)
    };
    crate::sqlite::read(file, sql).into_iter().filter_map(|row| visit(&row, from_1601)).collect()
}

fn visit(row: &[String], from_1601: u64) -> Option<store::Visit> {
    let [url, title, count, last] = row else { return None };
    (url.starts_with("http://") || url.starts_with("https://")).then_some(())?;
    let last = (last.parse::<u64>().ok()? / 1_000_000).checked_sub(from_1601)?;
    Some(store::Visit { url: url.clone(), title: title.clone(), count: count.parse().unwrap_or(1).max(1), last })
}

/// A folder and the ones in it, as profiles: Default, Profile 1, abcd.default-release, and the
/// folder itself, where Opera keeps its one profile.
fn profiles(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut inside: Vec<_> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    // Default before Profile 1, so a page both keep has the first one's name.
    inside.sort();
    std::iter::once(root.to_path_buf()).chain(inside).collect()
}

/// Read whole, up to 64 MB, as the Mac reads them.
fn small_file(path: &std::path::Path) -> Option<Vec<u8>> {
    (std::fs::metadata(path).ok()?.len() <= 64 << 20).then(|| std::fs::read(path).ok()).flatten()
}

/// A tree of folders and links: Chromium's (name, url) or Firefox's (title, uri), http(s) only.
fn walk(nodes: &serde_json::Value, folder: &str, out: &mut Vec<Bookmark>) {
    for node in nodes.as_array().into_iter().flatten() {
        let name = node.get("name").or(node.get("title")).and_then(|n| n.as_str()).unwrap_or("").trim().replace('/', "-");
        if let Some(kids) = node.get("children") {
            let path = match (folder.is_empty(), name.is_empty()) {
                (_, true) => folder.to_string(),
                (true, false) => name,
                (false, false) => format!("{folder} / {name}"),
            };
            walk(kids, &path, out);
        } else if let Some(url) = node.get("url").or(node.get("uri")).and_then(|u| u.as_str()).filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
            out.push(Bookmark { title: if name.is_empty() { url.to_string() } else { name }, url: url.to_string(), folder: folder.to_string() });
        }
    }
}

/// Chromium's Bookmarks file: the bar at the top, the rest in Other and Mobile, as on the Mac.
fn chromium_marks(text: &str) -> Vec<Bookmark> {
    let Ok(top) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    let mut out = vec![];
    for (key, folder) in [("bookmark_bar", ""), ("other", "Other"), ("synced", "Mobile")] {
        walk(&top["roots"][key]["children"], folder, &mut out);
    }
    out
}

/// Firefox's backup: the toolbar at the top, the menu, Other and Mobile in folders.
fn gecko_marks(text: &str) -> Vec<Bookmark> {
    let Ok(top) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    let mut out = vec![];
    for root in top["children"].as_array().into_iter().flatten() {
        let folder = match root["root"].as_str() {
            Some("toolbarFolder") => "",
            Some("bookmarksMenuFolder") => "Menu",
            Some("unfiledBookmarksFolder") => "Other",
            Some("mobileFolder") => "Mobile",
            _ => root["title"].as_str().unwrap_or(""),
        };
        walk(&root["children"], folder, &mut out);
    }
    out
}

/// Firefox's .jsonlz4: "mozLz40\0", the size unpacked, then one LZ4 block.
fn mozlz4(data: &[u8]) -> Option<Vec<u8>> {
    let size = u32::from_le_bytes(data.strip_prefix(b"mozLz40\0")?.get(..4)?.try_into().ok()?) as usize;
    lz4_block(data.get(12..)?, size.min(256 << 20))
}

fn lz4_block(src: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size);
    let mut i = 0;
    let more = |i: &mut usize, mut n: usize| -> Option<usize> {
        if n == 15 {
            loop {
                let b = *src.get(*i)?;
                *i += 1;
                n += b as usize;
                if b != 255 {
                    break;
                }
            }
        }
        Some(n)
    };
    while i < src.len() {
        let token = src[i];
        i += 1;
        let literals = more(&mut i, (token >> 4) as usize)?;
        out.extend_from_slice(src.get(i..i + literals)?);
        i += literals;
        if i >= src.len() {
            break;
        }
        let offset = u16::from_le_bytes([src[i], *src.get(i + 1)?]) as usize;
        i += 2;
        let length = more(&mut i, (token & 15) as usize)? + 4;
        if offset == 0 || offset > out.len() || out.len() + length > size {
            return None;
        }
        // Byte by byte: a match may overlap what it is copying.
        let start = out.len() - offset;
        for k in 0..length {
            out.push(out[start + k]);
        }
    }
    (out.len() == size).then_some(out)
}

/// Every link in the file, in the folders it was in. Only http(s) links come in.
pub fn import(html: &str) -> Vec<Bookmark> {
    let mut found = Vec::new();
    let mut folders: Vec<String> = Vec::new();
    // A heading names the list that opens after it.
    let mut named: Option<String> = None;
    let lower = html.to_ascii_lowercase();
    let mut at = 0;
    while let Some(start) = lower[at..].find('<').map(|i| at + i) {
        let Some(end) = lower[start..].find('>').map(|i| start + i) else { break };
        let tag = &lower[start + 1..end];
        let name = tag.split(|c: char| c.is_whitespace()).next().unwrap_or("");
        match name {
            "h3" => {
                let close = lower[end..].find("</h3>").map_or(lower.len(), |i| end + i);
                named = Some(unescape(html[end + 1..close].trim()));
                at = close;
                continue;
            }
            "dl" => folders.push(named.take().unwrap_or_default()),
            "/dl" => drop(folders.pop()),
            "a" => {
                let close = lower[end..].find("</a>").map_or(lower.len(), |i| end + i);
                let attrs = &html[start + 1..end];
                let href = attrs.to_ascii_lowercase().find("href=").and_then(|i| {
                    let rest = &attrs[i + 5..];
                    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                    rest[1..].split(quote).next().map(unescape)
                });
                if let Some(url) = href.filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
                    let title = unescape(html[end + 1..close].trim());
                    // The outermost list is the file itself, not a folder.
                    let folder = folders.iter().skip(1).filter(|f| !f.is_empty()).cloned().collect::<Vec<_>>().join(" / ");
                    found.push(Bookmark { title: if title.is_empty() { url.clone() } else { title }, url, folder });
                }
                at = close;
                continue;
            }
            _ => {}
        }
        at = end + 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(title: &str, url: &str, folder: &str) -> Bookmark {
        Bookmark { title: title.into(), url: url.into(), folder: folder.into() }
    }

    #[test]
    fn round_trip() {
        let marks = vec![mark("A & B", "https://a.example/?x=1&y=2", ""), mark("Docs", "https://docs.example/", "Work / Docs"), mark("Mail", "https://mail.example/", "Work"), mark("Top", "https://top.example/", "")];
        let back = import(&export(&marks));
        let mut want: Vec<_> = marks.iter().map(|m| (m.title.clone(), m.url.clone(), m.folder.clone())).collect();
        let mut got: Vec<_> = back.iter().map(|m| (m.title.clone(), m.url.clone(), m.folder.clone())).collect();
        want.sort();
        got.sort();
        assert_eq!(want, got);
    }

    #[test]
    fn from_another_browser() {
        let chrome = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<DL><p>
    <DT><H3 ADD_DATE="1" PERSONAL_TOOLBAR_FOLDER="true">Bookmarks bar</H3>
    <DL><p>
        <DT><A HREF="https://example.com/" ADD_DATE="2" ICON="data:x">Example</A>
        <DT><A HREF="javascript:alert(1)">Bookmarklet</A>
    </DL><p>
    <DT><A HREF='https://loose.example/'>Loose</A>
</DL><p>"#;
        let got = import(chrome);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].url.as_str(), got[0].folder.as_str()), ("https://example.com/", "Bookmarks bar"));
        assert_eq!((got[1].title.as_str(), got[1].folder.as_str()), ("Loose", ""));
    }

    #[test]
    fn chromium_passwords() {
        // Made with Python's pbkdf2_hmac and openssl enc -aes-128-cbc.
        assert_eq!(chromium_key(b"peanuts"), unhex("fd621fe5a2b402539dfa147ca9272778").unwrap()[..]);
        let key = chromium_key(b"peanuts");
        let v10 = [&b"v10"[..], &unhex("58186cf88abd515a1cd36afe2d4d93ca").unwrap()].concat();
        assert_eq!(chromium_unwrap(&v10, &key).as_deref(), Some("hunter2"));
        // A site's hash before the password, under a keyring's secret; the wrong key reads nothing.
        let v11 = [&b"v11"[..], &unhex("61bda1d60045cf44b340eb0c1b6850b8200bc4b1ecea1151e7c1ed332bf0396b4e111d064dcc5c737703359d81442038").unwrap()].concat();
        assert_eq!(chromium_unwrap(&v11, &chromium_key(b"c2VjcmV0LWtleQ==")).as_deref(), Some("pässwörd"));
        assert_eq!(chromium_unwrap(&v11, &key), None);
        assert_eq!(chromium_unwrap(b"hunter2", &key), None);
    }

    #[test]
    fn profiles_read_directly() {
        // "hello", then "abc" and a match 3 back, 6 long, overlapping what it copies.
        assert_eq!(lz4_block(b"\x50hello", 5).as_deref(), Some(&b"hello"[..]));
        assert_eq!(lz4_block(b"\x32abc\x03\x00", 9).as_deref(), Some(&b"abcabcabc"[..]));
        assert_eq!(lz4_block(b"\x32abc\x09\x00", 9), None);
        let packed = [&b"mozLz40\0"[..], &5u32.to_le_bytes(), b"\x50hello"].concat();
        assert_eq!(mozlz4(&packed).as_deref(), Some(&b"hello"[..]));

        let chrome = r#"{"roots":{"bookmark_bar":{"children":[{"type":"url","name":"A","url":"https://a.example/"},{"type":"folder","name":"News/Daily","children":[{"type":"url","name":"","url":"https://b.example/"},{"type":"url","name":"JS","url":"javascript:void 0"}]}]},"other":{"children":[{"type":"url","name":"C","url":"http://c.example/"}]},"synced":{"children":[]}}}"#;
        let got: Vec<_> = chromium_marks(chrome).into_iter().map(|m| (m.title, m.folder)).collect();
        assert_eq!(got, [("A".into(), "".into()), ("https://b.example/".into(), "News-Daily".into()), ("C".into(), "Other".into())]);

        let firefox = r#"{"children":[{"root":"toolbarFolder","children":[{"type":"text/x-moz-place","title":"T","uri":"https://t.example/"}]},{"root":"bookmarksMenuFolder","children":[{"type":"text/x-moz-place-container","title":"Work","children":[{"type":"text/x-moz-place","title":"W","uri":"https://w.example/"}]},{"type":"text/x-moz-place-separator"}]}]}"#;
        let got: Vec<_> = gecko_marks(firefox).into_iter().map(|m| (m.title, m.folder)).collect();
        assert_eq!(got, [("T".to_string(), "".to_string()), ("W".into(), "Menu / Work".into())]);

        let session = r#"{"windows":[{"tabs":[{"entries":[{"url":"https://a.example/","title":"A"},{"url":"https://b.example/","title":"B"}],"index":1},{"entries":[{"url":"about:blank"}],"index":1},{"entries":[{"url":"https://c.example/","title":"C"}]}]},{"isPrivate":true,"tabs":[{"entries":[{"url":"https://secret.example/"}],"index":1}]}]}"#;
        assert_eq!(gecko_tabs(session), [("https://a.example/".to_string(), "A".to_string()), ("https://c.example/".into(), "C".into())]);
        let closed = r#"{"windows":[{"tabs":[]}],"_closedWindows":[{"tabs":[{"entries":[{"url":"https://d.example/","title":"D"}],"index":9}]}]}"#;
        assert_eq!(gecko_tabs(closed), [("https://d.example/".to_string(), "D".to_string())]);

        let row = |u: &str, t: &str| [u, "T", "2", t].map(String::from);
        // 2026-01-01 00:00:00 UTC, as Chromium and Firefox write it.
        assert_eq!(visit(&row("https://a.example/", "13411699200000000"), 11_644_473_600).map(|v| (v.last, v.count)), Some((1_767_225_600, 2)));
        assert_eq!(visit(&row("https://a.example/", "1767225600000000"), 0).map(|v| v.last), Some(1_767_225_600));
        assert!(visit(&row("file:///etc/passwd", "1767225600000000"), 0).is_none());
        assert!(visit(&row("https://a.example/", "5"), 11_644_473_600).is_none());
    }
}
