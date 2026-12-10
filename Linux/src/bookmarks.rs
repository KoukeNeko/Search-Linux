//! Bookmarks to and from the HTML file every browser reads and writes
//! (the Netscape format: Chrome, Firefox, Safari, and the Mac app's BookmarksExport.swift).

use crate::{address, store, store::Bookmark, Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;

impl Browser {
    /// Written down, and the Bookmarks menu shows them as they are now.
    pub fn bookmarks_changed(&self) {
        let marks = self.bookmarks.borrow();
        store::write("bookmarks.json", &*marks);
        crate::syncing::changed();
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
            self.bookmarks.borrow_mut().insert(0, Bookmark { id: String::new(), title: page.title().into(), url: url.clone(), folder: String::new() });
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

    /// Bookmarks › Bookmark All Tabs…: the window's tabs as they are now, in a new folder of the name
    /// you give, at the top or inside a folder there is. An agent's tabs are left out.
    pub fn bookmark_all_tabs(self: &Rc<Self>) {
        let pages: Vec<Bookmark> = self.pages().iter().filter(|p| !crate::agent::is_agents(p)).map(|p| Bookmark { id: String::new(), title: p.title().into(), url: self.url(p), folder: String::new() }).filter(|k| !k.url.is_empty()).collect();
        if pages.is_empty() {
            return self.toast("No tabs to bookmark");
        }
        // Every folder there is, a folder inside another under its own path.
        let mut places: Vec<String> = self.bookmarks.borrow().iter().filter(|k| !k.folder.is_empty()).flat_map(|k| {
            let parts: Vec<&str> = k.folder.split(" / ").collect();
            (1..=parts.len()).map(move |n| parts[..n].join(" / ")).collect::<Vec<_>>()
        }).collect();
        places.sort();
        places.dedup();
        places.insert(0, "Top Level".into());
        let name = adw::EntryRow::builder().title("Folder name").text("Open Tabs").activates_default(true).build();
        let place = adw::ComboRow::builder().title("Save in").model(&gtk::StringList::new(&places.iter().map(String::as_str).collect::<Vec<_>>())).build();
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        rows.append(&name);
        rows.append(&place);
        let count = if pages.len() == 1 { "Save 1 tab in a new folder.".to_string() } else { format!("Save {} tabs in a new folder.", pages.len()) };
        let dialog = adw::AlertDialog::builder().heading("Bookmark All Tabs").body(count).extra_child(&rows).focus_widget(&name).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("save"), move |_, _| {
            let named = name.text().trim().to_string();
            if named.is_empty() {
                return;
            }
            let folder = match place.selected() {
                0 => named,
                at => format!("{} / {named}", places[at as usize]),
            };
            b.bookmarks.borrow_mut().extend(pages.iter().cloned().map(|k| Bookmark { folder: folder.clone(), ..k }));
            b.bookmarks_changed();
            b.toast(&format!("Bookmarked in {folder}"));
        });
        dialog.present(Some(&self.window));
    }

    /// The Bookmarks panel's New Bookmark…: an address typed, with a name, kept before visiting it;
    /// one kept already stays as it is. What isn't an address is asked again, saying so.
    pub fn new_bookmark(self: &Rc<Self>, title: &str, typed: &str, invalid: bool) {
        let name = adw::EntryRow::builder().title("Name (optional)").text(title).activates_default(true).build();
        let place = adw::EntryRow::builder().title("Address").text(typed).activates_default(true).build();
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        rows.append(&name);
        rows.append(&place);
        let dialog = adw::AlertDialog::builder().heading("New Bookmark").extra_child(&rows).focus_widget(if invalid { &place } else { &name }).build();
        if invalid {
            dialog.set_body("Enter an address Search can open, such as https://example.com.");
        }
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("save"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("save"), move |_, _| {
            let (title, typed) = (name.text().trim().to_string(), place.text().trim().to_string());
            let Some(url) = address::url(&typed).filter(|u| !u.starts_with("http") || address::site(u).is_some()) else {
                let b = b.clone();
                glib::idle_add_local_once(move || b.new_bookmark(&title, &typed, true));
                return;
            };
            if !b.bookmarks.borrow().iter().any(|k| k.url == url) {
                b.bookmarks.borrow_mut().insert(0, Bookmark { id: String::new(), title: if title.is_empty() { address::pretty(&url) } else { title }, url, folder: String::new() });
                b.bookmarks_changed();
            }
            b.show_bookmarks();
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
    fn add_bookmarks(&self, found: Vec<Bookmark>, visits: Vec<store::Visit>, tabs: &[Tab], from: &str) {
        for (url, title, pinned) in tabs {
            let page = self.add_page(url, Some(title), false, None);
            if *pinned {
                self.tabs.set_page_pinned(&page, true);
            }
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

    /// Another browser's saved passwords into the keyring, under Search's own name (Import.swift):
    /// a Chromium one's "v11" passwords are locked with its Safe Storage secret, asked of the
    /// keyring and of KWallet once; a Firefox one's with the key in its key4.db.
    fn import_browser_passwords(self: &Rc<Self>, files: &[std::path::PathBuf]) {
        let (mut logins, mut unread, mut primary) = (vec![], 0, false);
        for file in files.iter().filter(|f| f.ends_with("logins.json")) {
            match crate::logins::firefox(file) {
                Ok((found, missed)) => {
                    logins.extend(found);
                    unread += missed;
                }
                Err(locked) => primary |= locked,
            }
        }
        let rows: Vec<_> = files.iter().filter(|f| f.ends_with("Login Data")).flat_map(|f| crate::logins::chromium_rows(f)).collect();
        if rows.is_empty() && logins.is_empty() {
            if primary {
                self.toast("A primary password keeps its passwords: export them from it as a CSV file and import that");
            }
            return;
        }
        let locked = rows.iter().any(|(_, _, blob)| blob.starts_with(b"v11"));
        let b = self.clone();
        let go = move |secrets: Vec<String>| {
            let (found, missed) = crate::logins::chromium(rows, &secrets);
            logins.extend(found);
            let (mut seen, total) = (std::collections::HashSet::new(), logins.len() + unread + missed);
            // The same user on a site twice is kept once.
            logins.retain(|(site, user, _)| seen.insert((site.clone(), user.clone())));
            let unread = total - logins.len();
            logins.reverse();
            b.save_imported(logins, 0, unread);
        };
        if locked {
            // The keyring's, and KDE's wallet's: a Chromium on KDE keeps its key there.
            crate::secrets::foreign(&["chrome_libsecret_os_crypt_password_v2", "chrome_libsecret_os_crypt_password_v1"], move |mut keys| {
                crate::secrets::kwallet(move |more| {
                    keys.extend(more);
                    go(keys);
                });
            });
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
                b.import_browser_passwords(&found.logins);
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
    pub tabs: Vec<Tab>,
    /// Saved passwords, read when imported: a Chromium browser's "Login Data" files, a Firefox
    /// one's logins.json.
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
    let mut add = |name: &str, marks: Vec<Bookmark>, files: Vec<std::path::PathBuf>, tabs: Vec<Tab>, logins: Vec<std::path::PathBuf>| {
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
        let tabs = all.iter().filter_map(|p| chromium_session(p)).flat_map(|d| chromium_tabs(&d)).collect();
        add(name, marks, found(&all, "History"), tabs, found(&all, "Login Data"));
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
        // Its passwords where the key database is beside them.
        let logins = all.iter().filter(|p| p.join("key4.db").is_file()).map(|p| p.join("logins.json")).filter(|f| f.is_file()).collect();
        add(name, marks, found(&all, "places.sqlite"), tabs, logins);
    }
    out.retain(|f| !f.marks.is_empty() || !f.files.is_empty() || !f.tabs.is_empty() || !f.logins.is_empty());
    out
}

/// A Gecko session store's open tabs, every ordinary window's in order (ImportGeckoTabs.swift):
/// each tab's page the entry it was on, web pages only. With no window open, the last one closed.
fn gecko_tabs(text: &str) -> Vec<Tab> {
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
        out.push((url.to_string(), entries[at]["title"].as_str().unwrap_or("").to_string(), tab["pinned"] == true));
    }
    out
}

/// Bytes a frame at a time, little-endian (ImportSession.swift's Cursor); a read past the end is None.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(taken)
    }
    fn skip(&mut self, n: usize) {
        self.0 = &self.0[n.min(self.0.len())..];
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.bytes(2)?.try_into().ok()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.bytes(4)?.try_into().ok()?))
    }
    /// A pickle string: a byte count, the bytes, padding to four.
    fn utf8(&mut self) -> Option<String> {
        let n = usize::try_from(self.i32()?).ok()?;
        let text = String::from_utf8_lossy(self.bytes(n)?).into_owned();
        self.skip((4 - n % 4) % 4);
        Some(text)
    }
    /// A pickle string16: a count of UTF-16LE units, padding to four.
    fn utf16(&mut self) -> Option<String> {
        let n = usize::try_from(self.i32()?).ok()?.checked_mul(2)?;
        let units: Vec<u16> = self.bytes(n)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        self.skip((4 - n % 4) % 4);
        Some(String::from_utf16_lossy(&units))
    }
}

/// An imported open tab: its address, title, and whether it was pinned there.
pub type Tab = (String, String, bool);

/// A Chromium session file's open tabs (SNSS, the Mac's ImportSession.swift): "SNSS", a version,
/// then frames of a size, a command and its bytes, appended as the browser goes. Each ordinary
/// window's tabs in order, each on the page it was showing, web pages only, its pin kept.
// shortcut: a tab group's tabs come as plain tabs; Search here has no tab groups to put them in.
fn chromium_tabs(data: &[u8]) -> Vec<Tab> {
    use std::collections::{BTreeMap, HashMap};
    let mut file = Cursor(data);
    if file.bytes(4) != Some(b"SNSS") || !matches!(file.i32(), Some(1 | 3)) {
        return vec![];
    }
    let (mut window_of, mut window_order, mut window_type) = (HashMap::<i32, i32>::new(), Vec::<i32>::new(), HashMap::<i32, i32>::new());
    let (mut index, mut seen, mut selected) = (HashMap::<i32, i32>::new(), HashMap::<i32, usize>::new(), HashMap::<i32, i32>::new());
    let mut entries: HashMap<i32, BTreeMap<i32, (String, String)>> = HashMap::new();
    let mut pinned = std::collections::HashSet::<i32>::new();
    let note = |seen: &mut HashMap<i32, usize>, tab: i32| {
        let n = seen.len();
        seen.entry(tab).or_insert(n);
    };
    while let Some(size) = file.u16() {
        let Some(body) = (size >= 1).then(|| file.bytes(size as usize)).flatten() else { break };
        let mut frame = Cursor(&body[1..]);
        match body[0] {
            0 => {
                if let (Some(window), Some(tab)) = (frame.i32(), frame.i32()) {
                    window_of.insert(tab, window);
                    if !window_order.contains(&window) {
                        window_order.push(window);
                    }
                    note(&mut seen, tab);
                }
            }
            2 | 7 => {
                if let (Some(tab), Some(at)) = (frame.i32(), frame.i32()) {
                    if body[0] == 2 { index.insert(tab, at) } else { selected.insert(tab, at) };
                    note(&mut seen, tab);
                }
            }
            // A pickle: its size, the tab, the entry's index, its address and title, then state not needed.
            6 => {
                frame.skip(4);
                if let (Some(tab), Some(at), Some(url), Some(title)) = (frame.i32(), frame.i32(), frame.utf8(), frame.utf16()) {
                    entries.entry(tab).or_default().insert(at, (url, title));
                    note(&mut seen, tab);
                }
            }
            9 => {
                if let (Some(window), Some(kind)) = (frame.i32(), frame.i32()) {
                    window_type.insert(window, kind);
                    if !window_order.contains(&window) {
                        window_order.push(window);
                    }
                }
            }
            // The tab, and whether it is pinned.
            12 => {
                if let (Some(tab), Some(&[state])) = (frame.i32(), frame.bytes(1)) {
                    if state != 0 { pinned.insert(tab) } else { pinned.remove(&tab) };
                    note(&mut seen, tab);
                }
            }
            16 => {
                if let Some(tab) = frame.i32() {
                    window_of.remove(&tab);
                    pinned.remove(&tab);
                }
            }
            17 => {
                if let Some(window) = frame.i32() {
                    window_type.remove(&window);
                    window_of.retain(|_, w| *w != window);
                }
            }
            // Entries [at, at + count) gone, and the ones after them moved down by count.
            24 => {
                if let (Some(tab), Some(at), Some(count)) = (frame.i32(), frame.i32(), frame.i32()) {
                    if at < 0 || count <= 0 {
                        continue;
                    }
                    let moved = |i: i32| if i < at { Some(i) } else if i64::from(i) >= i64::from(at) + i64::from(count) { Some(i - count) } else { None };
                    if let Some(navs) = entries.get_mut(&tab) {
                        *navs = std::mem::take(navs).into_iter().filter_map(|(i, e)| Some((moved(i)?, e))).collect();
                    }
                    if let Some(current) = selected.get(&tab).copied() {
                        match moved(current).or((at > 0).then(|| at - 1)) {
                            Some(to) => selected.insert(tab, to),
                            None => selected.remove(&tab),
                        };
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    // Popups, apps and devtools aren't tabs to keep; a window never given a type is a normal one.
    for window in window_order.into_iter().filter(|w| window_type.get(w).is_none_or(|t| *t == 0)) {
        let mut tabs: Vec<i32> = window_of.iter().filter(|(_, w)| **w == window).map(|(t, _)| *t).collect();
        tabs.sort_by_key(|t| (index.get(t).copied().unwrap_or(i32::MAX), seen.get(t).copied().unwrap_or(0)));
        for tab in tabs {
            let Some(navs) = entries.get(&tab).filter(|n| !n.is_empty()) else { continue };
            let at = selected.get(&tab).filter(|i| navs.contains_key(i)).or(navs.keys().next_back());
            let Some((url, title)) = at.and_then(|i| navs.get(i)) else { continue };
            if url.starts_with("http://") || url.starts_with("https://") {
                out.push((url.clone(), title.trim().chars().take(300).collect(), pinned.contains(&tab)));
            }
        }
    }
    out
}

/// The newest Sessions/Session_* of a Chromium profile, or the older "Current Session" beside it.
fn chromium_session(profile: &std::path::Path) -> Option<Vec<u8>> {
    let newest = std::fs::read_dir(profile.join("Sessions"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("Session_"))
        .filter_map(|e| Some((e.metadata().ok().filter(|m| m.is_file())?.modified().ok()?, e.path())))
        .max();
    small_file(&newest.map_or_else(|| profile.join("Current Session"), |(_, path)| path))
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
            out.push(Bookmark { id: String::new(), title: if name.is_empty() { url.to_string() } else { name }, url: url.to_string(), folder: folder.to_string() });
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
                if let Some(url) = href.and_then(|u| web_address(&u)) {
                    let title = unescape(html[end + 1..close].trim());
                    // The outermost list is the file itself, not a folder.
                    let folder = folders.iter().skip(1).filter(|f| !f.is_empty()).cloned().collect::<Vec<_>>().join(" / ");
                    found.push(Bookmark { id: String::new(), title: if title.is_empty() { url.clone() } else { title }, url, folder });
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

/// An http or https address however its scheme is written (HTTP://), the scheme lowercased and
/// the rest as written (the Mac's import); None for any other.
fn web_address(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    (scheme == "http" || scheme == "https").then(|| format!("{scheme}://{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes_in_any_case() {
        assert_eq!(web_address("HTTP://Example.com/A").as_deref(), Some("http://Example.com/A"));
        assert_eq!(web_address("HttpS://x.org").as_deref(), Some("https://x.org"));
        assert_eq!(web_address("javascript:alert(1)"), None);
        assert_eq!(web_address("ftp://x.org"), None);
        assert_eq!(import("<DL><p><DT><A HREF=\"HTTPS://Upper.example/\">Up</A></DL>")[0].url, "https://Upper.example/");
    }

    fn mark(title: &str, url: &str, folder: &str) -> Bookmark {
        Bookmark { id: String::new(), title: title.into(), url: url.into(), folder: folder.into() }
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
    fn chromium_sessions() {
        let int = |n: i32| n.to_le_bytes().to_vec();
        let frame = |id: u8, body: Vec<u8>| [((body.len() + 1) as u16).to_le_bytes().to_vec(), vec![id], body].concat();
        let pad = |b: Vec<u8>| {
            let n = b.len();
            [b, vec![0; (4 - n % 4) % 4]].concat()
        };
        let nav = |tab: i32, at: i32, url: &str, title: &str| {
            let title16: Vec<u8> = title.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let pickle = [int(tab), int(at), int(url.len() as i32), pad(url.as_bytes().to_vec()), int(title.encode_utf16().count() as i32), pad(title16)].concat();
            frame(6, [int(pickle.len() as i32), pickle].concat())
        };
        let file = [
            b"SNSS".to_vec(),
            int(3),
            // Two tabs in window 1, the second standing first.
            frame(0, [int(1), int(10)].concat()),
            frame(0, [int(1), int(11)].concat()),
            frame(2, [int(10), int(1)].concat()),
            frame(2, [int(11), int(0)].concat()),
            nav(10, 0, "https://a.test/", " Ä "),
            nav(11, 0, "https://old.test/", "Old"),
            nav(11, 1, "https://gone.test/", "Gone"),
            nav(11, 2, "https://b.test/", "B"),
            frame(7, [int(11), int(2)].concat()),
            // a.test pinned, as Chromium writes it: the tab, a bool, padding.
            frame(12, [int(10), vec![1, 0, 0, 0]].concat()),
            // Entry 1 pruned: b.test moves to 1, and the selected one with it.
            frame(24, [int(11), int(1), int(1)].concat()),
            // A closed tab, and a popup window's tab.
            frame(0, [int(1), int(12)].concat()),
            nav(12, 0, "https://closed.test/", "C"),
            frame(16, int(12)),
            frame(9, [int(2), int(1)].concat()),
            frame(0, [int(2), int(13)].concat()),
            nav(13, 0, "https://popup.test/", "P"),
            // A torn frame at the end.
            vec![9, 0, 6],
        ]
        .concat();
        assert_eq!(chromium_tabs(&file), vec![("https://b.test/".into(), "B".into(), false), ("https://a.test/".into(), "Ä".into(), true)]);
        assert!(chromium_tabs(b"SNSS\x02\0\0\0").is_empty());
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

        let session = r#"{"windows":[{"tabs":[{"entries":[{"url":"https://a.example/","title":"A"},{"url":"https://b.example/","title":"B"}],"index":1,"pinned":true},{"entries":[{"url":"about:blank"}],"index":1},{"entries":[{"url":"https://c.example/","title":"C"}]}]},{"isPrivate":true,"tabs":[{"entries":[{"url":"https://secret.example/"}],"index":1}]}]}"#;
        assert_eq!(gecko_tabs(session), [("https://a.example/".to_string(), "A".to_string(), true), ("https://c.example/".into(), "C".into(), false)]);
        let closed = r#"{"windows":[{"tabs":[]}],"_closedWindows":[{"tabs":[{"entries":[{"url":"https://d.example/","title":"D"}],"index":9}]}]}"#;
        assert_eq!(gecko_tabs(closed), [("https://d.example/".to_string(), "D".to_string(), false)]);

        let row = |u: &str, t: &str| [u, "T", "2", t].map(String::from);
        // 2026-01-01 00:00:00 UTC, as Chromium and Firefox write it.
        assert_eq!(visit(&row("https://a.example/", "13411699200000000"), 11_644_473_600).map(|v| (v.last, v.count)), Some((1_767_225_600, 2)));
        assert_eq!(visit(&row("https://a.example/", "1767225600000000"), 0).map(|v| v.last), Some(1_767_225_600));
        assert!(visit(&row("file:///etc/passwd", "1767225600000000"), 0).is_none());
        assert!(visit(&row("https://a.example/", "5"), 11_644_473_600).is_none());
    }
}
