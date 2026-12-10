//! A local Markdown file as a document (the Mac's LocalMarkdownView, LocalMarkdownPreview and
//! MarkdownDocument): with Settings › General › Preview and edit Markdown files on (off at first), a
//! .md or .markdown file of this computer's opens in its tab as a preview, and Edit shows its source
//! beside it. Edits stay in the tab until Save (Ctrl+S) or Save As (Ctrl+Shift+S); closing the tab
//! or the window, or going elsewhere, asks first. Save keeps the file's byte order mark and line
//! endings and refuses when the file changed on disk since.
//! The preview is a page of its own: rendered here, its HTML escaped, no script of the page's, an
//! ephemeral session, links only to the web and mail, opened in a new tab, and pictures only of the
//! file's own folder, copied in.

use crate::{Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::{gio, glib};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};
use webkit::prelude::*;

/// The editing limit, as LocalText's on the Mac.
const LARGEST: usize = 5 * 1024 * 1024;
const BOM: &[u8] = b"\xEF\xBB\xBF";
const NOT_LOCAL: &str = "Choose a regular file on a local volume.";
const TOO_LARGE: &str = "This document exceeds the 5 MiB editing limit.";
const NOT_TEXT: &str = "The document must be UTF-8 text without NUL characters.";
const CHANGED: &str = "The file changed on disk. Use Save As to keep your edits in another file.";
/// Where the preview's page is said to be, so a link to one of its own headings can be told.
const BASE: &str = "about:blank";

/// The file a tab going to `uri` would show as a document: a local .md or .markdown.
pub fn accepts(uri: &str) -> Option<PathBuf> {
    let (path, host) = glib::filename_from_uri(uri).ok()?;
    let local = host.is_none_or(|h| h.is_empty() || h.eq_ignore_ascii_case("localhost"));
    let markdown = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"));
    (local && markdown).then_some(path)
}

/// One tab's file, as it was read or last saved.
pub struct Doc {
    path: PathBuf,
    revision: Vec<u8>,
    bom: bool,
    ending: Option<&'static str>,
    saved: String,
}

fn bytes(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(NOT_LOCAL.into());
    }
    if meta.len() > LARGEST as u64 {
        return Err(TOO_LARGE.into());
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if data.len() > LARGEST {
        return Err(TOO_LARGE.into());
    }
    Ok(data)
}

pub fn read(path: &Path) -> Result<Doc, String> {
    let revision = bytes(path)?;
    let bom = revision.starts_with(BOM);
    let text = std::str::from_utf8(&revision[if bom { BOM.len() } else { 0 }..]).ok().filter(|t| !t.contains('\0')).ok_or(NOT_TEXT)?;
    let ending = ending(text);
    // Return in the editor makes a line feed; in a file of carriage returns alone it would look like a pasted CRLF.
    let saved = if ending == Some("\r") { text.replace('\r', "\n") } else { text.to_string() };
    Ok(Doc { path: path.to_path_buf(), revision, bom, ending, saved })
}

/// The file's one way of ending a line other than a line feed, if every line ends so.
fn ending(text: &str) -> Option<&'static str> {
    if !text.contains('\r') {
        return None;
    }
    if !text.contains('\n') {
        return Some("\r");
    }
    let b = text.as_bytes();
    let paired = b.iter().enumerate().all(|(i, c)| match c {
        b'\r' => b.get(i + 1) == Some(&b'\n'),
        b'\n' => i > 0 && b[i - 1] == b'\r',
        _ => true,
    });
    paired.then_some("\r\n")
}

/// What is written: a new line follows the file's own endings; a file of mixed ones keeps them as they are.
fn encode(text: &str, bom: bool, ending: Option<&str>) -> Result<Vec<u8>, String> {
    if text.contains('\0') {
        return Err(NOT_TEXT.into());
    }
    let disk = match ending {
        Some("\r") => text.replace("\r\n", "\r").replace('\n', "\r"),
        Some(_) => text.replace("\r\n", "\n").replace('\n', "\r\n"),
        None => text.to_string(),
    };
    let mut data = if bom { BOM.to_vec() } else { Vec::new() };
    data.extend_from_slice(disk.as_bytes());
    if data.len() > LARGEST {
        return Err(TOO_LARGE.into());
    }
    Ok(data)
}

