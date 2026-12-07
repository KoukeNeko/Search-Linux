//! Search for Linux: one field, tabs down the left, nothing in the way.
//! A GTK 4 / libadwaita window around WebKitGTK, after the Mac app.

mod address;
mod shield;
mod store;

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use webkit::prelude::*;

const APP_ID: &str = "app.searchbrowser.Search";
/// The script world Search's own page scripts run in, out of the page's reach.
const WORLD: &str = "search";
const PICK: &str = include_str!("pick.js");
const READER: &str = include_str!("reader.js");
const NO_CANCEL: Option<&gio::Cancellable> = None;

struct Tab {
    holder: adw::Bin,
    /// None until the tab is first looked at: a tab not yet clicked costs nothing.
    view: Option<webkit::WebView>,
    url: String,
    private: bool,
    /// Whether the block list is on this tab's pages right now.
    shielded: bool,
}

/// A line in a panel: what it says, and what it stands for.
struct Item {
    title: String,
    subtitle: String,
    key: String,
}

struct Browser {
    window: adw::ApplicationWindow,
    tabs: adw::TabView,
    split: adw::OverlaySplitView,
    tab_bar: adw::TabBar,
    bars: adw::ToolbarView,
    list: gtk::ListBox,
    tab_menu: gio::Menu,
    field: gtk::Entry,
    suggestions: gtk::Popover,
    suggestion_list: gtk::ListBox,
    suggested: RefCell<Vec<String>>,
    find_bar: gtk::SearchBar,
    find_entry: gtk::SearchEntry,
    find_status: gtk::Label,
    hide_banner: adw::Banner,
    toasts: adw::ToastOverlay,

    network: webkit::NetworkSession,
    context: webkit::WebContext,
    web_settings: webkit::Settings,
    filters: webkit::UserContentFilterStore,
    filter: RefCell<Option<webkit::UserContentFilter>>,
    /// Pages asked for before the block list was ready wait here for it.
    held: RefCell<Option<Vec<(webkit::WebView, String)>>>,

    state: RefCell<HashMap<adw::TabPage, Tab>>,
    closed: RefCell<Vec<store::Entry>>,
    menu_page: RefCell<Option<adw::TabPage>>,
    picking: RefCell<Option<webkit::WebView>>,
    settings: RefCell<store::Settings>,
    history: RefCell<Vec<store::Visit>>,
    bookmarks: RefCell<Vec<store::Bookmark>>,
    hidden: RefCell<store::Hidden>,
    downloads: RefCell<Vec<store::Keep>>,
    /// The field is being filled by Search, not typed in.
    filling: Cell<bool>,
    typed: RefCell<String>,
    restoring: Cell<bool>,
    closing: Cell<bool>,
    saving: Cell<bool>,
    history_changed: Cell<bool>,
}

fn icon_button(icon: &str, tip: &str, action: &str) -> gtk::Button {
    gtk::Button::builder().icon_name(icon).tooltip_text(tip).action_name(action).build()
}

fn menu_of(items: &[(&str, &str)]) -> gio::Menu {
    let menu = gio::Menu::new();
    for (label, action) in items {
        menu.append(Some(label), Some(action));
    }
    menu
}

/// An address with the parts nobody types taken off, for completing from.
fn bare(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |p| p.1);
    rest.strip_prefix("www.").unwrap_or(rest)
}

/// A name in `dir` that nothing has yet: "file.pdf", then "file (2).pdf".
fn free_name(dir: &Path, suggested: &str) -> PathBuf {
    // Only the last part: a download never chooses its own folder.
    let name = Path::new(suggested).file_name().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.')).unwrap_or("download");
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (1..).map(|n| dir.join(if n == 1 { name.to_string() } else { format!("{stem} ({n}){extension}") })).find(|p| !p.exists()).unwrap()
}

impl Browser {
    fn build(app: &adw::Application, opening: bool) -> Rc<Browser> {
        let settings: store::Settings = store::read("settings.json");

        // The one field.
        let field = gtk::Entry::builder().placeholder_text("Search or enter address").hexpand(true).build();
        let suggestion_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).can_focus(false).build();
        let suggestions = gtk::Popover::builder().autohide(false).has_arrow(false).can_focus(false).position(gtk::PositionType::Bottom).child(&suggestion_list).build();
        suggestions.set_parent(&field);

        let menu = gio::Menu::new();
        menu.append_section(None, &menu_of(&[("New Tab", "win.new-tab"), ("New Private Tab", "win.new-private-tab"), ("Reopen Closed Tab", "win.reopen-tab"), ("Search Tabs…", "win.switch-tab")]));
        menu.append_section(None, &menu_of(&[("Add This Page", "win.bookmark"), ("Show Bookmarks…", "win.bookmarks"), ("Show History…", "win.history"), ("Downloads…", "win.downloads")]));
        menu.append_section(None, &menu_of(&[("Reading Mode", "win.reader"), ("Find on Page…", "win.find"), ("Hide Elements…", "win.hide"), ("Hidden on This Site…", "win.hidden"), ("Block Ads on This Site", "win.shield")]));
        let engines = gio::Menu::new();
        for (id, name, _) in address::ENGINES {
            engines.append(Some(name), Some(&format!("win.engine::{id}")));
        }
        let view_menu = menu_of(&[("Show Tabs in Sidebar", "win.tabs-in-sidebar"), ("Hide Sidebar", "win.fold")]);
        view_menu.append_submenu(Some("Search Engine"), &engines);
        menu.append_section(None, &view_menu);
        menu.append_section(None, &menu_of(&[("Print…", "win.print"), ("Web Inspector", "win.inspector"), ("About Search", "win.about")]));

        let header = adw::HeaderBar::new();
        header.pack_start(&icon_button("sidebar-show-symbolic", "Hide Sidebar", "win.fold"));
        header.pack_start(&icon_button("go-previous-symbolic", "Back", "win.back"));
        header.pack_start(&icon_button("go-next-symbolic", "Forward", "win.forward"));
        header.pack_start(&icon_button("view-refresh-symbolic", "Reload Page", "win.reload"));
        header.set_title_widget(Some(&adw::Clamp::builder().maximum_size(720).hexpand(true).child(&field).build()));
        header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Main Menu").primary(true).menu_model(&menu).build());

        let tab_menu = gio::Menu::new();
        tab_menu.append_section(None, &menu_of(&[("Pin Tab", "win.menu-pin"), ("Duplicate Tab", "win.menu-duplicate")]));
        tab_menu.append_section(None, &menu_of(&[("Close Tab", "win.menu-close")]));
        let tabs = adw::TabView::builder().menu_model(&tab_menu).build();
        let tab_bar = adw::TabBar::builder().view(&tabs).autohide(false).build();
        tab_bar.set_end_action_widget(Some(&icon_button("tab-new-symbolic", "New Tab", "win.new-tab")));

        // Find on page.
        let find_entry = gtk::SearchEntry::builder().placeholder_text("Find on page").width_chars(32).build();
        let find_status = gtk::Label::builder().css_classes(["dim-label", "numeric"]).build();
        let find_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        find_box.append(&find_entry);
        find_box.append(&icon_button("go-up-symbolic", "Find Previous", "win.find-previous"));
        find_box.append(&icon_button("go-down-symbolic", "Find Next", "win.find-next"));
        find_box.append(&find_status);
        let find_bar = gtk::SearchBar::builder().show_close_button(true).child(&find_box).build();
        find_bar.connect_entry(&find_entry);

