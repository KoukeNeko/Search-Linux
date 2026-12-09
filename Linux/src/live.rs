//! Live folders (the Mac's LiveFolders, as Arc's): a folder filled from a web feed, a blog's
//! RSS or a repository's releases.atom, rather than by hand. It holds the feed's latest posts,
//! each a line that opens its page in a new tab. Fetched when made, a little after launch,
//! every half hour, and on Refresh, on a session that sends no cookies; a fetch that fails keeps
//! the posts the folder had, and its tooltip says so. Kept in live-folders.json.
//! shortcut: one list at the foot of the sidebar for every space; per space when asked.

use crate::{store, Browser};
use adw::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use soup::prelude::*;
use std::{cell::RefCell, collections::HashSet, rc::Rc};

/// Arc keeps a live folder short; a sidebar 260 wide wants it so.
const MOST: usize = 12;
const EVERY: u32 = 30 * 60;
const MAX_BYTES: usize = 2_000_000;
const FILE: &str = "live-folders.json";

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Live {
    pub name: String,
    pub feed: String,
    pub items: Vec<Post>,
    #[serde(default)]
    pub open: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
pub struct Post {
    pub title: String,
    pub link: String,
}

/// What a row of the list does when clicked.
enum Act {
    Toggle(usize),
    Open(String),
}

thread_local! {
    static FOLDERS: RefCell<Vec<Live>> = RefCell::new(store::read(FILE));
    /// Feeds whose last fetch failed.
    static FAILED: RefCell<HashSet<String>> = RefCell::default();
    /// The list at the foot of the sidebar, and what each of its rows does.
    static LIST: RefCell<Option<(gtk::ListBox, Vec<Act>)>> = RefCell::default();
}

impl Browser {
    /// The list under the tabs, its menu's actions, and the fetches to come.
    pub fn live_setup(self: &Rc<Self>) {
        let Some(column) = self.list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() else { return };
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["navigation-sidebar"]).build();
        column.set_child(gtk::Widget::NONE);
        let both = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        both.append(&self.list);
        both.append(&list);
        column.set_child(Some(&both));
        let b = self.clone();
        list.connect_row_activated(move |_, row| {
            let act = LIST.with_borrow(|l| {
                l.as_ref().and_then(|(_, acts)| match acts.get(row.index() as usize) {
                    Some(Act::Toggle(i)) => Some(Act::Toggle(*i)),
                    Some(Act::Open(link)) => Some(Act::Open(link.clone())),
                    None => None,
                })
            });
            match act {
                Some(Act::Toggle(i)) => {
                    FOLDERS.with_borrow_mut(|f| f[i].open = !f[i].open);
                    b.live_changed();
                }
                Some(Act::Open(link)) => drop(b.new_tab(&link, false)),
                None => {}
            }
        });
        LIST.set(Some((list, vec![])));
        for (name, run) in [("live-refresh", Browser::live_refresh as fn(&Rc<Browser>, &str)), ("live-remove", Browser::live_remove)] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let b = self.clone();
            action.connect_activate(move |_, feed| run(&b, &feed.and_then(|f| f.str().map(String::from)).unwrap_or_default()));
            self.window.add_action(&action);
        }
        self.live_draw();
        let b = self.clone();
        glib::timeout_add_seconds_local_once(5, move || b.live_refresh_all());
        let b = self.clone();
        glib::timeout_add_seconds_local(EVERY, move || {
            b.live_refresh_all();
            glib::ControlFlow::Continue
        });
    }

    fn live_changed(self: &Rc<Self>) {
        FOLDERS.with_borrow(|f| store::write(FILE, f));
        self.live_draw();
    }

    fn live_draw(self: &Rc<Self>) {
        LIST.with_borrow_mut(|place| {
            let Some((list, acts)) = place else { return };
            list.remove_all();
            acts.clear();
            FOLDERS.with_borrow(|folders| {
                for (i, folder) in folders.iter().enumerate() {
                    let line = gtk::Box::builder().spacing(8).build();
                    line.append(&gtk::Image::from_icon_name("application-rss+xml-symbolic"));
                    line.append(&gtk::Label::builder().label(&folder.name).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build());
                    line.append(&gtk::Image::from_icon_name(if folder.open { "pan-down-symbolic" } else { "pan-end-symbolic" }));
                    let failed = FAILED.with_borrow(|f| f.contains(&folder.feed));
                    let tip = if failed { format!("{}\nCouldn't be fetched the last time; these are the posts it had.", folder.feed) } else { folder.feed.clone() };
                    let row = gtk::ListBoxRow::builder().child(&line).tooltip_text(tip).build();
                    self.live_menu(&row, &folder.feed);
                    list.append(&row);
                    acts.push(Act::Toggle(i));
                    for post in folder.items.iter().filter(|_| folder.open) {
                        let label = gtk::Label::builder().label(&post.title).xalign(0.0).margin_start(24).ellipsize(gtk::pango::EllipsizeMode::End).build();
                        list.append(&gtk::ListBoxRow::builder().child(&label).tooltip_text(&post.link).build());
                        acts.push(Act::Open(post.link.clone()));
                    }
                }
            });
        });
    }

    /// A folder's right-click: Refresh, Delete.
    fn live_menu(&self, row: &gtk::ListBoxRow, feed: &str) {
        let menu = gio::Menu::new();
        let item = |label: &str, action: &str| gio::MenuItem::new(Some(label), Some(&gio::Action::print_detailed_name(action, Some(&feed.to_variant()))));
        menu.append_item(&item("Refresh", "win.live-refresh"));
        menu.append_item(&item("Delete Live Folder", "win.live-remove"));
        let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
        let r = row.clone();
        click.connect_pressed(move |click, _, x, y| {
            click.set_state(gtk::EventSequenceState::Claimed);
            let popover = gtk::PopoverMenu::builder().menu_model(&menu).has_arrow(false).halign(gtk::Align::Start).build();
            popover.set_parent(&r);
            popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.connect_closed(|p| {
                let p = p.clone();
                glib::idle_add_local_once(move || p.unparent());
            });
            popover.popup();
        });
        row.add_controller(click);
    }

    /// New Live Folder…: a feed's address, or a site's that points to one.
    pub fn live_new(self: &Rc<Self>) {
        let entry = adw::EntryRow::builder().title("Feed or site address").activates_default(true).build();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.append(&entry);
        let dialog = adw::AlertDialog::builder()
            .heading("New Live Folder")
            .body("Its latest posts fill the folder, kept fresh every half hour.")
            .extra_child(&list)
            .focus_widget(&entry)
            .build();
        dialog.add_responses(&[("cancel", "Cancel"), ("add", "Add")]);
        dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("add"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("add"), move |_, _| {
            let Some(url) = address(&entry.text()) else { return b.toast("That isn't a web address") };
            let b2 = b.clone();
            b.live_fetch(&url, move |read| match read {
                Ok((name, feed, items)) => {
                    FOLDERS.with_borrow_mut(|f| f.push(Live { name, feed, items, open: true }));
                    b2.live_changed();
                }
                Err(why) => b2.toast(&why),
            });
        });
        dialog.present(Some(&self.window));
    }

    fn live_refresh_all(self: &Rc<Self>) {
        for feed in FOLDERS.with_borrow(|f| f.iter().map(|l| l.feed.clone()).collect::<Vec<_>>()) {
            self.live_refresh(&feed);
        }
    }

    fn live_refresh(self: &Rc<Self>, feed: &str) {
        let (b, feed) = (self.clone(), feed.to_string());
        self.live_fetch(&feed.clone(), move |read| {
            match read {
                Ok((_, _, items)) => {
                    FAILED.with_borrow_mut(|f| f.remove(&feed));
                    FOLDERS.with_borrow_mut(|f| f.iter_mut().filter(|l| l.feed == feed).for_each(|l| l.items = items.clone()));
                }
                Err(_) => drop(FAILED.with_borrow_mut(|f| f.insert(feed.clone()))),
            }
            b.live_changed();
        });
    }

    fn live_remove(self: &Rc<Self>, feed: &str) {
        FOLDERS.with_borrow_mut(|f| f.retain(|l| l.feed != feed));
        self.live_changed();
    }

    /// The feed at `url`, or the feed that page points to: (its name, its address, its posts).
    fn live_fetch(&self, url: &str, done: impl FnOnce(Result<(String, String, Vec<Post>), String>) + 'static) {
        let url = url.to_string();
        get(&url.clone(), move |body| {
            let Some(body) = body else { return done(Err(format!("{url} couldn't be reached"))) };
            if let Some((name, items)) = parse(&body, &url) {
                return done(Ok((name, url, items)));
            }
            let Some(found) = discover(&body, &url).filter(|f| *f != url) else { return done(Err(format!("There's no RSS or Atom feed at {url}"))) };
            get(&found.clone(), move |body| match body.as_deref().and_then(|b| parse(b, &found)) {
                Some((name, items)) => done(Ok((name, found, items))),
                None => done(Err(format!("There's no RSS or Atom feed at {url}"))),
            });
        });
    }
}