impl Doc {
    /// Saves `text` to the file, or to `to` (Save As, whose dialog asked about replacing).
    fn save(&mut self, text: &str, to: Option<&Path>) -> Result<(), String> {
        let same = to.is_none_or(|t| t == self.path);
        let target = to.unwrap_or(&self.path).to_path_buf();
        let data = if text == self.saved { self.revision.clone() } else { encode(text, self.bom, self.ending)? };
        // Another tab or program may have saved since.
        if same && bytes(&self.path).ok().as_ref() != Some(&self.revision) {
            return Err(CHANGED.into());
        }
        if !same || data != self.revision {
            // A new file is yours alone, as on the Mac; one replaced keeps its permissions.
            let flags = if target.exists() { gio::FileCreateFlags::NONE } else { gio::FileCreateFlags::PRIVATE };
            gio::File::for_path(&target).replace_contents(&data, None, false, flags, NO_CANCEL).map_err(|e| e.message().to_string())?;
        }
        self.revision = data;
        self.saved = text.to_string();
        self.path = target;
        Ok(())
    }

    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// A link the preview opens: the web and mail, in a new tab, or a heading of its own.
fn opens(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:", "#"].iter().any(|s| lower.starts_with(s))
}

/// The pictures of the file's own folder a preview shows, copied in, within the Mac's limits.
struct Pictures {
    folder: Option<PathBuf>,
    nested: bool,
    left: usize,
    tried: usize,
    done: HashMap<String, Option<String>>,
}

impl Pictures {
    fn new(folder: Option<&Path>) -> Self {
        // A folder as wide as home or a disk gives only its own pictures, none of its folders'.
        let broad = folder.is_none_or(|f| ["/", "/home", "/media", "/mnt", "/run/media"].iter().any(|b| f == Path::new(b)) || f == glib::home_dir());
        Pictures { folder: folder.map(Path::to_path_buf), nested: !broad, left: 16 * 1024 * 1024, tried: 0, done: HashMap::new() }
    }

    fn inline(&mut self, address: &str) -> Option<String> {
        if let Some(done) = self.done.get(address) {
            return done.clone();
        }
        let found = self.find(address);
        self.done.insert(address.to_string(), found.clone());
        found
    }