        let hide_banner = adw::Banner::builder().title("Click what you want to hide. It stays hidden on this site.").button_label("Done").build();

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&tabs));
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&header);
        bars.add_top_bar(&tab_bar);
        bars.add_top_bar(&find_bar);
        bars.add_top_bar(&hide_banner);
        bars.set_content(Some(&toasts));

        // Tabs down the left.
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["navigation-sidebar"]).build();
        let side_header = adw::HeaderBar::builder().show_title(false).build();
        side_header.pack_end(&icon_button("tab-new-symbolic", "New Tab", "win.new-tab"));
        let side = adw::ToolbarView::new();
        side.add_top_bar(&side_header);
        side.set_content(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build()));

        let split = adw::OverlaySplitView::builder().sidebar(&side).content(&bars).min_sidebar_width(220.0).max_sidebar_width(280.0).build();
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Search")
            .icon_name(APP_ID)
            .default_width(settings.width)
            .default_height(settings.height)
            .width_request(360)
            .height_request(300)
            .content(&split)
            .build();

        // Pages: cookies and site data beside the JSON files, the cache in ~/.cache.
        let data = store::dir().join("webkit");
        let cache = glib::user_cache_dir().join("search");
        let network = webkit::NetworkSession::new(data.to_str(), cache.to_str());
        network.set_itp_enabled(true);
        if let Some(cookies) = network.cookie_manager() {
            cookies.set_persistent_storage(&data.join("cookies.sqlite").to_string_lossy(), webkit::CookiePersistentStorage::Sqlite);
        }
        if let Some(manager) = network.website_data_manager() {
            manager.set_favicons_enabled(true);
        }
        // WebKit's lighter cache model keeps no spare processes for closed tabs,
        // so a tab you close is really gone. The model is global and a context
        // sizes its process cache when it is made, so it is set first, on the
        // default context, and the pages get a context made after.
        if let Some(first) = webkit::WebContext::default() {
            first.set_cache_model(webkit::CacheModel::DocumentBrowser);
        }
        let context = webkit::WebContext::new();
        let web_settings = webkit::Settings::builder().enable_developer_extras(true).enable_back_forward_navigation_gestures(true).build();

        let browser = Rc::new(Browser {
            window,
            tabs,
            split,
            tab_bar,
            bars,
            list,
            tab_menu,
            field,
            suggestions,
            suggestion_list,
            suggested: RefCell::default(),
            find_bar,
            find_entry,
            find_status,
            hide_banner,
            toasts,
            network,
            context,
            web_settings,
            filters: webkit::UserContentFilterStore::new(&store::dir().join("filters").to_string_lossy()),
            filter: RefCell::default(),
            held: RefCell::new(Some(Vec::new())),
            state: RefCell::default(),
            closed: RefCell::default(),
            menu_page: RefCell::default(),
            picking: RefCell::default(),
            settings: RefCell::new(settings),
            history: RefCell::new(store::read("history.json")),
            bookmarks: RefCell::new(store::read("bookmarks.json")),
            hidden: RefCell::new(store::read("hidden.json")),
            downloads: RefCell::new(store::read("downloads.json")),
            filling: Cell::new(false),
            typed: RefCell::default(),
            restoring: Cell::new(false),
            closing: Cell::new(false),
            saving: Cell::new(false),
            history_changed: Cell::new(false),
        });
        browser.connect();
        browser.actions(app);
        browser.layout();
        browser.watch_downloads(&browser.network, false);
        browser.prepare_shield();
        browser.restore(opening);
        browser
    }

    // ---- Small readers of the state, so no borrow is held across a GTK call.

    fn tab<R>(&self, page: &adw::TabPage, read: impl FnOnce(&mut Tab) -> R) -> Option<R> {
        self.state.borrow_mut().get_mut(page).map(read)
    }

    fn view(&self, page: &adw::TabPage) -> Option<webkit::WebView> {
        self.tab(page, |t| t.view.clone()).flatten()
    }

    fn current(&self) -> Option<adw::TabPage> {
        self.tabs.selected_page()
    }

    fn current_view(&self) -> Option<webkit::WebView> {
        self.current().and_then(|page| self.view(&page))
    }

    fn url(&self, page: &adw::TabPage) -> String {
        self.tab(page, |t| t.url.clone()).unwrap_or_default()
    }

    fn current_url(&self) -> String {
        self.current().map(|page| self.url(&page)).unwrap_or_default()
    }

    fn pages(&self) -> Vec<adw::TabPage> {
        (0..self.tabs.n_pages()).map(|i| self.tabs.nth_page(i)).collect()
    }

    fn toast(&self, words: &str) {
        self.toasts.add_toast(adw::Toast::builder().title(words).timeout(3).build());
    }

    // ---- Tabs

    /// A tab in the row, with no page behind it yet.
    fn add_page(&self, url: &str, title: Option<&str>, private: bool, after: Option<&adw::TabPage>) -> adw::TabPage {
        let holder = adw::Bin::new();
        let page = match after {
            Some(parent) => self.tabs.add_page(&holder, Some(parent)),
            None => self.tabs.append(&holder),
        };
        let unnamed = match (url.is_empty(), private) {
            (false, _) => address::pretty(url),
            (true, true) => "Private tab".into(),
            (true, false) => "New tab".into(),
        };
        page.set_title(title.filter(|t| !t.is_empty()).unwrap_or(&unnamed));
        if private {
            page.set_icon(Some(&gio::ThemedIcon::new("user-not-tracked-symbolic")));
        }
        self.state.borrow_mut().insert(page.clone(), Tab { holder, view: None, url: url.into(), private, shielded: false });
        page
    }

    fn new_tab(self: &Rc<Self>, url: &str, private: bool) -> adw::TabPage {
        let page = self.add_page(url, None, private, None);
        self.tabs.set_selected_page(&page);
        // The first tab of a row is selected before its state exists.
        self.selected();
        page
    }

    /// Goes to `url` in the tab in front when it is empty, in a new one otherwise.
    fn open(self: &Rc<Self>, url: &str) {
        match self.current().filter(|page| self.url(page).is_empty() && self.tab(page, |t| !t.private) == Some(true)) {
            Some(page) => self.load(&page, url),
            None => drop(self.new_tab(url, false)),
        }
    }

    fn ensure_view(self: &Rc<Self>, page: &adw::TabPage) -> Option<webkit::WebView> {
        let (holder, existing, url, private) = self.tab(page, |t| (t.holder.clone(), t.view.clone(), t.url.clone(), t.private))?;
        if existing.is_some() {
            return existing;
        }
        let view = self.make_view(page, private, None);
        self.tab(page, |t| t.view = Some(view.clone()));
        holder.set_child(Some(&view));
        if !url.is_empty() {
            self.load_view(page, &view, &url);
        }
        Some(view)
    }

    fn load(self: &Rc<Self>, page: &adw::TabPage, url: &str) {
        self.tab(page, |t| t.url = url.to_string());
        match self.view(page) {
            Some(view) => self.load_view(page, &view, url),
            None => drop(self.ensure_view(page)),
        }
        if let Some(view) = self.view(page) {
            view.grab_focus();
        }
    }

    fn load_view(&self, page: &adw::TabPage, view: &webkit::WebView, url: &str) {
        if let Some(held) = self.held.borrow_mut().as_mut() {
            held.push((view.clone(), url.to_string()));
            return;
        }
        // The block list is on before the first request goes out.
        self.tune(page, Some(url));
        view.load_uri(url);
    }

    fn make_view(self: &Rc<Self>, page: &adw::TabPage, private: bool, opener: Option<&webkit::WebView>) -> webkit::WebView {
        let content = webkit::UserContentManager::new();
        let builder = webkit::WebView::builder().web_context(&self.context).settings(&self.web_settings).user_content_manager(&content);
        let view = match opener {
            Some(opener) => builder.related_view(opener).build(),
            None if private => {
                // A private tab has its own cookie jar and leaves nothing behind.
                let network = webkit::NetworkSession::new_ephemeral();
                self.watch_downloads(&network, true);
                builder.network_session(&network).build()
            }
            None => builder.network_session(&self.network).build(),
        };
        content.register_script_message_handler(WORLD, Some(WORLD));
        self.style(&content);

        let (b, p) = (self.clone(), page.clone());
        content.connect_script_message_received(Some(WORLD), move |_, value| b.page_said(&p, &value.to_str()));
        let p = page.clone();
        view.connect_title_notify(move |view| {
            if let Some(title) = view.title().filter(|t| !t.is_empty()) {
                p.set_title(&title);
            }
        });
        let (b, p) = (self.clone(), page.clone());
        view.connect_uri_notify(move |view| {
            let Some(uri) = view.uri().filter(|uri| !uri.is_empty()) else { return };
            b.tab(&p, |t| t.url = uri.to_string());
            if view.title().is_none_or(|t| t.is_empty()) {
                p.set_title(&address::pretty(&uri));
            }
            if b.current().as_ref() == Some(&p) {
                b.show_address(false);
            }
            b.save_soon();
        });
        let (b, p) = (self.clone(), page.clone());
        view.connect_estimated_load_progress_notify(move |_| b.show_progress(&p));
        let (b, p) = (self.clone(), page.clone());
        view.connect_is_loading_notify(move |view| {
            p.set_loading(view.is_loading());
            b.show_progress(&p);
        });
        if !private {
            let p = page.clone();
            view.connect_favicon_notify(move |view| p.set_icon(view.favicon().as_ref()));
        }
        let (b, p) = (self.clone(), page.clone());
        view.connect_load_changed(move |view, event| {
            if event == webkit::LoadEvent::Finished {
                let (url, title) = (view.uri().unwrap_or_default(), view.title().unwrap_or_default());
                if !private && url.starts_with("http") {
                    store::visit(&mut b.history.borrow_mut(), &url, &title);
                    b.history_changed.set(true);
                    b.save_soon();
                }
            } else {
                // A new page: the block list follows the site it is on.
                b.tune(&p, None);
                if event == webkit::LoadEvent::Started && b.picking.borrow().as_ref() == Some(view) {
                    b.stop_picking();
                }
            }
            if b.current().as_ref() == Some(&p) {
                b.sync();
            }
        });
        // A page asking for a new window gets a tab beside it, in the same session.
        let (b, p) = (self.clone(), page.clone());
        view.connect_create(move |opener, _| {
            let page = b.add_page("", None, private, Some(&p));
            let view = b.make_view(&page, private, Some(opener));
            let holder = b.tab(&page, |t| {
                t.view = Some(view.clone());
                t.holder.clone()
            })?;
            holder.set_child(Some(&view));
            b.tabs.set_selected_page(&page);
            Some(view.upcast())
        });
        let (b, p) = (self.clone(), page.clone());
        view.connect_decide_policy(move |_, decision, kind| {
            if kind == webkit::PolicyDecisionType::Response {
                // What WebKit can't show is kept as a download.
                let response = decision.downcast_ref::<webkit::ResponsePolicyDecision>();
                if response.is_some_and(|r| r.is_main_frame_main_resource() && !r.is_mime_type_supported()) {
                    decision.download();
                    return true;
                }
            } else if let Some(action) = decision.downcast_ref::<webkit::NavigationPolicyDecision>().and_then(|d| d.navigation_action()) {
                // A link middle-clicked or Ctrl-clicked waits in a tab of its own.
                let control = action.modifiers() & gdk::ModifierType::CONTROL_MASK.bits() != 0;
                let link = action.navigation_type() == webkit::NavigationType::LinkClicked;
                if let Some(url) = action.request().and_then(|r| r.uri()).filter(|_| link && (control || action.mouse_button() == 2)) {
                    b.add_page(&url, None, private, Some(&p));
                    b.save_soon();
                    decision.ignore();
                    return true;
                }
            }
            false
        });
        // A video gone full screen takes the whole window.
        let b = self.clone();
        view.connect_enter_fullscreen(move |_| {
            b.bars.set_reveal_top_bars(false);
            b.split.set_show_sidebar(false);
            false
        });
        let b = self.clone();
        view.connect_leave_fullscreen(move |_| {
            b.bars.set_reveal_top_bars(true);
            b.layout();
            false
        });
        if let Some(finder) = view.find_controller() {
            let b = self.clone();
            finder.connect_counted_matches(move |_, n| b.find_status.set_label(&if n == 1 { "1 match".to_string() } else { format!("{n} matches") }));
            let b = self.clone();
            finder.connect_failed_to_find_text(move |_| b.find_status.set_label("No matches"));
        }
        view
    }

    /// The tab in front changed.
    fn selected(self: &Rc<Self>) {
        if self.restoring.get() {
            return;
        }
        let Some(page) = self.current() else { return };
        let Some((url, has_view)) = self.tab(&page, |t| (t.url.clone(), t.view.is_some())) else { return };
        self.stop_picking();
        self.find_bar.set_search_mode(false);
        self.list.select_row(self.list.row_at_index(self.tabs.page_position(&page)).as_ref());
        if !has_view && !url.is_empty() {
            self.ensure_view(&page);
        }
        self.show_address(true);
        self.sync();
        match self.view(&page) {
            Some(view) => drop(view.grab_focus()),
            None => drop(self.field.grab_focus()),
        }
        self.save_soon();
    }

    fn close(&self, page: &adw::TabPage) {
        self.tabs.close_page(page);
    }

    fn duplicate(self: &Rc<Self>, page: &adw::TabPage) {
        let Some((url, private)) = self.tab(page, |t| (t.url.clone(), t.private)) else { return };
        let copy = self.add_page(&url, Some(&page.title()), private, Some(page));
        self.tabs.set_selected_page(&copy);
    }

    // ---- The field

    /// Shows where the tab in front is. While somebody types, only when `always`.
    fn show_address(&self, always: bool) {
        if !always && self.field.has_focus() {
            return;
        }
        self.fill(&address::editable(&self.current_url()));
        self.suggestions.popdown();
    }

    fn fill(&self, text: &str) {
        self.filling.set(true);
        self.field.set_text(text);
        self.filling.set(false);
        self.typed.replace(String::new());
    }

    fn show_progress(&self, page: &adw::TabPage) {
        if self.current().as_ref() != Some(page) {
            return;
        }
        let loading = self.view(page).filter(|v| v.is_loading());
        self.field.set_progress_fraction(loading.map_or(0.0, |v| v.estimated_load_progress()));
    }

    /// Return was pressed: an address goes there, words search.
    fn go(self: &Rc<Self>, typed: &str) {
        let typed = typed.trim();
        if typed.is_empty() {
            return;
        }
        let file = typed.strip_prefix("~/").map(|rest| glib::home_dir().join(rest)).or_else(|| typed.starts_with('/').then(|| PathBuf::from(typed)));
        let url = file
            .filter(|path| path.is_file())
            .and_then(|path| glib::filename_to_uri(path, None).ok().map(String::from))
            .or_else(|| address::url(typed))
            .unwrap_or_else(|| address::search(typed, &self.settings.borrow().engine));
        self.suggestions.popdown();
        match self.current() {
            Some(page) => self.load(&page, &url),
            None => drop(self.new_tab(&url, false)),
        }
        self.show_address(true);
    }

    /// Pages you have been to or kept that match what is typed. Nothing leaves
    /// the computer for this: it is your own history and bookmarks.
    fn matches(&self, typed: &str) -> Vec<(String, String)> {
        let needle = typed.to_lowercase();
        let mut found: Vec<(bool, u32, String, String)> = Vec::new();
        let bookmarks = self.bookmarks.borrow();
        let history = self.history.borrow();
        let places = bookmarks.iter().map(|b| (&b.title, &b.url, u32::MAX)).chain(history.iter().map(|v| (&v.title, &v.url, v.count)));
        for (title, url, count) in places {
            let starts = bare(url).to_lowercase().starts_with(&needle);
            if (starts || url.to_lowercase().contains(&needle) || title.to_lowercase().contains(&needle)) && !found.iter().any(|f| &f.3 == url) {
                found.push((starts, count, title.clone(), url.clone()));
            }
        }
        found.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
        found.into_iter().take(6).map(|f| (f.2, f.3)).collect()
    }

    /// The rest of the address being typed, from the place most often gone to.
    fn completion(&self, typed: &str) -> Option<String> {
        let needle = typed.to_ascii_lowercase();
        if needle.is_empty() || needle.contains(' ') {
            return None;
        }
        let history = self.history.borrow();
        let bookmarks = self.bookmarks.borrow();
        let places = history.iter().map(|v| (v.url.as_str(), v.count)).chain(bookmarks.iter().map(|b| (b.url.as_str(), 1)));
        places
            .filter_map(|(url, count)| {
                let mut place = bare(url);
                if !needle.contains('/') {
                    place = place.split('/').next().unwrap_or(place);
                }
                (place.len() > needle.len() && place.to_ascii_lowercase().starts_with(&needle)).then(|| (count, place[needle.len()..].to_string()))
            })
            .max_by_key(|found| found.0)
            .map(|found| found.1)
    }

    fn typing(self: &Rc<Self>) {
        if self.filling.get() {
            return;
        }
        let text = self.field.text().to_string();
        let before = self.typed.replace(text.clone());
        let found = if text.trim().is_empty() { Vec::new() } else { self.matches(text.trim()) };
        while let Some(row) = self.suggestion_list.row_at_index(0) {
            self.suggestion_list.remove(&row);
        }
        for (title, url) in &found {
            let line = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(12).margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).build();
            line.append(&gtk::Label::builder().label(if title.is_empty() { url } else { title }).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
            line.append(&gtk::Label::builder().label(address::editable(url)).css_classes(["dim-label"]).ellipsize(pango::EllipsizeMode::Middle).max_width_chars(36).build());
            self.suggestion_list.append(&gtk::ListBoxRow::builder().child(&line).can_focus(false).build());
        }
        self.suggested.replace(found.iter().map(|f| f.1.clone()).collect());
        if found.is_empty() {
            self.suggestions.popdown();
        } else {
            self.suggestions.set_size_request(self.field.width(), -1);
            self.suggestions.popup();
        }
        // Finishing the address waits until the keystroke is over: the field
        // puts its cursor after what was typed once this handler returns.
        if text.len() > before.len() && text.starts_with(&before) {
            let b = self.clone();
            glib::idle_add_local_once(move || {
                let now = b.field.text();
                let Some(rest) = b.completion(&text).filter(|_| now == text && b.field.position() == text.chars().count() as i32) else { return };
                b.filling.set(true);
                b.field.set_text(&format!("{text}{rest}"));
                b.field.select_region(text.chars().count() as i32, -1);
                b.filling.set(false);
            });
        }
    }

    // ---- The ad blocker

    /// The built list is looked up, or compiled the first time and after an update.
    fn prepare_shield(self: &Rc<Self>) {
        let rules = shield::rules();
        let mut hasher = std::hash::DefaultHasher::new();
        rules.hash(&mut hasher);
        let id = format!("search-shield-{:x}", hasher.finish());
        let b = self.clone();
        self.filters.load(&id.clone(), NO_CANCEL, move |found| match found {
            Ok(filter) => b.shield_ready(Some(filter)),
            Err(_) => {
                let again = b.clone();
                b.filters.save(&id, &glib::Bytes::from_owned(rules.into_bytes()), NO_CANCEL, move |made| {
                    if let Err(trouble) = &made {
                        // Nothing is blocked until this works, so it is said out loud.
                        again.toast(&format!("Couldn't build the block list: {trouble}"));
                    }
                    again.shield_ready(made.ok());
                });
            }
        });
    }

    fn shield_ready(&self, filter: Option<webkit::UserContentFilter>) {
        self.filter.replace(filter);
        let held = self.held.borrow_mut().take().unwrap_or_default();
        for page in self.pages() {
            self.tune(&page, None);
        }
        for (view, url) in held {
            view.load_uri(&url);
        }
    }

    /// Puts the block list on a tab or takes it off, by the site it is on or going to.
    fn tune(&self, page: &adw::TabPage, going: Option<&str>) {
        let Some((Some(view), was)) = self.tab(page, |t| (t.view.clone(), t.shielded)) else { return };
        let Some(filter) = self.filter.borrow().clone() else { return };
        let site = going.map(String::from).or_else(|| view.uri().map(String::from)).and_then(|url| address::site(&url));
        let want = site.is_none_or(|site| !shield::paused(&self.settings.borrow().shield_paused, &site));
        let Some(content) = view.user_content_manager().filter(|_| want != was) else { return };
        if want {
            content.add_filter(&filter);
        } else {
            content.remove_filter(&filter);
        }
        self.tab(page, |t| t.shielded = want);
    }

    /// Off for this site, or on again.
    fn toggle_shield(self: &Rc<Self>) {
        let Some(site) = address::site(&self.current_url()) else { return };
        {
            let mut settings = self.settings.borrow_mut();
            match settings.shield_paused.iter().position(|s| s == &site) {
                Some(i) => drop(settings.shield_paused.remove(i)),
                None => settings.shield_paused.push(site),
            }
            store::write("settings.json", &*settings);
        }
        for page in self.pages() {
            self.tune(&page, None);
        }
        if let Some(view) = self.current_view() {
            view.reload();
        }
        self.sync();
    }

    // ---- Hidden elements

    /// The stylesheets that keep hidden things hidden, each on its own site,
    /// applied before the page draws.
    fn style(&self, content: &webkit::UserContentManager) {
        content.remove_all_style_sheets();
        for (site, veils) in self.hidden.borrow().iter().filter(|(_, veils)| !veils.is_empty()) {
            // A rule each: one selector a page no longer understands can't take the others with it.
            let css: String = veils.iter().map(|v| format!("{}{{display:none!important}}", v.selector)).collect();
            let allow = [format!("*://{site}/*"), format!("*://*.{site}/*")];
            content.add_style_sheet(&webkit::UserStyleSheet::new(&css, webkit::UserContentInjectedFrames::TopFrame, webkit::UserStyleLevel::User, &[&allow[0], &allow[1]], &[]));
        }
    }

    fn hidden_changed(&self) {
        store::write("hidden.json", &*self.hidden.borrow());
        let views: Vec<_> = self.state.borrow().values().filter_map(|t| t.view.clone()).collect();
        for view in views {
            if let Some(content) = view.user_content_manager() {
                self.style(&content);
            }
        }
    }

    /// What pick.js says: an element was clicked, or Escape was pressed.
    fn page_said(&self, page: &adw::TabPage, text: &str) {
        // Only while hiding, and only from the tab that is.
        if self.picking.borrow().as_ref() != self.view(page).as_ref() {
            return;
        }
        let Ok(said) = serde_json::from_str::<serde_json::Value>(text) else { return };
        if said["done"] == true {
            self.picking.replace(None);
            self.hide_banner.set_revealed(false);
            return;
        }
        // A private tab leaves nothing behind, the name of a site in hidden.json
        // included: what is hidden there is gone until the page loads again.
        if self.tab(page, |t| t.private) != Some(false) {
            return;
        }
        let (Some(selector), Some(site)) = (said["hide"].as_str(), address::site(&self.url(page))) else { return };
        // Never a selector that could close its rule and start another.
        if selector.is_empty() || selector.len() > 500 || selector.contains(['{', '}', ';', '<']) {
            return;
        }
        let label: String = said["label"].as_str().unwrap_or(selector).chars().take(60).collect();
        {
            let mut hidden = self.hidden.borrow_mut();
            let veils = hidden.entry(site).or_default();
            // A page can't fill the file: two hundred hidden things a site is plenty.
            if veils.len() >= 200 || veils.iter().any(|v| v.selector == selector) {
                return;
            }
            veils.push(store::Veil { selector: selector.into(), label, date: store::now() });
        }
        self.hidden_changed();
    }

    fn toggle_picking(&self) {
        if self.picking.borrow().is_some() {
            return self.stop_picking();
        }
        let Some(view) = self.current_view() else { return };
        view.evaluate_javascript(PICK, Some(WORLD), None, NO_CANCEL, |_| {});
        view.grab_focus();
        self.picking.replace(Some(view));
        self.hide_banner.set_revealed(true);
    }

    fn stop_picking(&self) {
        if let Some(view) = self.picking.take() {
            view.evaluate_javascript("if (window.__searchPick) window.__searchPick();", Some(WORLD), None, NO_CANCEL, |_| {});
        }
        self.hide_banner.set_revealed(false);
    }

    fn unhide(&self, site: &str, selector: &str) {
        if let Some(veils) = self.hidden.borrow_mut().get_mut(site) {
            veils.retain(|v| v.selector != selector);
        }
        self.hidden_changed();
        if let Some(view) = self.current_view() {
            view.reload();
        }
    }

    // ---- Reading mode, find

    fn toggle_reader(self: &Rc<Self>) {
        let Some(view) = self.current_view() else { return };
        let b = self.clone();
        view.evaluate_javascript(READER, Some(WORLD), None, NO_CANCEL, move |answer| {
            if answer.is_ok_and(|a| a.to_str() == "none") {
                b.toast("There is no article to read on this page");
            }
        });
    }

    fn find(&self, step: i32) {
        let Some(finder) = self.current_view().and_then(|v| v.find_controller()) else { return };
        let text = self.find_entry.text();
        if text.is_empty() {
            finder.search_finish();
            self.find_status.set_label("");
        } else if step == 0 || finder.search_text().as_deref() != Some(text.as_str()) {
            let options = (webkit::FindOptions::CASE_INSENSITIVE | webkit::FindOptions::WRAP_AROUND).bits();
            finder.count_matches(&text, options, 9999);
            finder.search(&text, options, 9999);
        } else if step > 0 {
            finder.search_next();
        } else {
            finder.search_previous();
        }
    }

    // ---- Downloads

    fn watch_downloads(self: &Rc<Self>, network: &webkit::NetworkSession, private: bool) {
        let b = self.clone();
        network.connect_download_started(move |_, download| {
            let (b1, from) = (b.clone(), download.web_view());
            download.connect_decide_destination(move |download, suggested| {
                let folder = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"));
                let _ = std::fs::create_dir_all(&folder);
                download.set_destination(&free_name(&folder, suggested).to_string_lossy());
                // A tab opened only for the download has no page to show. It
                // goes now, once the download is on its way, not before.
                let empty = from.as_ref().filter(|view| view.back_forward_list().is_some_and(|list| list.current_item().is_none()));
                let page = empty.and_then(|view| b1.pages().into_iter().find(|page| b1.view(page).as_ref() == Some(view)));
                if let Some(page) = page {
                    b1.tab(&page, |t| t.url.clear());
                    let b1 = b1.clone();
                    glib::idle_add_local_once(move || b1.close(&page));
                }
                true
            });
            let failed = Rc::new(Cell::new(false));
            let (b2, f) = (b.clone(), failed.clone());
            download.connect_failed(move |_, trouble| {
                f.set(true);
                b2.toast(&format!("Download failed: {}", trouble.message()));
            });
            let b = b.clone();
            download.connect_finished(move |download| {
                let Some(path) = download.destination().filter(|_| !failed.get()) else { return };
                let name = Path::new(path.as_str()).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                if !private {
                    let url = download.request().and_then(|r| r.uri()).unwrap_or_default();
                    let mut downloads = b.downloads.borrow_mut();
                    downloads.insert(0, store::Keep { name: name.clone(), path: path.to_string(), url: url.into(), date: store::now() });
                    downloads.truncate(500);
                    store::write("downloads.json", &*downloads);
                }
                let toast = adw::Toast::builder().title(format!("Downloaded {name}")).button_label("Open").build();
                let opener = b.clone();
                toast.connect_button_clicked(move |_| opener.open_file(&path));
                b.toasts.add_toast(toast);
            });
        });
    }

    fn open_file(&self, path: &str) {
        gtk::FileLauncher::new(Some(&gio::File::for_path(path))).launch(Some(&self.window), NO_CANCEL, |_| {});
    }

    // ---- Panels: tabs, bookmarks, history, downloads, hidden

    /// A searchable list in a dialog. Return or a click picks a line; the
    /// button at its end, when there is one, takes it out of the list.
    fn panel(
        self: &Rc<Self>,
        title: &str,
        empty: &'static str,
        items: impl Fn(&Browser) -> Vec<Item> + 'static,
        pick: impl Fn(&Rc<Browser>, &str) + 'static,
        remove: Option<Rc<dyn Fn(&Rc<Browser>, &str)>>,
    ) {
        // No delay: Return right after typing must pick from what was typed.
        let search = gtk::SearchEntry::builder().placeholder_text("Search").search_delay(0).margin_start(12).margin_end(12).margin_bottom(8).build();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_top(4).margin_bottom(12).margin_start(12).margin_end(12).valign(gtk::Align::Start).build();
        let stack = gtk::Stack::new();
        stack.add_named(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build(), Some("list"));
        stack.add_named(&adw::StatusPage::builder().title(empty).build(), Some("empty"));
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&adw::HeaderBar::new());
        bars.add_top_bar(&search);
        bars.set_content(Some(&stack));
        let dialog = adw::Dialog::builder().title(title).content_width(560).content_height(560).child(&bars).focus_widget(&search).build();

        let keys: Rc<RefCell<Vec<String>>> = Rc::default();
        let refresh: Rc<RefCell<Box<dyn Fn()>>> = Rc::new(RefCell::new(Box::new(|| {})));
        let (b, l, s, st, k, again) = (self.clone(), list.clone(), search.clone(), stack.clone(), keys.clone(), Rc::downgrade(&refresh));
        *refresh.borrow_mut() = Box::new(move || {
            while let Some(row) = l.row_at_index(0) {
                l.remove(&row);
            }
            let needle = s.text().to_lowercase();
            // The first two hundred that match: a long history is searched, not scrolled.
            let shown: Vec<Item> = items(&b).into_iter().filter(|i| needle.is_empty() || i.title.to_lowercase().contains(&needle) || i.subtitle.to_lowercase().contains(&needle)).take(200).collect();
            st.set_visible_child_name(if shown.is_empty() { "empty" } else { "list" });
            for item in &shown {
                let row = adw::ActionRow::builder().title(&item.title).subtitle(&item.subtitle).use_markup(false).title_lines(1).subtitle_lines(1).activatable(true).build();
                if let Some(remove) = &remove {
                    let button = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Remove").valign(gtk::Align::Center).css_classes(["flat"]).build();
                    let (b, remove, key, again) = (b.clone(), remove.clone(), item.key.clone(), again.clone());
                    button.connect_clicked(move |_| {
                        remove(&b, &key);
                        if let Some(refresh) = again.upgrade() {
                            (refresh.borrow())();
                        }
                    });
                    row.add_suffix(&button);
                }
                l.append(&row);
            }
            k.replace(shown.into_iter().map(|i| i.key).collect());
        });
        (refresh.borrow())();

        let r = refresh.clone();
        search.connect_search_changed(move |_| (r.borrow())());
        let pick = Rc::new(pick);
        let (b, d, k, p) = (self.clone(), dialog.clone(), keys.clone(), pick.clone());
        list.connect_row_activated(move |_, row| {
            let key = k.borrow().get(row.index() as usize).cloned();
            d.close();
            if let Some(key) = key {
                p(&b, &key);
            }
        });
        // Return takes the first line.
        let (b, d, k) = (self.clone(), dialog.clone(), keys);
        search.connect_activate(move |_| {
            let key = k.borrow().first().cloned();
            d.close();
            if let Some(key) = key {
                pick(&b, &key);
            }
        });
        let d = dialog.clone();
        search.connect_stop_search(move |_| { d.close(); });
        let keyboard = gtk::EventControllerKey::new();
        let l = list.clone();
        keyboard.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Down {
                l.child_focus(gtk::DirectionType::TabForward);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        search.add_controller(keyboard);
        dialog.present(Some(&self.window));
    }

    fn show_tabs(self: &Rc<Self>) {
        self.panel(
            "Search Tabs",
            "No tabs match",
            |b| b.pages().iter().enumerate().map(|(i, page)| Item { title: page.title().into(), subtitle: address::editable(&b.url(page)), key: i.to_string() }).collect(),
            |b, key| {
                if let Some(page) = key.parse().ok().filter(|i| *i < b.tabs.n_pages()).map(|i| b.tabs.nth_page(i)) {
                    b.tabs.set_selected_page(&page);
                }
            },
            None,
        );
    }

    fn show_bookmarks(self: &Rc<Self>) {
        self.panel(
            "Bookmarks",
            "No bookmarks yet",
            |b| b.bookmarks.borrow().iter().map(|k| Item { title: k.title.clone(), subtitle: address::editable(&k.url), key: k.url.clone() }).collect(),
            |b, url| b.open(url),
            Some(Rc::new(|b: &Rc<Browser>, url: &str| {
                b.bookmarks.borrow_mut().retain(|k| k.url != url);
                store::write("bookmarks.json", &*b.bookmarks.borrow());
            })),
        );
    }

    fn show_history(self: &Rc<Self>) {
        self.panel(
            "History",
            "No history yet",
            |b| b.history.borrow().iter().map(|v| Item { title: if v.title.is_empty() { address::pretty(&v.url) } else { v.title.clone() }, subtitle: address::editable(&v.url), key: v.url.clone() }).collect(),
            |b, url| b.open(url),
            Some(Rc::new(|b: &Rc<Browser>, url: &str| {
                b.history.borrow_mut().retain(|v| v.url != url);
                store::write("history.json", &*b.history.borrow());
            })),
        );
    }

    fn show_downloads(self: &Rc<Self>) {
        self.panel(
            "Downloads",
            "No downloads yet",
            |b| b.downloads.borrow().iter().map(|k| Item { title: k.name.clone(), subtitle: k.path.clone(), key: k.path.clone() }).collect(),
            |b, path| b.open_file(path),
            // Out of the list; the file stays where it is.
            Some(Rc::new(|b: &Rc<Browser>, path: &str| {
                b.downloads.borrow_mut().retain(|k| k.path != path);
                store::write("downloads.json", &*b.downloads.borrow());
            })),
        );
    }

    fn show_hidden(self: &Rc<Self>) {
        let Some(site) = address::site(&self.current_url()) else { return self.toast("Nothing is hidden here.") };
        let (listed, removed) = (site.clone(), site.clone());
        self.panel(
            "Hidden on This Site",
            "Nothing is hidden here.",
            move |b| b.hidden.borrow().get(&listed).into_iter().flatten().map(|v| Item { title: v.label.clone(), subtitle: v.selector.clone(), key: v.selector.clone() }).collect(),
            |_, _| {},
            Some(Rc::new(move |b: &Rc<Browser>, selector: &str| b.unhide(&removed, selector))),
        );
    }

    // ---- The window

    /// Tabs down the left or across the top, or folded away.
    fn layout(&self) {
        let (top, folded) = {
            let settings = self.settings.borrow();
            (settings.tabs_on_top, settings.folded)
        };
        self.split.set_show_sidebar(!top && !folded);
        self.tab_bar.set_visible(top && !folded);
    }

    fn state_of(&self, name: &str, on: bool) {
        if let Some(action) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            action.set_state(&on.to_variant());
        }
    }

    fn enable(&self, name: &str, on: bool) {
        if let Some(action) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            action.set_enabled(on);
        }
    }

    /// What the buttons and the menu say about the tab in front.
    fn sync(&self) {
        let view = self.current_view();
        self.enable("back", view.as_ref().is_some_and(|v| v.can_go_back()));
        self.enable("forward", view.as_ref().is_some_and(|v| v.can_go_forward()));
        let site = address::site(&self.current_url());
        self.enable("shield", site.is_some());
        self.state_of("shield", site.is_none_or(|s| !shield::paused(&self.settings.borrow().shield_paused, &s)));
        if let Some(page) = self.current() {
            self.show_progress(&page);
        }
    }

    fn save_settings(&self) {
        store::write("settings.json", &*self.settings.borrow());
    }

    fn save(&self) {
        let mut session = store::Session { tabs: Vec::new(), active: -1 };
        let front = self.current();
        for page in self.pages() {
            let Some((url, private)) = self.tab(&page, |t| (t.url.clone(), t.private)) else { continue };
            // Private tabs are never written down.
            if private || url.is_empty() {
                continue;
            }
            if front.as_ref() == Some(&page) {
                session.active = session.tabs.len() as i32;
            }
            let title = page.title().to_string();
            let pin = page.is_pinned().then(|| title.chars().next().unwrap_or('•').to_uppercase().to_string());
            session.tabs.push(store::Entry { url, title, pin });
        }
        store::write("session.json", &session);
        if self.history_changed.replace(false) {
            store::write("history.json", &*self.history.borrow());
        }
    }

    fn save_soon(self: &Rc<Self>) {
        if self.restoring.get() || self.closing.get() || self.saving.replace(true) {
            return;
        }
        let b = self.clone();
        glib::timeout_add_seconds_local_once(1, move || {
            b.saving.set(false);
            if !b.closing.get() {
                b.save();
            }
        });
    }

    /// Last session's tabs come back, and only the one in front loads.
    fn restore(self: &Rc<Self>, opening: bool) {
        let session: store::Session = store::read("session.json");
        self.restoring.set(true);
        let pages: Vec<_> = session
            .tabs
            .iter()
            .map(|entry| {
                let page = self.add_page(&entry.url, Some(&entry.title), false, None);
                self.tabs.set_page_pinned(&page, entry.pin.is_some());
                page
            })
            .collect();
        if let Some(front) = usize::try_from(session.active).ok().and_then(|i| pages.get(i)) {
            self.tabs.set_selected_page(front);
        }
        self.restoring.set(false);
        // Started for a link: the link is the page in front, and last time's stays asleep.
        if opening {
            return;
        }
        if pages.is_empty() || session.active < 0 {
            self.new_tab("", false);
        } else {
            self.selected();
        }
    }

    fn connect(self: &Rc<Self>) {
        let b = self.clone();
        self.tabs.connect_selected_page_notify(move |_| b.selected());
        let b = self.clone();
        self.tabs.connect_close_page(move |tabs, page| {
            // Pinned tabs stay until they are unpinned, as in the tab bar.
            let closes = !page.is_pinned();
            if let Some((url, false)) = b.tab(page, |t| (t.url.clone(), t.private)).filter(|t| closes && !t.0.is_empty()) {
                b.closed.borrow_mut().push(store::Entry { url, title: page.title().into(), pin: None });
            }
            tabs.close_page_finish(page, closes);
            glib::Propagation::Stop
        });
        let b = self.clone();
        self.tabs.connect_page_detached(move |tabs, page, _| {
            if b.closing.get() {
                return;
            }
            // Taken out of its holder, the page and its process are really gone.
            let tab = b.state.borrow_mut().remove(page);
            if let Some(tab) = tab {
                tab.holder.set_child(gtk::Widget::NONE);
                // Checked in development builds: nothing may still hold it a moment later.
                if let Some(view) = tab.view.as_ref().filter(|_| cfg!(debug_assertions)).map(|view| view.downgrade()) {
                    glib::timeout_add_seconds_local_once(2, move || {
                        if let Some(view) = view.upgrade() {
                            eprintln!("search: a closed tab's page is still held ({} times)", view.ref_count() - 1);
                        }
                    });
                }
            }
            if tabs.n_pages() == 0 {
                b.new_tab("", false);
            }
            b.save_soon();
        });
        let b = self.clone();
        self.tabs.connect_page_reordered(move |_, _, _| b.save_soon());
        let b = self.clone();
        self.tabs.connect_setup_menu(move |_, page| {
            if let Some(page) = page {
                b.state_of("menu-pin", page.is_pinned());
                b.menu_page.replace(Some(page.clone()));
            }
        });

        // The row of tabs down the left is the same row, drawn as a list.
        let b = self.clone();
        self.list.bind_model(Some(&self.tabs.pages()), move |object| {
            let page = object.downcast_ref::<adw::TabPage>().expect("a tab").clone();
            let line = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(8).build();
            // The site's icon, or its letter until it has one.
            let icon = gtk::Image::builder().pixel_size(16).build();
            page.bind_property("icon", &icon, "gicon").sync_create().build();
            let letter = adw::Avatar::builder().size(16).show_initials(true).build();
            page.bind_property("title", &letter, "text").sync_create().build();
            page.bind_property("icon", &icon, "visible").transform_to(|_, icon: Option<gio::Icon>| Some(icon.is_some())).sync_create().build();
            page.bind_property("icon", &letter, "visible").transform_to(|_, icon: Option<gio::Icon>| Some(icon.is_none())).sync_create().build();
            line.append(&letter);
            let title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build();
            page.bind_property("title", &title, "label").sync_create().build();
            page.bind_property("title", &title, "tooltip-text").sync_create().build();
            let pin = gtk::Image::builder().icon_name("view-pin-symbolic").css_classes(["dim-label"]).build();
            page.bind_property("pinned", &pin, "visible").sync_create().build();
            let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close Tab").valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
            page.bind_property("pinned", &close, "visible").sync_create().invert_boolean().build();
            let (b2, p) = (b.clone(), page.clone());
            close.connect_clicked(move |_| b2.close(&p));
            line.append(&icon);
            line.append(&title);
            line.append(&pin);
            line.append(&close);
            let row = gtk::ListBoxRow::builder().child(&line).build();

            let menu = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
            let (b2, r) = (b.clone(), row.clone());
            menu.connect_pressed(move |_, _, x, y| {
                b2.state_of("menu-pin", page.is_pinned());
                b2.menu_page.replace(Some(page.clone()));
                let popover = gtk::PopoverMenu::from_model(Some(&b2.tab_menu));
                popover.set_parent(&r);
                popover.set_has_arrow(false);
                popover.set_halign(gtk::Align::Start);
                popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                popover.connect_closed(|popover| {
                    // After the menu's action has run.
                    let popover = popover.clone();
                    glib::idle_add_local_once(move || popover.unparent());
                });
                popover.popup();
            });
            row.add_controller(menu);
            row.upcast()
        });
        let b = self.clone();
        self.list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            let page = b.tabs.nth_page(row.index());
            if b.current().as_ref() != Some(&page) {
                b.tabs.set_selected_page(&page);
            }
        });
        let b = self.clone();
        self.tabs.pages().connect_items_changed(move |_, _, _, _| {
            if let Some(page) = b.current() {
                b.list.select_row(b.list.row_at_index(b.tabs.page_position(&page)).as_ref());
            }
        });

        // The field.
        let b = self.clone();
        self.field.connect_changed(move |_| b.typing());
        let b = self.clone();
        self.field.connect_activate(move |field| {
            let chosen = b.suggestion_list.selected_row().filter(|_| b.suggestions.is_visible()).and_then(|row| b.suggested.borrow().get(row.index() as usize).cloned());
            b.go(&chosen.unwrap_or_else(|| field.text().to_string()));
        });
        let b = self.clone();
        self.suggestion_list.connect_row_activated(move |_, row| {
            let url = b.suggested.borrow().get(row.index() as usize).cloned();
            if let Some(url) = url {
                b.go(&url);
            }
        });
        let keyboard = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let b = self.clone();
        keyboard.connect_key_pressed(move |_, key, _, _| {
            let open = b.suggestions.is_visible();
            match key {
                gdk::Key::Down | gdk::Key::Up if open => {
                    let count = b.suggested.borrow().len() as i32;
                    let at = b.suggestion_list.selected_row().map_or(-1, |row| row.index());
                    let next = if key == gdk::Key::Down { at + 1 } else { at - 1 };
                    // Past either end is back in the field, with nothing chosen.
                    b.suggestion_list.select_row(b.suggestion_list.row_at_index(next).filter(|_| next < count).as_ref());
                    glib::Propagation::Stop
                }
                gdk::Key::Escape => {
                    if open {
                        b.suggestions.popdown();
                    } else {
                        b.show_address(true);
                        if let Some(view) = b.current_view() {
                            view.grab_focus();
                        }
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        self.field.add_controller(keyboard);
        let focus = gtk::EventControllerFocus::new();
        let b = self.clone();
        focus.connect_leave(move |_| b.suggestions.popdown());
        self.field.add_controller(focus);

        // Find.
        let b = self.clone();
        self.find_entry.connect_search_changed(move |_| b.find(0));
        let b = self.clone();
        self.find_entry.connect_activate(move |_| b.find(1));
        let b = self.clone();
        self.find_entry.connect_next_match(move |_| b.find(1));
        let b = self.clone();
        self.find_entry.connect_previous_match(move |_| b.find(-1));
        let b = self.clone();
        self.find_bar.connect_search_mode_enabled_notify(move |bar| {
            if !bar.is_search_mode() {
                b.find_entry.set_text("");
                if let Some(view) = b.current_view() {
                    view.grab_focus();
                }
            }
        });

        let b = self.clone();
        self.hide_banner.connect_button_clicked(move |_| b.stop_picking());

        let b = self.clone();
        self.window.connect_close_request(move |window| {
            b.closing.set(true);
            {
                let mut settings = b.settings.borrow_mut();
                (settings.width, settings.height) = window.default_size();
            }
            b.save_settings();
            b.save();
            glib::Propagation::Proceed
        });
    }

    fn actions(self: &Rc<Self>, app: &adw::Application) {
        let add = |name: &str, keys: &[&str], state: Option<bool>, run: Box<dyn Fn(&Rc<Browser>)>| {
            let action = match state {
                Some(on) => gio::SimpleAction::new_stateful(name, None, &on.to_variant()),
                None => gio::SimpleAction::new(name, None),
            };
            let b = self.clone();
            action.connect_activate(move |_, _| run(&b));
            self.window.add_action(&action);
            app.set_accels_for_action(&format!("win.{name}"), keys);
        };
        macro_rules! action {
            ($name:literal, $keys:expr, $run:expr) => {
                add($name, &$keys, None, Box::new($run))
            };
            ($name:literal, $keys:expr, $state:expr, $run:expr) => {
                add($name, &$keys, Some($state), Box::new($run))
            };
        }
        let none: [&str; 0] = [];

        action!("new-tab", ["<Ctrl>t"], |b| drop(b.new_tab("", false)));
        action!("new-private-tab", ["<Ctrl><Shift>n"], |b| drop(b.new_tab("", true)));
        action!("close-tab", ["<Ctrl>w"], |b| {
            if let Some(page) = b.current() {
                b.close(&page);
            }
        });
        action!("reopen-tab", ["<Ctrl><Shift>t"], |b| {
            let last = b.closed.borrow_mut().pop();
            if let Some(last) = last {
                let page = b.add_page(&last.url, Some(&last.title), false, None);
                b.tabs.set_selected_page(&page);
            }
        });
        action!("duplicate-tab", ["<Ctrl>d"], |b| {
            if let Some(page) = b.current() {
                b.duplicate(&page);
            }
        });
        action!("switch-tab", ["<Ctrl>k"], |b| b.show_tabs());
        action!("next-tab", ["<Ctrl><Shift>bracketright", "<Ctrl>braceright", "<Ctrl>Page_Down"], |b| { b.tabs.select_next_page(); });
        action!("previous-tab", ["<Ctrl><Shift>bracketleft", "<Ctrl>braceleft", "<Ctrl>Page_Up"], |b| { b.tabs.select_previous_page(); });
        action!("address", ["<Ctrl>l", "<Alt>d", "F6"], |b| { b.field.grab_focus(); });
        action!("back", ["<Ctrl>bracketleft", "<Alt>Left"], |b| {
            if let Some(view) = b.current_view() {
                view.go_back();
            }
        });
        action!("forward", ["<Ctrl>bracketright", "<Alt>Right"], |b| {
            if let Some(view) = b.current_view() {
                view.go_forward();
            }
        });
        action!("reload", ["<Ctrl>r", "F5"], |b| {
            if let Some(view) = b.current_view() {
                view.reload();
            }
        });
        action!("reload-origin", ["<Ctrl><Alt>r", "<Ctrl>F5"], |b| {
            if let Some(view) = b.current_view() {
                view.reload_bypass_cache();
            }
        });
        action!("copy-address", ["<Ctrl><Shift>c"], |b| {
            let url = b.current_url();
            if !url.is_empty() {
                b.window.clipboard().set_text(&url);
                b.toast("Address copied");
            }
        });
        action!("paste-go", ["<Ctrl><Shift>v"], |b| {
            let b = b.clone();
            b.window.clipboard().read_text_async(NO_CANCEL, move |text| {
                if let Ok(Some(text)) = text {
                    b.go(&text);
                }
            });
        });

        action!("tabs-in-sidebar", ["<Ctrl><Shift>s"], !self.settings.borrow().tabs_on_top, |b| {
            let top = {
                let mut settings = b.settings.borrow_mut();
                settings.tabs_on_top = !settings.tabs_on_top;
                settings.folded = false;
                settings.tabs_on_top
            };
            b.state_of("tabs-in-sidebar", !top);
            b.layout();
            b.save_settings();
        });
        action!("fold", ["<Ctrl>s"], |b| {
            {
                let mut settings = b.settings.borrow_mut();
                settings.folded = !settings.folded;
            }
            b.layout();
            b.save_settings();
        });

        action!("bookmark", ["<Ctrl><Shift>b"], |b| {
            let Some(page) = b.current().filter(|page| !b.url(page).is_empty()) else { return };
            let url = b.url(&page);
            let had = {
                let mut bookmarks = b.bookmarks.borrow_mut();
                let had = bookmarks.iter().any(|k| k.url == url);
                if had {
                    bookmarks.retain(|k| k.url != url);
                } else {
                    bookmarks.insert(0, store::Bookmark { title: page.title().into(), url });
                }
                store::write("bookmarks.json", &*bookmarks);
                had
            };
            b.toast(if had { "Bookmark removed" } else { "Bookmarked" });
        });
        action!("bookmarks", ["<Ctrl><Shift>o"], |b| b.show_bookmarks());
        action!("history", ["<Ctrl>y"], |b| b.show_history());
        action!("downloads", ["<Ctrl><Shift>j"], |b| b.show_downloads());

        action!("reader", ["<Ctrl><Shift>r"], |b| b.toggle_reader());
        action!("find", ["<Ctrl>f"], |b| {
            if b.current_view().is_some() {
                b.find_bar.set_search_mode(true);
                b.find_entry.grab_focus();
            }
        });
        action!("find-next", ["<Ctrl>g"], |b| b.find(1));
        action!("find-previous", ["<Ctrl><Shift>g"], |b| b.find(-1));
        action!("hide", ["<Ctrl><Shift>h"], |b| b.toggle_picking());
        action!("hidden", ["<Ctrl><Shift>u"], |b| b.show_hidden());
        action!("shield", none, true, |b| b.toggle_shield());

        action!("zoom-in", ["<Ctrl>plus", "<Ctrl>equal"], |b| {
            if let Some(view) = b.current_view() {
                view.set_zoom_level((view.zoom_level() * 1.1).min(5.0));
            }
        });
        action!("zoom-out", ["<Ctrl>minus"], |b| {
            if let Some(view) = b.current_view() {
                view.set_zoom_level((view.zoom_level() / 1.1).max(0.3));
            }
        });
        action!("zoom-reset", ["<Ctrl>0"], |b| {
            if let Some(view) = b.current_view() {
                view.set_zoom_level(1.0);
            }
        });
        action!("print", ["<Ctrl>p"], |b| {
            if let Some(view) = b.current_view() {
                webkit::PrintOperation::new(&view).run_dialog(Some(&b.window));
            }
        });
        action!("inspector", ["<Ctrl><Shift>i", "<Ctrl><Alt>i", "F12"], |b| {
            if let Some(inspector) = b.current_view().and_then(|v| v.inspector()) {
                inspector.show();
            }
        });
        action!("about", none, |b| {
            adw::AboutDialog::builder()
                .application_name("Search")
                .application_icon(APP_ID)
                .version(env!("CARGO_PKG_VERSION"))
                .developer_name("Office Commun")
                .comments("A small, fast, quiet web browser. This is the unofficial Linux port, on WebKitGTK.")
                .website("https://github.com/KoukeNeko/Search")
                .license_type(gtk::License::MitX11)
                .build()
                .present(Some(&b.window));
        });
        action!("quit", ["<Ctrl>q"], |b| b.window.close());

        // The tab a menu was opened on, rather than the one in front.
        action!("menu-pin", none, false, |b| {
            let page = b.menu_page.borrow().clone();
            if let Some(page) = page {
                b.tabs.set_page_pinned(&page, !page.is_pinned());
                b.save_soon();
            }
        });
        action!("menu-duplicate", none, |b| {
            let page = b.menu_page.borrow().clone();
            if let Some(page) = page {
                b.duplicate(&page);
            }
        });
        action!("menu-close", none, |b| {
            let page = b.menu_page.borrow().clone();
            if let Some(page) = page {
                // Asked for by name, a pinned tab closes too.
                b.tabs.set_page_pinned(&page, false);
                b.close(&page);
            }
        });

        // Ctrl+1 to 8 jump to that tab, Ctrl+9 to the last.
        let jump = gio::SimpleAction::new("tab", Some(glib::VariantTy::INT32));
        let b = self.clone();
        jump.connect_activate(move |_, n| {
            let n = n.and_then(|n| n.get::<i32>()).unwrap_or(1);
            let count = b.tabs.n_pages();
            if count > 0 {
                b.tabs.set_selected_page(&b.tabs.nth_page(if n >= 9 { count - 1 } else { (n - 1).min(count - 1) }));
            }
        });
        self.window.add_action(&jump);
        for n in 1..=9 {
            app.set_accels_for_action(&format!("win.tab({n})"), &[&format!("<Ctrl>{n}")]);
        }

        let engine = gio::SimpleAction::new_stateful("engine", Some(glib::VariantTy::STRING), &self.settings.borrow().engine.to_variant());
        let b = self.clone();
        engine.connect_activate(move |action, chosen| {
            let Some(chosen) = chosen.and_then(|c| c.get::<String>()) else { return };
            action.set_state(&chosen.to_variant());
            b.settings.borrow_mut().engine = chosen;
            b.save_settings();
        });
        self.window.add_action(&engine);
    }
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    let browser: Rc<RefCell<Option<Rc<Browser>>>> = Rc::default();
    let window = move |app: &adw::Application, opening: bool| -> Rc<Browser> {
        let b = browser.borrow_mut().get_or_insert_with(|| Browser::build(app, opening)).clone();
        b.window.present();
        b
    };
    let activate = window.clone();
    app.connect_activate(move |app| drop(activate(app, false)));
    // Links from other apps, and addresses on the command line.
    app.connect_open(move |app, files, _| {
        let b = window(app, true);
        for file in files {
            b.open(&file.uri());
        }
    });
    app.run()
}