/// A plain GET on a session of its own: no cookies, no sign-in, 15 seconds, 2 MB at most.
fn get(url: &str, done: impl FnOnce(Option<String>) + 'static) {
    let session = crate::proxy::session();
    session.set_timeout(15);
    let Ok(message) = soup::Message::new("GET", url) else { return done(None) };
    if let Some(headers) = message.request_headers() {
        headers.append("Accept", "application/rss+xml, application/atom+xml, application/xml;q=0.9, text/xml;q=0.9, text/html;q=0.5, */*;q=0.1");
    }
    let m = message.clone();
    session.send_and_read_async(&message, glib::Priority::LOW, crate::NO_CANCEL, move |got| {
        let body = got.ok().filter(|b| m.status() == soup::Status::Ok && b.len() <= MAX_BYTES);
        done(body.map(|b| String::from_utf8_lossy(&b).into_owned()));
    });
}

/// What was typed, as an address: a bare `example.com/feed` is https.
fn address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.contains(' ') {
        return None;
    }
    let full = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    let uri = glib::Uri::parse(&full, glib::UriFlags::NONE).ok()?;
    (matches!(uri.scheme().as_str(), "http" | "https") && uri.host().is_some_and(|h| !h.is_empty())).then_some(full)
}

/// An RSS or Atom feed's name and its latest posts, links made whole against `base`.
/// shortcut: read by searching for its tags, not as XML; a feed that nests them oddly reads oddly.
fn parse(text: &str, base: &str) -> Option<(String, Vec<Post>)> {
    let head = &text[..text.len().min(4096)];
    let atom = head.contains("<feed");
    if !atom && !head.contains("<rss") && !head.contains("<rdf:RDF") {
        return None;
    }
    let tag = if atom { "entry" } else { "item" };
    let first = find_tag(text, tag).unwrap_or(text.len());
    let name = inner(&text[..first], "title").unwrap_or_default();
    let mut items = vec![];
    let mut rest = &text[first..];
    while let Some(start) = find_tag(rest, tag) {
        let end = rest[start..].find(&format!("</{tag}>")).map_or(rest.len(), |e| start + e);
        let block = &rest[start..end];
        rest = &rest[end..];
        let link = if atom { atom_link(block) } else { inner(block, "link").filter(|l| !l.is_empty()).or_else(|| inner(block, "guid")) };
        let Some(link) = link.and_then(|l| whole(base, &l)) else { continue };
        let title = inner(block, "title").filter(|t| !t.is_empty()).unwrap_or_else(|| link.clone());
        items.push(Post { title, link });
        if items.len() == MOST || rest.is_empty() {
            break;
        }
    }
    Some((if name.is_empty() { base.to_string() } else { name }, items))
}