    fn find(&mut self, address: &str) -> Option<String> {
        let folder = self.folder.clone()?;
        if address.is_empty() || address.starts_with('/') || address.contains([':', '\\', '?', '#']) || self.tried >= 64 {
            return None;
        }
        let path = glib::Uri::unescape_string(address, None::<&str>)?.to_string();
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
        if parts.is_empty() || parts.contains(&"..") || (parts.len() > 1 && !self.nested) || path.chars().any(char::is_control) {
            return None;
        }
        let ext = Path::new(&path).extension()?.to_string_lossy().to_ascii_lowercase();
        let (mime, signature): (&str, &[u8]) = match ext.as_str() {
            "png" => ("image/png", b"\x89PNG\r\n\x1a\n"),
            "jpg" | "jpeg" => ("image/jpeg", b"\xff\xd8\xff"),
            "gif" => ("image/gif", b"GIF8"),
            "webp" => ("image/webp", b"RIFF"),
            _ => return None,
        };
        self.tried += 1;
        // No link on the way: a picture is the folder's own.
        let mut file = folder;
        for part in &parts {
            file.push(part);
            if std::fs::symlink_metadata(&file).ok()?.file_type().is_symlink() {
                return None;
            }
        }
        let meta = std::fs::metadata(&file).ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > (4 * 1024 * 1024).min(self.left) as u64 {
            return None;
        }
        let data = std::fs::read(&file).ok()?;
        if !data.starts_with(signature) || (ext == "webp" && data.get(8..12) != Some(b"WEBP")) {
            return None;
        }
        self.left = self.left.saturating_sub(data.len());
        Some(format!("data:{mime};base64,{}", glib::base64_encode(&data)))
    }
}

/// The preview's page. Raw HTML in the file is shown as its text.
pub fn render(text: &str, folder: Option<&Path>, full_width: bool) -> String {
    let lines = text.bytes().filter(|&c| c == b'\n').count();
    let body = if text.len() > LARGEST || lines >= 50_000 {
        "<p>The preview limit is 5 MiB or 50,000 lines. Your source is available in Edit.</p>".to_string()
    } else {
        let mut pictures = Pictures::new(folder);
        // Whether each open link or picture kept its tags; one dropped leaves its words.
        let mut kept = Vec::new();
        let events = Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES).filter_map(|event| match event {
            Event::Html(raw) | Event::InlineHtml(raw) => Some(Event::Text(raw)),
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                let keep = opens(&dest_url);
                kept.push(keep);
                keep.then_some(Event::Start(Tag::Link { link_type, dest_url, title, id }))
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let data = pictures.inline(&dest_url);
                kept.push(data.is_some());
                data.map(|data| Event::Start(Tag::Image { link_type, dest_url: data.into(), title, id }))
            }
            Event::End(TagEnd::Link | TagEnd::Image) => kept.pop().unwrap_or(false).then_some(event),
            event => Some(event),
        });
        let mut html = String::new();
        pulldown_cmark::html::push_html(&mut html, events);
        html
    };
    let width = if full_width { "none" } else { "708px" };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'">
<meta name="color-scheme" content="light dark">
<style>
:root {{ color-scheme: light dark; --line: color-mix(in srgb, CanvasText 20%, transparent); --panel: color-mix(in srgb, CanvasText 5%, Canvas); }}
body {{ margin: 0; padding: 1.5em clamp(16px, 3vw, 32px) 5em; font: 16px/1.55 system-ui, sans-serif; overflow-wrap: anywhere; }}
main {{ margin-inline: auto; max-inline-size: {width}; }}
h1,h2,h3,h4,h5,h6 {{ line-height: 1.24; margin: 1.5em 0 .5em; }} main > :first-child {{ margin-top: 0; }}
a {{ color: LinkText; }} img {{ max-width: 100%; height: auto; }}
blockquote {{ margin-inline: 0; border-inline-start: 3px solid var(--line); padding-inline-start: 1em; }}
code {{ font: .9em ui-monospace, monospace; background: var(--panel); padding: .12em .28em; border-radius: 3px; }}
pre {{ padding: .85em 1em; background: var(--panel); border-radius: 6px; overflow: auto; }}
pre code {{ padding: 0; background: none; line-height: 1.5; }}
table {{ border-collapse: collapse; display: block; overflow-x: auto; }}
td,th {{ border: 1px solid var(--line); padding: .35em .7em; }} th {{ background: var(--panel); }}
li:has(> input[type=checkbox]:first-child) {{ list-style: none; }} ul,ol {{ padding-inline-start: 1.8em; }}
</style></head><body><main>{body}</main></body></html>"#
    )
}

/// A tab's document while it is shown.
#[derive(Clone)]
struct Shown {
    doc: Rc<RefCell<Doc>>,
    buffer: gtk::TextBuffer,
}

impl Shown {
    fn text(&self) -> String {
        self.buffer.text(&self.buffer.start_iter(), &self.buffer.end_iter(), false).into()
    }

    fn dirty(&self) -> bool {
        self.text() != self.doc.borrow().saved
    }
}

thread_local! {
    static SHOWN: RefCell<HashMap<adw::TabPage, Shown>> = RefCell::default();
}

fn shown(page: &adw::TabPage) -> Option<Shown> {
    SHOWN.with_borrow(|all| all.get(page).cloned())
}

pub fn showing(page: &adw::TabPage) -> bool {
    shown(page).is_some()
}

