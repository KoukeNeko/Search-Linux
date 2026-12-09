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
                let found = import(&String::from_utf8_lossy(&bytes));
                let added = {
                    let mut marks = b.bookmarks.borrow_mut();
                    let before = marks.len();
                    for mark in found {
                        if !marks.iter().any(|k| k.url == mark.url) {
                            marks.push(mark);
                        }
                    }
                    marks.len() - before
                };
                b.bookmarks_changed();
                b.toast(&match added {
                    0 => "No new bookmarks in the file".to_string(),
                    1 => "1 bookmark imported".to_string(),
                    n => format!("{n} bookmarks imported"),
                });
            });
        });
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
}