/// Where `<tag` starts as a whole tag, not as the start of a longer name.
fn find_tag(text: &str, tag: &str) -> Option<usize> {
    let open = format!("<{tag}");
    let mut from = 0;
    while let Some(at) = text[from..].find(&open) {
        let at = from + at;
        if matches!(text[at + open.len()..].chars().next(), Some('>' | ' ' | '\n' | '\r' | '\t' | '/')) {
            return Some(at);
        }
        from = at + open.len();
    }
    None
}

/// The text inside the first `<tag>…</tag>`, its CDATA unwrapped and entities read.
fn inner(block: &str, tag: &str) -> Option<String> {
    let start = find_tag(block, tag)?;
    let open_end = start + block[start..].find('>')? + 1;
    if block[..open_end].ends_with("/>") {
        return None;
    }
    let close = open_end + block[open_end..].find(&format!("</{tag}>"))?;
    let raw = block[open_end..close].trim();
    let raw = raw.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>")).map_or_else(|| unescape(raw), String::from);
    Some(raw.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// An Atom entry's page: its `link` that is `alternate` or has no `rel`.
fn atom_link(block: &str) -> Option<String> {
    let mut rest = block;
    while let Some(at) = find_tag(rest, "link") {
        let end = at + rest[at..].find('>')?;
        let tag = &rest[at..end];
        let rel = attribute(tag, "rel");
        if rel.as_deref().is_none_or(|r| r == "alternate") {
            if let Some(href) = attribute(tag, "href") {
                return Some(href);
            }
        }
        rest = &rest[end..];
    }
    None
}

/// A page's own feed: its `<link rel="alternate">` of an RSS or Atom type.
fn discover(html: &str, base: &str) -> Option<String> {
    let mut rest = html;
    while let Some(at) = find_tag(rest, "link") {
        let end = at + rest[at..].find('>')?;
        let tag = &rest[at..end];
        let kind = attribute(tag, "type").unwrap_or_default().to_lowercase();
        let alternate = attribute(tag, "rel").is_some_and(|r| r.to_lowercase().split_whitespace().any(|w| w == "alternate"));
        if alternate && (kind.contains("rss+xml") || kind.contains("atom+xml")) {
            return attribute(tag, "href").and_then(|h| whole(base, &h));
        }
        rest = &rest[end..];
    }
    None
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let key = format!(" {name}={quote}");
        if let Some(at) = tag.find(&key) {
            let value = &tag[at + key.len()..];
            return value.find(quote).map(|end| unescape(&value[..end]));
        }
    }
    None
}

fn whole(base: &str, link: &str) -> Option<String> {
    let link = link.trim();
    let made = glib::Uri::resolve_relative(Some(base), link, glib::UriFlags::NONE).ok()?.to_string();
    (made.starts_with("https://") || made.starts_with("http://")).then_some(made)
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let read = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")).and_then(|h| u32::from_str_radix(h, 16).ok()).or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok())).and_then(char::from_u32),
        };
        match read {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[test]
fn feeds() {
    let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>A &amp; B</title><link>https://a.example/</link>
        <item><title><![CDATA[First <post>]]></title><link>https://a.example/1</link></item>
        <item><title>Second &#8217;s</title><link>/2</link></item></channel></rss>"#;
    let (name, items) = parse(rss, "https://a.example/feed.xml").unwrap();
    assert_eq!(name, "A & B");
    assert_eq!(items, vec![Post { title: "First <post>".into(), link: "https://a.example/1".into() }, Post { title: "Second \u{2019}s".into(), link: "https://a.example/2".into() }]);

    let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title type="text">Releases</title><link rel="self" href="https://g.example/r.atom"/>
        <entry><title>v1.2</title><link rel="enclosure" href="https://g.example/x.zip"/><link rel="alternate" type="text/html" href="https://g.example/v1.2"/></entry>
        <entry><title>v1.1</title><link href="https://g.example/v1.1"/></entry></feed>"#;
    let (name, items) = parse(atom, "https://g.example/r.atom").unwrap();
    assert_eq!(name, "Releases");
    assert_eq!(items.iter().map(|p| p.link.as_str()).collect::<Vec<_>>(), ["https://g.example/v1.2", "https://g.example/v1.1"]);

    assert_eq!(parse("<html><title>x</title></html>", "https://h.example/"), None);
    let html = r#"<head><link rel="stylesheet" href="s.css"><link rel="alternate" type="application/rss+xml" title="Feed" href="/feed.xml"></head>"#;
    assert_eq!(discover(html, "https://h.example/blog/").as_deref(), Some("https://h.example/feed.xml"));
    assert_eq!(address("example.com/feed").as_deref(), Some("https://example.com/feed"));
    assert_eq!(address("ftp://x"), None);
}