pub fn dirty(page: &adw::TabPage) -> bool {
    shown(page).is_some_and(|s| s.dirty())
}

/// The page a tab's view shows under its document, if any: Back goes to it.
pub fn shows(view: &webkit::WebView) -> Option<String> {
    view.back_forward_list()?.current_item()?.uri().map(String::from)
}

pub fn forget(page: &adw::TabPage) {
    SHOWN.with_borrow_mut(|all| all.remove(page));
}

impl Browser {
    /// A local Markdown file the tab was going to, shown as a document instead (decide_policy).
    /// shortcut: WebKitGTK names no frame for a navigation, so a frame going to one is taken for the tab; only a local page could ask.
    pub fn markdown_wanted(self: &Rc<Self>, page: &adw::TabPage, uri: &str) -> bool {
        if !self.settings.borrow().local_markdown || crate::agent::is_agents(page) {
            return false;
        }
        let Some(path) = accepts(uri) else { return false };
        let (b, page) = (self.clone(), page.clone());
        glib::idle_add_local_once(move || b.show_markdown(&page, &path));
        true
    }

    pub fn show_markdown(self: &Rc<Self>, page: &adw::TabPage, path: &Path) {
        let doc = match read(path) {
            Ok(doc) => doc,
            Err(trouble) => return self.toast(&format!("Couldn't open {}: {trouble}", path.display())),
        };
        let Some(holder) = self.tab(page, |t| t.holder.clone()) else { return };
        let uri = glib::filename_to_uri(path, None).map(String::from).unwrap_or_default();
        let name = doc.name();
        let buffer = gtk::TextBuffer::new(None);
        buffer.set_text(&doc.saved);
        let shown = Shown { doc: Rc::new(RefCell::new(doc)), buffer: buffer.clone() };

        let source = gtk::TextView::builder().buffer(&buffer).monospace(true).wrap_mode(gtk::WrapMode::WordChar).top_margin(17).bottom_margin(17).left_margin(15).right_margin(15).build();
        source.update_property(&[gtk::accessible::Property::Label("Markdown source")]);
        let scroller = gtk::ScrolledWindow::builder().child(&source).visible(false).build();
        let settings = webkit::Settings::new();
        settings.set_enable_javascript_markup(false);
        crate::framerate::watch(&settings);
        let preview = webkit::WebView::builder().network_session(&webkit::NetworkSession::new_ephemeral()).settings(&settings).hexpand(true).vexpand(true).build();
        let paned = gtk::Paned::builder().start_child(&scroller).end_child(&preview).shrink_start_child(false).shrink_end_child(false).vexpand(true).build();

        let looking = gtk::ToggleButton::with_label("Preview");
        let edit = gtk::ToggleButton::builder().label("Edit").group(&looking).build();
        looking.set_active(true);
        let modes = gtk::Box::builder().css_classes(["linked"]).build();
        modes.append(&looking);
        modes.append(&edit);
        let full = gtk::CheckButton::builder().label("Full Width").tooltip_text("Use the whole pane for the preview").build();
        let edited = gtk::Label::builder().label("Edited").css_classes(["caption", "dim-label"]).visible(false).hexpand(true).halign(gtk::Align::End).build();
        let menu = gio::Menu::new();
        menu.append(Some("Save As…"), Some("markdown.save-as"));
        let save = adw::SplitButton::builder().label("Save").menu_model(&menu).action_name("markdown.save").tooltip_text(format!("Save {name}, or choose Save As…")).build();
        let bar = gtk::Box::builder().spacing(12).margin_start(14).margin_end(14).margin_top(6).margin_bottom(6).build();
        bar.append(&modes);
        bar.append(&full);
        bar.append(&edited);
        bar.append(&save);
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&bar);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&paned);

        let actions = gio::SimpleActionGroup::new();
        for (name, copy) in [("save", false), ("save-as", true)] {
            let action = gio::SimpleAction::new(name, None);
            let (b, page) = (self.clone(), page.clone());
            action.connect_activate(move |_, _| b.save_markdown(&page, copy, |_| {}));
            actions.add_action(&action);
        }
        root.insert_action_group("markdown", Some(&actions));
        let keys = gtk::ShortcutController::new();
        for (trigger, name) in [("<Control>s", "markdown.save"), ("<Control><Shift>s", "markdown.save-as")] {
            keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(trigger), Some(gtk::NamedAction::new(name))));
        }
        root.add_controller(keys);

        // The page: drawn again a moment after an edit, where it was scrolled to.
        let folder = path.parent().map(Path::to_path_buf);
        let scrolled = Rc::new(Cell::new(0.0));
        let draw = {
            let (buffer, preview, full, scrolled) = (buffer.downgrade(), preview.clone(), full.clone(), scrolled.clone());
            move || {
                let Some(buffer) = buffer.upgrade() else { return };
                let html = render(&buffer.text(&buffer.start_iter(), &buffer.end_iter(), false), folder.as_deref(), full.is_active());
                let (preview, scrolled) = (preview.clone(), scrolled.clone());
                preview.clone().evaluate_javascript("window.scrollY", None, None, NO_CANCEL, move |y| {
                    scrolled.set(y.map(|y| y.to_double()).unwrap_or(0.0));
                    preview.load_html(&html, Some(BASE));
                });
            }
        };
        let draw: Rc<dyn Fn()> = Rc::new(draw);
        preview.load_html(&render(&shown.text(), path.parent(), false), Some(BASE));
        preview.connect_load_changed(move |view, event| {
            if event == webkit::LoadEvent::Finished && scrolled.get() > 0.0 {
                view.evaluate_javascript(&format!("window.scrollTo(0, {})", scrolled.get()), None, None, NO_CANCEL, |_| {});
            }
        });
        let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
        let (d, doc, e) = (draw.clone(), shown.doc.clone(), edited.clone());
        buffer.connect_changed(move |buffer| {
            e.set_visible(buffer.text(&buffer.start_iter(), &buffer.end_iter(), false) != doc.borrow().saved);
            if let Some(id) = pending.take() {
                id.remove();
            }
            let (d, p) = (d.clone(), pending.clone());
            pending.set(Some(glib::timeout_add_local_once(std::time::Duration::from_millis(140), move || {
                p.take();
                d();
            })));
        });
        full.connect_toggled(move |_| draw());
        let (f, sc, so, pa) = (full.clone(), scroller.clone(), source.clone(), paned.clone());
        edit.connect_toggled(move |edit| {
            let on = edit.is_active();
            sc.set_visible(on);
            f.set_visible(!on);
            if on {
                // The source and the page share the width, as the Mac's split does.
                pa.set_position(pa.width() / 2);
                so.grab_focus();
            }
        });
        // A link goes to a tab of its own; the page itself and its headings stay.
        let (b, p) = (self.clone(), page.clone());
        preview.connect_decide_policy(move |_, decision, kind| {
            let Some(action) = decision.downcast_ref::<webkit::NavigationPolicyDecision>().and_then(|d| d.navigation_action()) else { return false };
            let url = action.request().and_then(|r| r.uri()).map(String::from).unwrap_or_default();
            let link = action.navigation_type() == webkit::NavigationType::LinkClicked;
            if kind == webkit::PolicyDecisionType::NavigationAction && (if link { url.starts_with(&format!("{BASE}#")) } else { url == BASE }) {
                decision.use_();
                return true;
            }
            decision.ignore();
            if link && opens(&url) {
                if url.to_ascii_lowercase().starts_with("mailto:") {
                    if !b.mail_link(&url) {
                        gtk::UriLauncher::new(&url).launch(Some(&b.window), NO_CANCEL, |_| {});
                    }
                } else {
                    let tab = b.add_page(&url, None, false, Some(&p));
                    b.tabs.set_selected_page(&tab);
                }
            }
            true
        });

        SHOWN.with_borrow_mut(|all| all.insert(page.clone(), shown));
        self.tab(page, |t| t.url = uri);
        page.set_title(&name);
        page.set_loading(false);
        holder.set_child(Some(&root));
        self.address_changed(page);
    }

    /// Save, or Save As; `then` is told whether it was saved.
    pub(crate) fn save_markdown(self: &Rc<Self>, page: &adw::TabPage, copy: bool, then: impl FnOnce(bool) + 'static) {
        let Some(shown) = shown(page) else { return then(false) };
        if !copy {
            let saved = self.write_markdown(page, &shown, None);
            return then(saved);
        }
        let (folder, name) = {
            let doc = shown.doc.borrow();
            (doc.path.parent().map(Path::to_path_buf).unwrap_or_default(), doc.name())
        };
        let (b, page) = (self.clone(), page.clone());
        gtk::FileDialog::builder().title("Save Markdown As").initial_folder(&gio::File::for_path(folder)).initial_name(name).modal(true).build().save(Some(&self.window), NO_CANCEL, move |file| {
            match file.ok().and_then(|f| f.path()) {
                Some(path) => then(b.write_markdown(&page, &shown, Some(&path))),
                None => then(false),
            }
        });
    }

    fn write_markdown(self: &Rc<Self>, page: &adw::TabPage, shown: &Shown, to: Option<&Path>) -> bool {
        let text = shown.text();
        let result = shown.doc.borrow_mut().save(&text, to);
        let doc = shown.doc.borrow();
        if let Err(trouble) = result {
            let alert = adw::AlertDialog::builder()
                .heading(format!("Couldn't save {}", doc.name()))
                .body(format!("{trouble}\n\nYour edits are still in the tab. Use Save As… to keep another copy."))
                .close_response("ok")
                .build();
            alert.add_response("ok", "OK");
            alert.present(Some(&self.window));
            return false;
        }
        // The text didn't change, but what it is compared with did.
        shown.buffer.emit_by_name::<()>("changed", &[]);
        if to.is_some() {
            page.set_title(&doc.name());
            self.tab(page, |t| t.url = glib::filename_to_uri(&doc.path, None).map(String::from).unwrap_or_default());
            self.address_changed(page);
        }
        true
    }

    /// Goes on with `then` once the tab's document is put away: at once when nothing in it is
    /// unsaved; otherwise asked first, as on the Mac.
    pub fn leave_markdown(self: &Rc<Self>, page: &adw::TabPage, then: impl FnOnce() + 'static) {
        let Some(shown) = shown(page) else { return then() };
        let done = {
            let (b, page) = (self.clone(), page.clone());
            move || {
                b.drop_markdown(&page);
                then();
            }
        };
        if !shown.dirty() {
            return done();
        }
        self.tabs.set_selected_page(page);
        let doc = shown.doc.borrow();
        let dialog = adw::AlertDialog::builder()
            .heading(format!("Save changes to “{}”?", doc.name()))
            .body(format!("Your edits haven’t been written to {}.", doc.path.display()))
            .close_response("cancel")
            .default_response("save")
            .build();
        dialog.add_responses(&[("discard", "Discard Changes"), ("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let done = RefCell::new(Some(done));
        let (b, page) = (self.clone(), page.clone());
        dialog.connect_response(None, move |_, response| {
            let Some(done) = done.take() else { return };
            match response {
                "discard" => done(),
                "save" => b.save_markdown(&page, false, move |saved| {
                    if saved {
                        done();
                    }
                }),
                _ => {}
            }
        });
        dialog.present(Some(&self.window));
    }

    /// The tab's page is back in its place.
    fn drop_markdown(self: &Rc<Self>, page: &adw::TabPage) {
        forget(page);
        let Some((holder, view)) = self.tab(page, |t| (t.holder.clone(), t.view.clone())) else { return };
        holder.set_child(view.as_ref());
        if let Some(view) = view {
            // What the view still shows; its uri may already be the file's, asked for and refused.
            let url = shows(&view).unwrap_or_default();
            self.tab(page, |t| t.url = url);
            page.set_title(&view.title().filter(|t| !t.is_empty()).unwrap_or_else(|| "New tab".into()));
        }
        self.address_changed(page);
    }

    /// The tab's address changed: the field and the buttons say so, and the session keeps it.
    fn address_changed(self: &Rc<Self>, page: &adw::TabPage) {
        if self.current().as_ref() == Some(page) {
            self.sync();
            self.show_address(false);
        }
        self.save_soon();
    }

    /// Reload: the file read again, asked first when there are edits.
    pub fn reload_markdown(self: &Rc<Self>, page: &adw::TabPage) -> bool {
        let Some(shown) = shown(page) else { return false };
        let path = shown.doc.borrow().path.clone();
        let (b, p) = (self.clone(), page.clone());
        self.leave_markdown(page, move || b.show_markdown(&p, &path));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_endings_kept() {
        assert_eq!(ending("a\nb\n"), None);
        assert_eq!(ending("a\r\nb\r\n"), Some("\r\n"));
        assert_eq!(ending("a\rb\r"), Some("\r"));
        assert_eq!(ending("a\r\nb\n"), None);
        // A line typed into a CRLF file, and a file with a byte order mark.
        assert_eq!(encode("a\r\nb\nc", true, Some("\r\n")).unwrap(), b"\xEF\xBB\xBFa\r\nb\r\nc");
        assert_eq!(encode("a\nb\n", false, Some("\r")).unwrap(), b"a\rb\r");
        assert_eq!(encode("a\r\nb\n", false, None).unwrap(), b"a\r\nb\n");
        assert!(encode("a\0", false, None).is_err());
    }

    #[test]
    fn only_local_markdown() {
        assert_eq!(accepts("file:///home/me/Notes.MD"), Some(PathBuf::from("/home/me/Notes.MD")));
        assert!(accepts("file:///home/me/a.markdown").is_some());
        assert!(accepts("file:///home/me/a.txt").is_none());
        assert!(accepts("https://example.com/a.md").is_none());
        assert!(accepts("file://server/share/a.md").is_none());
    }

    #[test]
    fn preview_is_inert() {
        let page = render("# Hi\n\n<script>alert(1)</script>\n\n[web](https://example.com) [here](#hi) [file](file:///etc/passwd) [js](javascript:alert(1))\n\n![remote](https://example.com/a.png) ![missing](nothere.png)", None, false);
        assert!(page.contains("<h1>Hi</h1>"));
        assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;") && !page.contains("<script>"));
        assert!(page.contains(r#"<a href="https://example.com">web</a>"#) && page.contains(r##"<a href="#hi">here</a>"##));
        assert!(!page.contains("file:///etc/passwd") && !page.contains("javascript:") && page.contains("file js"));
        assert!(!page.contains("<img") && page.contains("remote missing"));
    }

    #[test]
    fn pictures_of_its_own_folder() {
        let folder = std::env::temp_dir().join(format!("search-md-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("img")).unwrap();
        std::fs::write(folder.join("img/a.png"), b"\x89PNG\r\n\x1a\nrest").unwrap();
        std::fs::write(folder.join("fake.png"), b"not a png").unwrap();
        let page = render("![a](img/a.png) ![b](fake.png) ![c](../x.png)", Some(&folder), true);
        assert!(page.contains(r#"<img src="data:image/png;base64,"#));
        assert_eq!(page.matches("<img").count(), 1);
        assert!(page.contains("max-inline-size: none"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn save_refuses_a_changed_file() {
        let path = std::env::temp_dir().join(format!("search-md-{}.md", std::process::id()));
        std::fs::write(&path, b"one\r\ntwo\r\n").unwrap();
        let mut doc = read(&path).unwrap();
        doc.save("one\r\ntwo\nthree", None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"one\r\ntwo\r\nthree");
        std::fs::write(&path, b"elsewhere").unwrap();
        assert_eq!(doc.save("four", None), Err(CHANGED.into()));
        std::fs::remove_file(path).unwrap();
    }
}
