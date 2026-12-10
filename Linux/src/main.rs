//! Search for Linux: one field, tabs down the left, nothing in the way.
//! A GTK 4 / libadwaita window around WebKitGTK, after the Mac app.

mod address;
mod agent;
mod bookmarks;
mod cards;
mod logins;
mod sqlite;
mod crx;
mod devices;
mod extensions;
mod extras;
mod filters;
mod float;
mod framerate;
mod hotkey;
mod windows;
mod folders;
mod fuzzy;
mod groups;
mod history;
mod home;
mod lighthouse;
mod live;
mod markdown;
mod omni;
mod onewindow;
mod owner;
mod passwords;
mod permissions;
mod popunders;
mod prefs;
mod proxy;
mod pull_request;
mod recorder;
mod secrets;
mod session_cookies;
mod shield;
mod shortcuts;
mod site_data;
mod snap;
mod spaces;
mod split;
mod store;
mod syncing;

use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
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

const YOUTUBE: &[&str] = &["*://youtube.com/*", "*://www.youtube.com/*", "*://m.youtube.com/*", "*://music.youtube.com/*", "*://youtube-nocookie.com/*", "*://www.youtube-nocookie.com/*"];

thread_local! {
    /// The batch the tabs closing now are remembered in (0 alone), and the last one given (`close_tabs`).
    static BATCH: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    /// Downloads on their way, which quitting would stop; and quitting agreed to anyway.
    static DOWNLOADING: RefCell<Vec<webkit::Download>> = const { RefCell::new(Vec::new()) };
    static QUIT_AGREED: Cell<bool> = const { Cell::new(false) };
    /// Each page's colour along its top, sampled with Show only the site (`sample_top`).
    static PAGE_COLOURS: RefCell<HashMap<adw::TabPage, (u8, u8, u8)>> = RefCell::default();    /// What goes on and off a tab with the block list: the ad-wall fakes in the page's own world on
    /// the few sites they list, YouTube's in its frames (`youtube.js` there, `youtube-mute.js` in ours).
    static WITH_SHIELD: [webkit::UserScript; 3] = {
        use webkit::{UserContentInjectedFrames::*, UserScriptInjectionTime::Start};
        [
            webkit::UserScript::new(include_str!("adwalls.js"), TopFrame, Start, &["*://youmath.it/*", "*://*.youmath.it/*", "*://chimica-online.it/*", "*://*.chimica-online.it/*"], &[]),
            webkit::UserScript::new(include_str!("youtube.js"), AllFrames, Start, YOUTUBE, &[]),
            webkit::UserScript::for_world(include_str!("youtube-mute.js"), AllFrames, Start, WORLD, YOUTUBE, &[]),
        ]
    };
}

struct Tab {
    /// What extensions call the tab.
    id: u32,
    holder: adw::Bin,
    /// None until the tab is first looked at: a tab not yet clicked costs nothing.
    view: Option<webkit::WebView>,
    url: String,
    private: bool,
    /// Whether the block list is on this tab's pages right now.
    shielded: bool,
    /// Renamed by hand: the page's own title no longer replaces the name.
    named: bool,
    /// When it was last in front, for sleeping when idle (extras.rs).
    seen: u64,
    /// The folder a pinned tab is in (folders.rs); empty for none.
    folder: String,
    /// Where a pinned tab was when pinned; empty for one not pinned.
    home: String,
    /// The tab group it is in (groups.rs), by its id; empty for none.
    group: String,
    /// The address its page was put away at by Ctrl+W, in its group (groups.rs).
    put_away: String,
    /// The device toolbar's emulation, while it is up (devices.rs).
    device: Option<devices::Emu>,
    /// The address whose page changed its icon after loading (extras.rs live_icon): WebKit's own
    /// icon for it no longer replaces that one.
    live_icon: String,
    /// Its page's frames holding form entries typed and not sent, by drafts.js's id for each: a
    /// frame's fields are told from the frame, as nothing here can ask one (groups.rs).
    draft_frames: HashSet<String>,
    /// Silenced by hand: put on each page it is made with, before it loads (the Mac's Tab.muted).
    muted: bool,
    /// When its page last played sound, so a paused player sleeps late (extras.rs watch_sleep).
    heard: u64,
    /// Its page's own history, back, forward and scroll, while it has no page (asleep, a copy, or
    /// reopened): the next page made takes it up (the Mac's Tab.memory). In memory only.
    kept: Option<webkit::WebViewSessionState>,
}

/// What View › Show Toolbar off moves to the sidebar's top (`show_toolbar`), as Arc's: the page's
/// buttons and the window's in the sidebar's header bar, the address under it, the space at its foot.
struct SideTop {
    header: adw::HeaderBar,
    buttons: gtk::Box,
    window_buttons: gtk::Box,
    field_row: gtk::Box,
    /// The field and what goes before it, and the clamp it sits in above the page.
    field_line: gtk::Box,
    clamp: adw::Clamp,
    foot: gtk::Box,
    edge: gtk::Box,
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
    /// The tab menu's Move to Group, made for the tab it is opened on (groups.rs).
    group_menu: gio::Menu,
    /// The row's tab groups, in their order (groups.rs).
    groups: RefCell<Vec<store::Group>>,
    field: gtk::Entry,
    suggestions: gtk::Popover,
    suggestion_list: gtk::ListBox,
    suggested: RefCell<Vec<String>>,
    find_bar: gtk::SearchBar,
    find_entry: gtk::SearchEntry,
    find_status: gtk::Label,
    hide_banner: adw::Banner,
    toasts: adw::ToastOverlay,
    /// Where a link the pointer is on goes, in the page's corner.
    status: gtk::Label,

    network: webkit::NetworkSession,
    context: webkit::WebContext,
    web_settings: webkit::Settings,
    filters: webkit::UserContentFilterStore,
    filter: Rc<RefCell<Option<webkit::UserContentFilter>>>,
    /// Pages asked for before the block list was ready wait here for it.
    held: RefCell<Option<Vec<(webkit::WebView, String)>>>,

    state: RefCell<HashMap<adw::TabPage, Tab>>,
    closed: RefCell<Vec<store::Entry>>,
    menu_page: RefCell<Option<adw::TabPage>>,
    picking: RefCell<Option<webkit::WebView>>,
    // Shared by every window of the profile (windows.rs).
    settings: Rc<RefCell<store::Settings>>,
    history: Rc<RefCell<Vec<store::Visit>>>,
    bookmarks: Rc<RefCell<Vec<store::Bookmark>>>,
    hidden: Rc<RefCell<store::Hidden>>,
    downloads: Rc<RefCell<Vec<store::Keep>>>,
    /// The field is being filled by Search, not typed in.
    filling: Cell<bool>,
    typed: RefCell<String>,
    restoring: Cell<bool>,
    closing: Cell<bool>,
    saving: Cell<bool>,
    history_changed: Cell<bool>,
    next_tab: Cell<u32>,

    // Chrome extensions (extensions.rs).
    exts: Rc<RefCell<Vec<extensions::Ext>>>,
    /// The message handlers each tab's content manager has, so none is registered twice.
    ext_wired: RefCell<HashMap<webkit::UserContentManager, std::collections::HashSet<String>>>,
    native_ports: RefCell<HashMap<String, (String, gio::Subprocess)>>,
    ext_box: gtk::Box,
    ext_puzzle: gtk::MenuButton,
    side_panel: adw::Bin,
    store_banner: adw::Banner,

    /// Split View (split.rs): the two tabs side by side, and whether the right one has the keyboard.
    pair: RefCell<Vec<adw::TabPage>>,
    focus: Cell<usize>,
    /// The right side was picked from the list: the left tab is shown with it in front.
    redirect: Cell<bool>,
    // Spaces (spaces.rs) and the Bookmarks menu's list (bookmarks.rs).
    spaces: Rc<RefCell<store::Spaces>>,
    spaces_menu: gio::Menu,
    /// Other profiles' spaces, with profiles in one window (onewindow.rs).
    profiles_menu: gio::Menu,
    space_button: gtk::MenuButton,
    marks_menu: gio::Menu,
    /// Bookmarks under the tabs (home.rs), and your own CSS per site (extras.rs).
    marks_bar: gtk::Box,
    site_styles: Rc<RefCell<HashMap<String, String>>>,
    /// The site the field searches after its name and Tab (omni.rs), and which typing the engine's answer is for.
    site_search: RefCell<Option<(String, String)>>,
    site_chip: gtk::Button,
    /// With Show only the site: the link before the field that copies the whole address, the
    /// row above the page it tints with the page's own colour, and whether the field is typed in.
    copy_link: gtk::Button,
    header: adw::HeaderBar,
    side_top: SideTop,
    field_focus: gtk::EventControllerFocus,
    suggest_gen: Cell<u32>,
    /// "Wi-Fi sign-in required" (extras.rs).
    portal_banner: adw::Banner,
    /// "example.org is sharing your screen", at the window's foot (permissions.rs).
    share_banner: adw::Banner,
    /// The device toolbar over the page (devices.rs).
    device_bar: devices::Bar,
    /// The Recorder's window, once opened (recorder.rs).
    recorder: RefCell<Option<Rc<recorder::Recorder>>>,
    /// Lighthouse's window, once opened (lighthouse.rs).
    lighthouse: RefCell<Option<Rc<lighthouse::Lighthouse>>>,
    /// Extension DevTools' window, once opened (extensions/devtools.rs).
    devtools: RefCell<Option<Rc<extensions::devtools::DevTools>>>,
    /// The profile's first window, which keeps session.json, the extensions' pages and the timers;
    /// another is one opened beside it (windows.rs).
    first: bool,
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

/// The first web place, history before bookmarks, that reads as `completed` once its scheme,
/// www. and a last / are off it: its own address. The field finishes a site alone from a page
/// inside it (`completion`): then the first place on that site, at its front door with its own
/// scheme and www.
fn finished<'a>(completed: &str, places: impl Iterator<Item = &'a str>) -> Option<String> {
    let text = completed.trim().trim_end_matches('/');
    if text.is_empty() {
        return None;
    }
    let web: Vec<&str> = places.filter(|url| url.starts_with("http://") || url.starts_with("https://")).collect();
    let site = |url: &str| bare(url).split(['/', '?', '#']).next().unwrap_or("").eq_ignore_ascii_case(text);
    web.iter().find(|url| bare(url).trim_end_matches('/').eq_ignore_ascii_case(text)).map(|url| url.to_string()).or_else(|| {
        let url = web.iter().find(|url| site(url))?;
        let (scheme, rest) = url.split_once("://")?;
        Some(format!("{scheme}://{}/", rest.split(['/', '?', '#']).next()?))
    })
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
    /// The profile's first window, or with `twin` another beside it, sharing its settings, history,
    /// bookmarks, spaces and pages' engine, with `session`'s tabs.
    fn build(app: &adw::Application, opening: bool, twin: Option<(&Rc<Browser>, store::Session)>) -> Rc<Browser> {
        let first = twin.is_none();
        let settings = twin.as_ref().map_or_else(|| Rc::new(RefCell::new(store::read::<store::Settings>("settings.json"))), |(b, _)| b.settings.clone());

        // The one field.
        let field = gtk::Entry::builder().placeholder_text("Search or enter address").hexpand(true).build();
        let suggestion_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).can_focus(false).build();
        let suggestions = gtk::Popover::builder().autohide(false).has_arrow(false).can_focus(false).position(gtk::PositionType::Bottom).child(&suggestion_list).build();
        suggestions.set_parent(&field);

        let menu = gio::Menu::new();
        menu.append_section(None, &menu_of(&[("New Tab", "win.new-tab"), ("New Window", "win.new-window"), ("New Private Tab", "win.new-private-tab"), ("Reopen Closed Tab", "win.reopen-tab"), ("Search Tabs…", "win.switch-tab")]));
        menu.append_section(None, &menu_of(&[("Add This Page", "win.bookmark"), ("Show Bookmarks…", "win.bookmarks"), ("Show History…", "win.history"), ("Downloads…", "win.downloads")]));
        menu.append_section(None, &menu_of(&[("Reading Mode", "win.reader"), ("Find on Page…", "win.find"), ("Hide Elements…", "win.hide"), ("Hidden on This Site…", "win.hidden"), ("Block Ads on This Site", "win.shield"), ("Dark Pages on This Site", "win.dusk"), ("Style This Site…", "win.site-style")]));
        let engines = gio::Menu::new();
        for (id, name, _) in address::ENGINES {
            engines.append(Some(name), Some(&format!("win.engine::{id}")));
        }
        let view_menu = menu_of(&[("Show Tabs in Sidebar", "win.tabs-in-sidebar"), ("Tabs as Icons Only", "win.tabs-icons"), ("Show Tab Memory on Hover", "win.tab-memory"), ("Hide Sidebar", "win.fold"), ("Show Toolbar", "win.toolbar")]);
        view_menu.append_submenu(Some("Search Engine"), &engines);
        menu.append_section(None, &view_menu);
        menu.append_section(None, &menu_of(&[("Split View", "win.split"), ("Split Above and Below", "win.split-stack"), ("Extensions…", "win.extensions"), ("Capture…", "win.capture"), ("Print…", "win.print"), ("Web Inspector", "win.inspector"), ("Device Toolbar", "win.device-toolbar"), ("Recorder", "win.recorder"), ("Lighthouse", "win.lighthouse"), ("Extension DevTools", "win.extension-devtools")]));
        menu.append_section(None, &menu_of(&[("Settings", "win.settings"), ("About Search", "app.about")]));
        // One Bookmarks menu for every window, the menu bar's.
        let marks_menu = twin.as_ref().map_or_else(gio::Menu::new, |(b, _)| b.marks_menu.clone());
        let spaces_menu = gio::Menu::new();
        let spaces_all = gio::Menu::new();
        spaces_all.append_section(None, &spaces_menu);
        let profiles_menu = gio::Menu::new();
        spaces_all.append_section(None, &profiles_menu);
        let colours = gio::Menu::new();
        for (i, (name, _)) in spaces::COLOURS.iter().enumerate() {
            let item = gio::MenuItem::new(Some(name), None);
            item.set_action_and_target_value(Some("win.space-colour"), Some(&(i as i32).to_variant()));
            colours.append_item(&item);
        }
        colours.append_section(None, &menu_of(&[("Gradient…", "win.space-gradient")]));
        let space_items = menu_of(&[("New Space…", "win.new-space"), ("Rename Space…", "win.rename-space")]);
        space_items.append_submenu(Some("Colour"), &colours);
        // Whether its tabs share the other spaces' cookies or keep their own (spaces.rs).
        let sign_ins = gio::Menu::new();
        for (label, shared) in [("Signed In with Your Other Spaces", true), ("Signed Out, with Its Own Cookies", false)] {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some("win.space-sign-ins"), Some(&shared.to_variant()));
            sign_ins.append_item(&item);
        }
        space_items.append_submenu(Some("Sign-ins"), &sign_ins);
        space_items.append_item(&gio::MenuItem::new(Some("Sites for This Space…"), Some("win.space-sites")));
        space_items.append_item(&gio::MenuItem::new(Some("Delete Space…"), Some("win.delete-space")));
        spaces_all.append_section(None, &space_items);
        menu.insert_submenu(1, Some("Spaces"), &spaces_all);

        let header = adw::HeaderBar::new();
        header.pack_start(&icon_button("sidebar-show-symbolic", "Hide Sidebar", "win.fold"));
        header.pack_start(&icon_button("go-previous-symbolic", "Back", "win.back"));
        header.pack_start(&icon_button("go-next-symbolic", "Forward", "win.forward"));
        header.pack_start(&icon_button("view-refresh-symbolic", "Reload Page", "win.reload"));
        let site_chip = gtk::Button::builder().visible(false).valign(gtk::Align::Center).tooltip_text("Stop searching this site").css_classes(["suggested-action"]).build();
        let field_line = gtk::Box::builder().spacing(6).build();
        let copy_link = gtk::Button::builder().icon_name("insert-link-symbolic").tooltip_text("Copy Address").action_name("win.copy-address").valign(gtk::Align::Center).css_classes(["flat"]).visible(false).build();
        field_line.append(&site_chip);
        field_line.append(&copy_link);
        field_line.append(&field);
        let field_focus = gtk::EventControllerFocus::new();
        field.add_controller(field_focus.clone());
        let clamp = adw::Clamp::builder().maximum_size(720).hexpand(true).child(&field_line).build();
        header.set_title_widget(Some(&clamp));
        // With Show Toolbar off, the sidebar's top has the page's buttons and the window's (`show_toolbar`).
        let side_buttons = gtk::Box::builder().visible(false).build();
        for (icon, tip, action) in [("sidebar-show-symbolic", "Hide Sidebar", "win.fold"), ("go-previous-symbolic", "Back", "win.back"), ("go-next-symbolic", "Forward", "win.forward"), ("view-refresh-symbolic", "Reload Page", "win.reload")] {
            side_buttons.append(&icon_button(icon, tip, action));
        }
        let window_buttons = gtk::Box::builder().visible(false).build();
        // Where the desktop has a menu bar of its own, the menus are there and not in the window.
        if !global_menu_bar() {
            header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Main Menu").primary(true).menu_model(&menu).build());
            window_buttons.append(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Main Menu").menu_model(&menu).build());
        }
        window_buttons.append(&gtk::WindowControls::new(gtk::PackType::End));
        // Extensions pinned to the toolbar, then the puzzle with all of them.
        let ext_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let ext_puzzle = gtk::MenuButton::builder().icon_name("application-x-addon-symbolic").tooltip_text("Extensions").build();
        header.pack_end(&ext_box);

        let tab_menu = gio::Menu::new();
        let tab_part = menu_of(&[("Pin Tab", "win.menu-pin"), ("Rename Tab…", "win.menu-rename"), ("Duplicate Tab", "win.menu-duplicate"), ("Put Tab to Sleep", "win.menu-sleep"), ("Show Beside This Tab", "win.menu-split"), ("Move to Folder…", "win.menu-folder")]);
        let group_menu = gio::Menu::new();
        tab_part.append_submenu(Some("Move to Group"), &group_menu);
        tab_menu.append_section(None, &tab_part);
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
        let store_banner = adw::Banner::builder().title("This extension can be added to Search.").button_label("Add to Search").build();

        let toasts = adw::ToastOverlay::new();
        // Scrolling only while a device bigger than the window is shown (devices.rs); no kinetic
        // scrolling, so a touch drag stays the page's.
        toasts.set_child(Some(&gtk::ScrolledWindow::builder().child(&tabs).hscrollbar_policy(gtk::PolicyType::Never).vscrollbar_policy(gtk::PolicyType::Never).kinetic_scrolling(false).build()));
        let status = gtk::Label::builder().visible(false).halign(gtk::Align::Start).valign(gtk::Align::End).margin_start(6).margin_bottom(6).ellipsize(pango::EllipsizeMode::Middle).max_width_chars(80).css_classes(["osd", "toolbar", "caption"]).can_target(false).build();
        let page_area = gtk::Overlay::builder().child(&toasts).hexpand(true).build();
        page_area.add_overlay(&status);
        // An extension's side panel, beside the page.
        let side_panel = adw::Bin::builder().visible(false).build();
        let beside = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        beside.append(&page_area);
        beside.append(&side_panel);
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&header);
        bars.add_top_bar(&tab_bar);
        let marks_bar = gtk::Box::builder().spacing(2).margin_start(6).margin_end(6).visible(settings.borrow().bookmarks_bar).css_classes(["toolbar"]).build();
        bars.add_top_bar(&marks_bar);
        bars.add_top_bar(&find_bar);
        let device_bar = devices::Bar::new();
        bars.add_top_bar(&device_bar.bar);
        bars.add_top_bar(&hide_banner);
        bars.add_top_bar(&store_banner);
        let portal_banner = adw::Banner::builder().title("Wi-Fi sign-in required").button_label("Open Login Page").build();
        bars.add_top_bar(&portal_banner);
        let share_banner = adw::Banner::builder().button_label("Stop").build();
        bars.add_bottom_bar(&share_banner);
        bars.set_content(Some(&beside));

        // Tabs down the left.
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["navigation-sidebar"]).build();
        let side_header = adw::HeaderBar::builder().show_title(false).build();
        side_header.pack_end(&window_buttons);
        side_header.pack_end(&icon_button("tab-new-symbolic", "New Tab", "win.new-tab"));
        side_header.pack_start(&side_buttons);
        // Which space this is, and the others; shown once there is more than one.
        let space_button = gtk::MenuButton::builder().menu_model(&spaces_all).tooltip_text("Spaces").css_classes(["flat"]).visible(false).build();
        side_header.pack_start(&space_button);
        // Washed with the space's colour (spaces.rs), as `bars` is above the page.
        let side = adw::ToolbarView::builder().css_classes(["space-side"]).build();
        bars.add_css_class("space-bars");
        side.add_top_bar(&side_header);
        let field_row = gtk::Box::builder().spacing(6).visible(false).css_classes(["toolbar"]).build();
        side.add_top_bar(&field_row);
        let side_foot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        side.add_bottom_bar(&side_foot);
        // The page's left edge with the sidebar folded and Show Toolbar off: the pointer there brings it out.
        let edge = gtk::Box::builder().width_request(6).halign(gtk::Align::Start).visible(false).build();
        page_area.add_overlay(&edge);
        let side_top = SideTop { header: side_header, buttons: side_buttons, window_buttons, field_row, field_line, clamp, foot: side_foot, edge };
        side.set_content(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build()));

        let split = adw::OverlaySplitView::builder().sidebar(&side).content(&bars).min_sidebar_width(220.0).max_sidebar_width(280.0).build();
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Search")
            .icon_name(APP_ID)
            .default_width(settings.borrow().width)
            .default_height(settings.borrow().height)
            .width_request(360)
            .height_request(300)
            .content(&split)
            .build();

        let (network, context, web_settings) = match &twin {
            Some((b, _)) => (b.network.clone(), b.context.clone(), b.web_settings.clone()),
            None => {
                // Start with a fresh window brings back no sign-ins either.
                session_cookies::set_on(settings.borrow().restore);
                pages_engine(&settings.borrow().proxy, settings.borrow().privacy_signal)
            }
        };
        let shared = |b: &Rc<Browser>| (b.filter.clone(), b.history.clone(), b.bookmarks.clone(), b.hidden.clone(), b.downloads.clone(), b.exts.clone(), b.spaces.clone(), b.site_styles.clone());
        let (filter, history, bookmarks, hidden, downloads, exts, spaces, site_styles) = match &twin {
            Some((b, _)) => shared(b),
            None => {
                let mut spaces: store::Spaces = store::read("spaces.json");
                if spaces.list.is_empty() {
                    // Never swept here: a spaces.json that didn't read must not erase the sign-ins it names.
                    spaces = store::Spaces::default();
                } else {
                    // What a space signed back in with the others or deleted left behind (spaces.rs).
                    spaces::sweep(&spaces.list);
                }
                spaces.current = spaces.current.min(spaces.list.len() - 1);
                // A fresh window in every space: each keeps its pins, groups and named tabs.
                if !settings.borrow().restore {
                    for space in &mut spaces.list {
                        let row = store::fresh(store::Session { tabs: std::mem::take(&mut space.tabs), active: space.active, groups: std::mem::take(&mut space.groups) });
                        (space.tabs, space.active, space.groups) = (row.tabs, row.active, row.groups);
                    }
                }
                (
                    Rc::default(),
                    // The space in front's: its own, signed out of the others.
                    Rc::new(RefCell::new(store::read(&spaces::history_file(&spaces.list[spaces.current])))),
                    Rc::new(RefCell::new(store::read("bookmarks.json"))),
                    Rc::new(RefCell::new(store::read("hidden.json"))),
                    Rc::new(RefCell::new(store::read("downloads.json"))),
                    Rc::default(),
                    Rc::new(RefCell::new(spaces)),
                    Rc::new(RefCell::new(store::read("styles.json"))),
                )
            }
        };
        let browser = Rc::new(Browser {
            window,
            tabs,
            split,
            tab_bar,
            bars,
            list,
            tab_menu,
            group_menu,
            groups: RefCell::default(),
            field,
            suggestions,
            suggestion_list,
            suggested: RefCell::default(),
            find_bar,
            find_entry,
            find_status,
            hide_banner,
            toasts,
            status,
            network,
            context,
            web_settings,
            filters: webkit::UserContentFilterStore::new(&store::dir().join("filters").to_string_lossy()),
            filter,
            // Pages asked for before the first window's block list is ready wait for it there; another
            // window's go without it.
            held: RefCell::new(first.then(Vec::new)),
            state: RefCell::default(),
            closed: RefCell::default(),
            menu_page: RefCell::default(),
            picking: RefCell::default(),
            settings,
            history,
            bookmarks,
            hidden,
            downloads,
            filling: Cell::new(false),
            typed: RefCell::default(),
            restoring: Cell::new(false),
            closing: Cell::new(false),
            saving: Cell::new(false),
            history_changed: Cell::new(false),
            next_tab: Cell::new(1),
            exts,
            ext_wired: RefCell::default(),
            native_ports: RefCell::default(),
            ext_box,
            ext_puzzle,
            side_panel,
            store_banner,
            pair: RefCell::default(),
            focus: Cell::new(0),
            redirect: Cell::new(false),
            spaces,
            spaces_menu,
            profiles_menu,
            space_button,
            marks_menu,
            marks_bar,
            site_styles,
            site_search: RefCell::default(),
            site_chip,
            copy_link,
            header,
            side_top,
            field_focus,
            suggest_gen: Cell::new(0),
            portal_banner,
            share_banner,
            device_bar,
            recorder: RefCell::default(),
            lighthouse: RefCell::default(),
            devtools: RefCell::default(),
            first,
        });
        browser.connect();
        browser.stop_sharing_button();
        browser.watch_floating_sidebar();
        browser.watch_field_focus();
        browser.follow_gradient();
        browser.actions(app);
        browser.device_actions(app);
        browser.apply_settings();
        browser.bookmarks_changed();
        if !first {
            browser.spaces_changed();
            browser.layout();
            browser.watch_downloads(&browser.network, false);
            browser.watch_sleep();
            browser.watch_portal();
            let b = browser.clone();
            adw::StyleManager::default().connect_dark_notify(move |_| b.restyle());
            browser.open_window(twin.map(|(_, session)| session).unwrap_or_default());
            return browser;
        }
        app.set_menubar(Some(&menubar(app, &browser.marks_menu, &spaces_all)));
        browser.spaces_changed();
        browser.swipe_spaces(&side);
        browser.watch_profiles();
        browser.layout();
        browser.watch_downloads(&browser.network, false);
        browser.prepare_shield();
        // Before the first page: the extensions' scheme must be known to the context first.
        browser.ext_start();
        browser.restore(opening);
        browser.restore_windows();
        let b = browser.clone();
        glib::timeout_add_seconds_local_once(30, move || b.ext_check_updates());
        let b = browser.clone();
        glib::timeout_add_seconds_local_once(10, move || b.update_filter_lists(false));
        browser.watch_sleep();
        browser.watch_portal();
        if browser.settings.borrow().launcher {
            hotkey::set(app, true);
        }
        let b = browser.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| b.restyle());
        browser
    }
}

/// The pages' engine of a profile: its network session, with cookies and site data beside the
/// JSON files and the cache in ~/.cache, the context pages are made in, and their settings.
fn pages_engine(proxy: &store::Proxy, gpc: bool) -> (webkit::NetworkSession, webkit::WebContext, webkit::Settings) {
    // Pages: cookies and site data beside the JSON files, the cache in ~/.cache.
    proxy::start(proxy);
    let network = network_at(&store::dir().join("webkit"), &store::cache_dir());
    // WebKit's lighter cache model keeps no spare processes for closed tabs,
    // so a tab you close is really gone. The model is global and a context
    // sizes its process cache when it is made, so it is set first, on the
    // default context, and the pages get a context made after.
    if let Some(first) = webkit::WebContext::default() {
        first.set_cache_model(webkit::CacheModel::DocumentBrowser);
    }
    let context = webkit::WebContext::new();
    // chrome.webRequest's web process extension, and Sec-GPC's, there before the first page's process starts.
    extensions::web_request::install(&context, gpc);
    // Calls want the camera, the microphone and WebRTC, each asked of you first (permissions.rs);
    // a test build has WebKit's stand-in devices, a machine without them having none.
    let web_settings = webkit::Settings::builder().enable_developer_extras(true).enable_back_forward_navigation_gestures(true).enable_media_stream(true).enable_webrtc(true).enable_mock_capture_devices(cfg!(debug_assertions))
        // Every window a page asks for comes to connect_create, which refuses one with no click before.
        .javascript_can_open_windows_automatically(true)
        .build();
    framerate::watch(&web_settings);

    (network, context, web_settings)
}

/// A network session keeping cookies and site data in `data`, its cache in `cache`: the profile's,
/// or a space's with sign-ins of its own (spaces.rs), through the proxy, tracking prevention on.
fn network_at(data: &Path, cache: &Path) -> webkit::NetworkSession {
    let network = webkit::NetworkSession::new(data.to_str(), cache.to_str());
    proxy::attach(&network);
    network.set_itp_enabled(true);
    if let Some(cookies) = network.cookie_manager() {
        cookies.set_persistent_storage(&data.join("cookies.sqlite").to_string_lossy(), webkit::CookiePersistentStorage::Sqlite);
    }
    // Those WebKit keeps in memory only, kept beside them.
    session_cookies::keep(&network, data);
    if let Some(manager) = network.website_data_manager() {
        manager.set_favicons_enabled(true);
    }
    network
}

impl Browser {
    // ---- Small readers of the state, so no borrow is held across a GTK call.

    fn tab<R>(&self, page: &adw::TabPage, read: impl FnOnce(&mut Tab) -> R) -> Option<R> {
        self.state.borrow_mut().get_mut(page).map(read)
    }

    fn view(&self, page: &adw::TabPage) -> Option<webkit::WebView> {
        self.tab(page, |t| t.view.clone()).flatten()
    }

    /// The tab in front; in Split View, the side with the keyboard.
    fn current(&self) -> Option<adw::TabPage> {
        let page = self.tabs.selected_page()?;
        let pages = self.pair.borrow();
        match pages.get(self.focus.get()) {
            Some(focused) if pages[0] == page => Some(focused.clone()),
            _ => Some(page),
        }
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

    /// A refused window said, with Open for a web address: in a tab, as if its link were clicked.
    /// javascript:, data:, blob: and about: are never opened outside the page that made them.
    fn popup_blocked(self: &Rc<Self>, opener: &webkit::WebView, url: Option<String>) {
        let host = glib::Uri::parse(&opener.uri().unwrap_or_default(), glib::UriFlags::NONE).ok().and_then(|u| u.host()).map(String::from).unwrap_or_else(|| "This page".into());
        let toast = adw::Toast::builder().title(format!("{host} wanted to open a window")).timeout(8).build();
        if let Some(url) = url.filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
            toast.set_button_label(Some("Open"));
            let b = self.clone();
            toast.connect_button_clicked(move |_| b.open(&url));
        }
        self.toasts.add_toast(toast);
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
        let id = self.next_tab.replace(self.next_tab.get() + 1);
        // A tab opened from a grouped one, a link's or a copy, is in its group (the Mac's opener).
        let group = after.filter(|_| !private).and_then(|p| self.group_of(p)).unwrap_or_default();
        self.state.borrow_mut().insert(page.clone(), Tab { id, holder, view: None, url: url.into(), private, shielded: false, named: false, seen: store::now(), folder: String::new(), home: String::new(), group, put_away: String::new(), device: None, live_icon: String::new(), draft_frames: Default::default(), muted: false, heard: 0, kept: None });
        if url.is_empty() && !private {
            self.show_home(&page);
        }
        self.ext_tab_event(&page, "tabs.onCreated", serde_json::Value::Null);
        page
    }

    fn new_tab(self: &Rc<Self>, url: &str, private: bool) -> adw::TabPage {
        let beside = self.tabs.selected_page().filter(|_| self.settings.borrow().new_tab_next && !self.restoring.get());
        let page = self.add_page(url, None, private, beside.as_ref());
        // Ctrl+T beside a grouped tab is in no group, as on the Mac.
        self.tab(&page, |t| t.group.clear());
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
        let kept = self.tab(page, |t| {
            t.view = Some(view.clone());
            t.kept.take()
        });
        holder.set_child(Some(&view));
        if !url.is_empty() {
            match kept.flatten() {
                Some(state) => self.load_kept(page, &view, &state, &url),
                None => self.load_view(page, &view, &url),
            }
        }
        Some(view)
    }

    /// A page made again with the history its tab kept: back to the page it was on, where it was
    /// scrolled, Back and Forward as they were (the Mac's interactionState).
    fn load_kept(&self, page: &adw::TabPage, view: &webkit::WebView, state: &webkit::WebViewSessionState, url: &str) {
        view.restore_session_state(state);
        match view.back_forward_list().and_then(|list| list.current_item()).filter(|_| self.held.borrow().is_none()) {
            Some(item) => {
                self.tune(page, item.uri().as_deref());
                let view = view.clone();
                session_cookies::after_restore(move || view.go_to_back_forward_list_item(&item));
            }
            None => self.load_view(page, view, url),
        }
    }

    fn load(self: &Rc<Self>, page: &adw::TabPage, url: &str) {
        if markdown::showing(page) {
            let (b, page, url) = (self.clone(), page.clone(), url.to_string());
            return self.leave_markdown(&page.clone(), move || b.load(&page, &url));
        }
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
        // The block list is on before the first request goes out, and last time's session cookies.
        self.tune(page, Some(url));
        let (view, url) = (view.clone(), url.to_string());
        session_cookies::after_restore(move || view.load_uri(&url));
    }

    fn make_view(self: &Rc<Self>, page: &adw::TabPage, private: bool, opener: Option<&webkit::WebView>) -> webkit::WebView {
        let content = webkit::UserContentManager::new();
        let autoplay = match self.settings.borrow().autoplay.as_str() {
            "allow" => webkit::AutoplayPolicy::Allow,
            "never" => webkit::AutoplayPolicy::Deny,
            _ => webkit::AutoplayPolicy::AllowWithoutSound,
        };
        let builder = webkit::WebView::builder().settings(&self.web_settings).user_content_manager(&content).website_policies(&webkit::WebsitePolicies::builder().autoplay(autoplay).build());
        let view = match opener {
            // The opener's context and session come with it; WebKit refuses another beside.
            Some(opener) => builder.related_view(opener).build(),
            None if private => {
                // A private tab has its own cookie jar and leaves nothing behind.
                let network = webkit::NetworkSession::new_ephemeral();
                proxy::attach(&network);
                self.watch_downloads(&network, true);
                builder.web_context(&self.context).network_session(&network).build()
            }
            // The space's sign-ins: its own session, or the profile's (spaces.rs).
            None => builder.web_context(&self.context).network_session(&self.space_network()).build(),
        };
        // A click or key on an extension's page in the tab is its user gesture.
        extensions::watch_touch(&view);
        content.register_script_message_handler(WORLD, Some(WORLD));
        self.ext_attach(&content, page, private);
        self.add_logins(&content, private);
        self.style(&content);
        self.dusk_test(&content);
        self.dusk_relay(&view, &content);
        extras::youtube_ambient(&view, &content);
        self.retry_dns(&view);
        self.device_offline_page(&view);
        view.set_zoom_level(self.settings.borrow().zoom);
        view.set_is_muted(self.tab(page, |t| t.muted).unwrap_or(false));
        // Sound starting or stopping: when it was last heard (watch_sleep).
        let (b, p) = (self.clone(), page.clone());
        view.connect_is_playing_audio_notify(move |_| {
            b.tab(&p, |t| t.heard = store::now());
        });
        let (b, p) = (self.clone(), page.clone());
        view.connect_has_focus_notify(move |view| {
            if view.has_focus() {
                b.view_focused(&p);
            }
        });
        let b = self.clone();
        view.connect_authenticate(move |view, request| b.ext_auth(view, request));
        // webRequest: extensions never see a private tab's requests.
        if !private {
            let b = self.clone();
            view.connect_user_message_received(move |view, message| b.wr_request(view, message));
            let (b, p) = (self.clone(), page.clone());
            view.connect_resource_load_started(move |_, resource, request| b.wr_resource(&p, resource, request));
        }
        let (b, p) = (self.clone(), page.downgrade());
        view.connect_permission_request(move |view, request| p.upgrade().is_some_and(|p| b.permission(view, request, &p, private)));
        let (b, p) = (self.clone(), page.downgrade());
        view.connect_load_failed_with_tls_errors(move |view, uri, certificate, _| p.upgrade().is_some_and(|p| b.untrusted(view, uri, certificate, &p)));
        self.watch_capture(&view, page);
        let b = self.clone();
        view.connect_mouse_target_changed(move |_, hit, _| {
            let link = hit.link_uri().filter(|_| hit.context_is_link());
            b.status.set_visible(link.is_some());
            if let Some(link) = link {
                b.status.set_label(&link);
            }
        });
        // A window opened from the page's own menu (Open Image in New Window) is your click, though
        // WebKit doesn't call it a gesture; the menu counts as up a moment after it closes, as its item runs then.
        let menu_up = Rc::new(Cell::new(false));
        let m = menu_up.clone();
        view.connect_context_menu_dismissed(move |_| {
            let m = m.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || m.set(false));
        });
        let (b, m) = (self.clone(), menu_up.clone());
        view.connect_context_menu(move |view, menu, hit| {
            m.set(true);
            b.selection_menu(menu, hit);
            b.ext_context_menu(view, menu, hit);
            false
        });

        let (b, p) = (self.clone(), page.clone());
        content.connect_script_message_received(Some(WORLD), move |_, value| b.page_said(&p, &value.to_str()));
        let (b, p) = (self.clone(), page.clone());
        view.connect_title_notify(move |view| {
            if let Some(title) = view.title().filter(|t| !t.is_empty()) {
                if b.tab(&p, |t| t.named) != Some(true) {
                    p.set_title(&title);
                }
                b.ext_tab_event(&p, "tabs.onUpdated", serde_json::json!({"title": title.to_string()}));
                // A title that comes after the visit was kept names it (the Mac's History.retitle).
                let url = view.uri().unwrap_or_default();
                if !private && url.starts_with("http") && store::retitle(&mut b.history.borrow_mut(), &url, &title) {
                    b.history_changed.set(true);
                    b.save_soon();
                }
            }
        });
        let (b, p) = (self.clone(), page.clone());
        view.connect_uri_notify(move |view| {
            // A document in the tab keeps its address; the view's is a file it was refused.
            let Some(uri) = view.uri().filter(|uri| !uri.is_empty() && !markdown::showing(&p)) else { return };
            b.tab(&p, |t| t.url = uri.to_string());
            if view.title().is_none_or(|t| t.is_empty()) && b.tab(&p, |t| t.named) != Some(true) {
                p.set_title(&address::pretty(&uri));
            }
            // Another address of the page's own (pushState): its pull request read again.
            b.read_pull_request(&p);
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
            let (b, p) = (self.clone(), page.clone());
            view.connect_favicon_notify(move |view| {
                // One its page drew itself stays while the tab is on that page (the Mac's keepsLiveIcon).
                let uri = view.uri().unwrap_or_default();
                let keep = b.tab(&p, |t| {
                    let same = !t.live_icon.is_empty() && t.live_icon == extras::page_of(&uri);
                    if !same {
                        t.live_icon.clear();
                    }
                    same
                });
                if keep != Some(true) {
                    p.set_icon(view.favicon().as_ref());
                }
            });
            content.add_script(&extras::LIVE_ICON.with(Clone::clone));
        }
        // A theme-color set or changed, a new page's among them: worn at once in place of the last
        // page's colour, and the top read again (the Mac's themeColor watch).
        if view.find_property("theme-color").is_some() {
            let (b, p) = (Rc::downgrade(self), page.downgrade());
            view.connect_notify_local(Some("theme-color"), move |view, _| {
                let (Some(b), Some(p)) = (b.upgrade(), p.upgrade()) else { return };
                if view.property_value("theme-color").get::<Option<gtk::gdk::RGBA>>().ok().flatten().is_some_and(|c| c.alpha() > 0.0) {
                    PAGE_COLOURS.with_borrow_mut(|all| all.remove(&p));
                }
                b.sample_top(&p);
            });
        }
        let (b, p) = (self.clone(), page.clone());
        view.connect_load_changed(move |view, event| {
            b.ext_load_event(&p, view, event);
            if event == webkit::LoadEvent::Finished {
                b.read_pull_request(&p);
                // Drawn: the colour along its top, a moment later as the Mac's.
                let (b2, p2) = (Rc::downgrade(&b), p.downgrade());
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    if let (Some(b), Some(p)) = (b2.upgrade(), p2.upgrade()) {
                        b.sample_top(&p);
                    }
                });
                b.data_page(view);
                let (url, title) = (view.uri().unwrap_or_default(), view.title().unwrap_or_default());
                if !private && url.starts_with("http") {
                    store::visit(&mut b.history.borrow_mut(), &url, &title);
                    b.history_changed.set(true);
                    b.save_soon();
                }
                // A site's home page that says where its search is (OpenSearch) joins the sites searched from the field.
                let home = url.strip_prefix("https://").and_then(|r| r.split(['?', '#']).next()).is_some_and(|r| !r.trim_end_matches('/').contains('/'));
                if !private && home {
                    view.evaluate_javascript(omni::LOOKUP, Some(WORLD), None, NO_CANCEL, move |found| {
                        if let Some(description) = found.ok().map(|f| f.to_str()).filter(|d| !d.is_empty()) {
                            omni::learn(&url, &description);
                        }
                    });
                }
            } else {
                // A new page: the block list follows the site it is on.
                b.tune(&p, None);
                b.clear_pull_request(&p);
                if event == webkit::LoadEvent::Committed {
                    b.tab(&p, |t| t.draft_frames.clear());
                }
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
        view.connect_create(move |opener, action| {
            // A window with no click or key just before, from a site not allowed to: refused, and
            // said, as Safari does (the Mac's BlockedPopups).
            // shortcut: allowed by the tab's site, so a frame of another site on its page gets through too; WebKitGTK names no asking frame's origin.
            let allowed = address::site(&opener.uri().unwrap_or_default()).is_some_and(|s| b.settings.borrow().popups_allowed.contains(&s));
            if !action.is_user_gesture() && !menu_up.get() && !allowed {
                b.popup_blocked(opener, action.request().and_then(|r| r.uri()).map(String::from));
                return None;
            }
            // A link clicked into a new tab may belong to another space; a window a script opens
            // ("Sign in with…") needs its opener and stays.
            let url = action.request().and_then(|r| r.uri()).filter(|_| action.navigation_type() == webkit::NavigationType::LinkClicked);
            if let Some(url) = url.filter(|u| !private && b.routed(u).is_some()) {
                let b = b.clone();
                glib::idle_add_local_once(move || b.open_routed(&url));
                return None;
            }
            // A pop-under (popunders.rs): on a press of the mouse, another site's page, wherever Block
            // Ads and Trackers is on. Its size is known only when it is ready to show; till then it waits unseen.
            let target = action.request().and_then(|r| r.uri()).map(String::from).unwrap_or_default();
            let here = opener.uri().unwrap_or_default().to_string();
            let shielded = {
                let s = b.settings.borrow();
                s.shield && address::site(&here).is_none_or(|site| !shield::paused(&s.shield_paused, &site))
            };
            let suspect = !allowed && shielded && popunders::mouse_press(&p).is_some_and(|link| popunders::refuses(&target, &here, &link, false));
            let page = b.add_page("", None, private, Some(&p));
            let view = b.make_view(&page, private, Some(opener));
            let holder = b.tab(&page, |t| {
                t.view = Some(view.clone());
                t.holder.clone()
            })?;
            holder.set_child(Some(&view));
            if !suspect {
                b.tabs.set_selected_page(&page);
                return Some(view.upcast());
            }
            let (b, opener) = (b.clone(), opener.clone());
            view.connect_ready_to_show(move |view| {
                let screen = b.window.surface().and_then(|s| gtk::prelude::WidgetExt::display(&b.window).monitor_at_surface(&s)).map(|m| (m.geometry().width(), m.geometry().height()));
                let sized = view.window_properties().is_some_and(|w| popunders::sized((w.geometry().width(), w.geometry().height()), b.window.default_size(), screen));
                if sized {
                    b.tabs.set_selected_page(&page);
                    return;
                }
                // WebKit is told to show it before it starts loading; it never does.
                view.connect_decide_policy(|_, decision, _| {
                    decision.ignore();
                    true
                });
                b.tab(&page, |t| t.url.clear());
                b.tabs.close_page(&page);
                b.popup_blocked(&opener, Some(target.clone()));
            });
            Some(view.upcast())
        });
        let (b, p) = (self.clone(), page.clone());
        view.connect_decide_policy(move |view, decision, kind| {
            if kind == webkit::PolicyDecisionType::Response {
                // What WebKit can't show is kept as a download; a file of this computer's that reads as text is
                // shown, and one it shows as plain text read as UTF-8 rather than Latin-1 (the Mac's LocalText).
                let response = decision.downcast_ref::<webkit::ResponsePolicyDecision>();
                let plain = |r: &webkit::ResponsePolicyDecision| r.response().and_then(|x| x.mime_type()).is_some_and(|m| m.eq_ignore_ascii_case("text/plain"));
                if let Some(r) = response.filter(|r| r.is_main_frame_main_resource() && (!r.is_mime_type_supported() || plain(r))) {
                    let uri = r.request().and_then(|q| q.uri()).unwrap_or_default();
                    if let Some(text) = extras::local_text(&uri) {
                        decision.ignore();
                        let view = view.clone();
                        glib::idle_add_local_once(move || view.load_bytes(&glib::Bytes::from_owned(text), Some("text/plain"), Some("UTF-8"), Some(&uri)));
                        return true;
                    }
                    if !r.is_mime_type_supported() {
                        decision.download();
                        return true;
                    }
                }
            } else if let Some(action) = decision.downcast_ref::<webkit::NavigationPolicyDecision>().and_then(|d| d.navigation_action()) {
                if kind == webkit::PolicyDecisionType::NavigationAction {
                    let uri = action.request().and_then(|r| r.uri()).unwrap_or_default();
                    // A local Markdown file opens as a document (markdown.rs).
                    if b.markdown_wanted(&p, &uri) {
                        decision.ignore();
                        return true;
                    }
                    b.device_navigating(view, &uri);
                }
                // A link middle-clicked or Ctrl-clicked waits in a tab of its own.
                let control = action.modifiers() & gdk::ModifierType::CONTROL_MASK.bits() != 0;
                let link = action.navigation_type() == webkit::NavigationType::LinkClicked;
                let mail = action.request().and_then(|r| r.uri()).filter(|u| u.starts_with("mailto:"));
                if mail.is_some_and(|u| b.mail_link(&u)) {
                    decision.ignore();
                    return true;
                }
                // An address for another app is never WebKit's to load: the desktop's (the Mac's handOff).
                if let Some(uri) = action.request().and_then(|r| r.uri()).filter(|u| !extras::web_scheme(u)) {
                    decision.ignore();
                    b.hand_off(&p, view, &uri, link, private);
                    return true;
                }
                // Shift-click: a peek at the link, over the page.
                let shift = action.modifiers() & gdk::ModifierType::SHIFT_MASK.bits() != 0;
                if let Some(url) = action.request().and_then(|r| r.uri()).filter(|u| link && shift && !control && action.mouse_button() != 2 && u.starts_with("http")) {
                    decision.ignore();
                    b.peek(&url, private);
                    return true;
                }
                if let Some(url) = action.request().and_then(|r| r.uri()).filter(|_| link && (control || action.mouse_button() == 2)) {
                    decision.ignore();
                    if !private && b.routed(&url).is_some() {
                        let b = b.clone();
                        glib::idle_add_local_once(move || b.open_routed(&url));
                        return true;
                    }
                    b.add_page(&url, None, private, Some(&p));
                    b.save_soon();
                    return true;
                }
            }
            false
        });
        // A page whose process went away comes back rather than staying blank, but not for ever: one
        // that keeps taking its process down says so and waits for Try Again (the Mac's recoverFromCrash).
        let (b, deaths) = (self.clone(), RefCell::new(Vec::new()));
        view.connect_web_process_terminated(move |view, reason| {
            let uri = view.uri().unwrap_or_default();
            let again = extras::another_crash(&mut deaths.borrow_mut(), glib::monotonic_time());
            eprintln!("search: a page's process ended ({reason:?}): {uri}: {}", if again { "loaded again" } else { "kept dying, left for Try Again" });
            b.ext_ports_gone(view);
            if again {
                b.toast("The page stopped working and was loaded again");
                view.reload();
            } else if !uri.is_empty() {
                view.load_alternate_html(&extras::crashed_page(&uri, reason == webkit::WebProcessTerminationReason::ExceededMemoryLimit), &uri, None);
            }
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
        self.follow_peek();
        if let Some(page) = self.tabs.selected_page() {
            self.float_follows(&page, false);
        }
        self.left_tab();
        // In Split View, any side picked shows them all, with that side in front.
        let pages = self.pair.borrow().clone();
        if let (Some(at), Some(picked)) = (self.tabs.selected_page().and_then(|p| pages.iter().position(|s| *s == p)), self.tabs.selected_page()) {
            if at > 0 {
                self.focus.set(at);
                self.redirect.set(true);
                self.tabs.set_selected_page(&pages[0]);
                return;
            }
            if picked == pages[0] && !self.redirect.replace(false) {
                self.focus.set(0);
            }
        }
        let Some(page) = self.current() else { return };
        let Some((url, has_view, private)) = self.tab(&page, |t| (t.url.clone(), t.view.is_some(), t.private)) else { return };
        // An extension's side panel waits, held as it was, while a private tab is in front (the Mac's #677).
        self.side_panel.set_visible(self.side_panel.child().is_some() && !private);
        self.stop_picking();
        self.find_bar.set_search_mode(false);
        self.list.select_row(self.list.row_at_index(self.tabs.page_position(&page)).as_ref());
        if !has_view && !url.is_empty() {
            self.ensure_view(&page);
        }
        self.show_address(true);
        self.sync();
        self.ext_tab_selected(&page);
        match self.view(&page) {
            Some(view) => drop(view.grab_focus()),
            None => drop(self.field.grab_focus()),
        }
        self.save_soon();
    }

    fn close(&self, page: &adw::TabPage) {
        self.tabs.close_page(page);
    }

    /// Every tab but the one in front, or only those after it; pinned tabs stay. Remembered
    /// together, so one Reopen Closed Tab brings them all back (the Mac's batch).
    fn close_tabs(&self, below: bool) {
        let Some(front) = self.current() else { return };
        let at = self.tabs.page_position(&front);
        let batch = BATCH.get().1.wrapping_add(1).max(1);
        BATCH.set((batch, batch));
        for page in self.pages().into_iter().enumerate().filter(|(i, p)| p != &front && !p.is_pinned() && (!below || *i as i32 > at)).map(|(_, p)| p) {
            self.close(&page);
        }
        BATCH.set((0, batch));
    }

    /// A name of the user's own for the tab; empty gives the page's title back, and the title
    /// left as it came changes nothing (the Mac's #1450).
    fn rename_tab(self: &Rc<Self>, page: &adw::TabPage) {
        let was = page.title().to_string();
        let entry = gtk::Entry::builder().text(&was).activates_default(true).build();
        let dialog = adw::AlertDialog::builder().heading("Rename Tab").extra_child(&entry).focus_widget(&entry).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("rename", "Rename")]);
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("rename"));
        dialog.set_close_response("cancel");
        let (b, p) = (self.clone(), page.clone());
        dialog.connect_response(Some("rename"), move |_, _| {
            let name = entry.text().trim().to_string();
            if name == was.trim() {
                return;
            }
            b.tab(&p, |t| t.named = !name.is_empty());
            let title = if name.is_empty() { b.view(&p).and_then(|v| v.title()).map(String::from).unwrap_or_else(|| address::pretty(&b.url(&p))) } else { name };
            p.set_title(&title);
            b.save_soon();
        });
        dialog.present(Some(&self.window));
    }

    /// Its page and process go; the tab stays, and loads again when looked at.
    fn sleep_tab(&self, page: &adw::TabPage) {
        if self.current().as_ref() == Some(page) || self.in_pair(page) || self.floating().as_ref() == Some(page) {
            return self.toast("The tab in front can't sleep");
        }
        self.drop_view(page);
    }

    /// Put to sleep by hand (`by_hand`) or for being left alone, as the Mac's sleep: a page
    /// holding something typed and not sent stays awake, or by hand asks first.
    pub fn sleep_unless_typed(self: &Rc<Self>, page: &adw::TabPage, by_hand: bool) {
        let Some(view) = self.view(page) else { return };
        if by_hand && (self.current().as_ref() == Some(page) || self.in_pair(page) || self.floating().as_ref() == Some(page)) {
            return self.toast("The tab in front can't sleep");
        }
        let (b, p) = (self.clone(), page.clone());
        self.drafts(vec![view], move |typed| {
            // A frame of the page says itself whether it holds any (drafts.js).
            if !typed && b.tab(&p, |t| t.draft_frames.is_empty()) != Some(false) {
                return b.sleep_tab(&p);
            }
            if !by_hand {
                return;
            }
            let dialog = adw::AlertDialog::builder().heading("Put Tab to Sleep?").body("This page may have text that isn’t saved yet. Put it to sleep anyway?").close_response("cancel").default_response("sleep").build();
            dialog.add_responses(&[("cancel", "Cancel"), ("sleep", "Put to Sleep")]);
            let (b2, p) = (b.clone(), p.clone());
            dialog.connect_response(Some("sleep"), move |_, _| b2.sleep_tab(&p));
            dialog.present(Some(&b.window));
        });
    }

    /// The tab's page let go, to be made again when it is looked at; a document isn't a page, and may hold edits.
    /// Its history and place are kept for that (the Mac's Tab.sleep), but not while a page is arriving.
    fn drop_view(&self, page: &adw::TabPage) {
        if markdown::showing(page) {
            return;
        }
        self.clear_pull_request(page);
        let Some((holder, Some(view))) = self.tab(page, |t| (t.holder.clone(), t.view.take())) else { return };
        if let Some(content) = view.user_content_manager() {
            self.ext_forget(&content);
        }
        let kept = if view.is_loading() { None } else { view.session_state() };
        self.tab(page, |t| {
            t.shielded = false;
            t.device = None;
            t.draft_frames.clear();
            t.kept = kept;
        });
        holder.set_layout_manager(Some(gtk::BinLayout::new()));
        holder.set_child(gtk::Widget::NONE);
        page.set_loading(false);
    }

    /// A copy with the tab's Back and Forward, a sleeping tab's too (the Mac's #2075).
    fn duplicate(self: &Rc<Self>, page: &adw::TabPage) {
        let Some((url, private, kept)) = self.tab(page, |t| (t.url.clone(), t.private, t.view.as_ref().map_or_else(|| t.kept.clone(), |v| v.session_state()))) else { return };
        let copy = self.add_page(&url, Some(&page.title()), private, Some(page));
        self.tab(&copy, |t| t.kept = kept);
        self.tabs.set_selected_page(&copy);
    }

    // ---- The field

    /// Shows where the tab in front is. While somebody types, only when `always`.
    fn show_address(&self, always: bool) {
        if !always && self.field.has_focus() {
            return;
        }
        self.site_off();
        let url = self.current_url();
        // Typed in, the whole address; at rest, with Show only the site, the site alone, bare and
        // in the middle, the link before it copying the whole (the Mac's AddressLine).
        let editing = self.field_focus.contains_focus();
        let bare = !editing && self.settings.borrow().site_only_address && address::at_rest(&url, true) != address::editable(&url);
        self.fill(&if editing { address::editable(&url) } else { self.at_rest(&url) });
        self.field.set_has_frame(!bare);
        EditableExt::set_alignment(&self.field, if bare { 0.5 } else { 0.0 });
        self.copy_link.set_visible(bare);
        self.suggestions.popdown();
        self.tint_header();
    }

    /// An address as the field and a split page's row show it at rest.
    fn at_rest(&self, url: &str) -> String {
        address::at_rest(url, self.settings.borrow().site_only_address)
    }

    /// The field typed in or left: with Show only the site, the whole address to edit, or the
    /// site again when nothing was typed.
    fn watch_field_focus(self: &Rc<Self>) {
        let b = Rc::downgrade(self);
        self.field_focus.connect_enter(move |_| {
            let Some(b) = b.upgrade().filter(|b| b.settings.borrow().site_only_address) else { return };
            b.show_address(true);
            b.field.select_region(0, -1);
        });
        let b = Rc::downgrade(self);
        self.field_focus.connect_leave(move |_| {
            let Some(b) = b.upgrade().filter(|b| b.settings.borrow().site_only_address) else { return };
            // After a suggestion clicked has gone where it goes.
            glib::idle_add_local_once(move || {
                if !b.field_focus.contains_focus() && b.field.text() == address::editable(&b.current_url()) {
                    b.show_address(true);
                }
            });
        });
    }

    /// With Show only the site, the row above the page in the page's own colour, its ink light
    /// or dark to read on it, as Arc's (the Mac's PageTint); none for a page with no colour yet.
    fn tint_header(&self) {
        thread_local!(static TINT: gtk::CssProvider = {
            let p = gtk::CssProvider::new();
            if let Some(d) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            }
            p
        });
        let colour = self.current().filter(|_| self.settings.borrow().site_only_address).and_then(|p| PAGE_COLOURS.with_borrow(|c| c.get(&p).copied()));
        self.header.remove_css_class("page-tint");
        let Some((r, g, b)) = colour else { return };
        let ink = if address::dark((r, g, b)) { "white" } else { "rgba(0,0,0,0.8)" };
        TINT.with(|p| p.load_from_string(&format!("headerbar.page-tint {{ background: rgb({r},{g},{b}); color: {ink}; }}")));
        self.header.add_css_class("page-tint");
    }

    /// The colour along the top of the page, which the row above meets (the Mac's sampleTop):
    /// only with Show only the site, the row that wears it; a picture of every page costs.
    fn sample_top(self: &Rc<Self>, page: &adw::TabPage) {
        let Some(view) = self.view(page).filter(|v| v.width() > 8 && self.settings.borrow().site_only_address) else { return };
        // Until the strip is read, or where it has no one colour, the page's theme-color, as the
        // Mac's takeColor seeds a tab with none (WebKitGTK 2.50 on; an older one has no such property).
        let theme = view.find_property("theme-color").and_then(|_| view.property_value("theme-color").get::<Option<gtk::gdk::RGBA>>().ok().flatten()).filter(|c| c.alpha() > 0.0);
        if let Some(c) = theme.filter(|_| PAGE_COLOURS.with_borrow(|all| !all.contains_key(page))) {
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            PAGE_COLOURS.with_borrow_mut(|all| all.insert(page.clone(), (byte(c.red()), byte(c.green()), byte(c.blue()))));
            if self.current().as_ref() == Some(page) {
                self.tint_header();
            }
        }
        let (b, p) = (Rc::downgrade(self), page.downgrade());
        view.snapshot(webkit::SnapshotRegion::Visible, webkit::SnapshotOptions::NONE, NO_CANCEL, move |picture| {
            let (Ok(picture), Some(page), Some(b)) = (picture, p.upgrade(), b.upgrade()) else { return };
            let (width, height) = (picture.width() as usize, picture.height() as usize);
            if width == 0 || height < 2 {
                return;
            }
            let mut pixels = vec![0u8; width * height * 4];
            picture.download(&mut pixels, width * 4);
            // No colour with a third of the strip: the one it had stays, as on the Mac.
            if let Some(colour) = address::common_colour(&pixels[..width * 2 * 4]) {
                PAGE_COLOURS.with_borrow_mut(|c| c.insert(page.clone(), colour));
            }
            if b.current().as_ref() == Some(&page) {
                b.tint_header();
            }
        });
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
        // A command's line under the field, or its words typed.
        let ran = match typed.strip_prefix("command:") {
            Some(action) => {
                self.run_command(action);
                Some(String::new())
            }
            None => self.omni_go(typed),
        };
        if ran.as_ref().is_some_and(String::is_empty) {
            self.suggestions.popdown();
            return self.show_address(true);
        }
        let file = typed.strip_prefix("~/").map(|rest| glib::home_dir().join(rest)).or_else(|| typed.starts_with('/').then(|| PathBuf::from(typed)));
        let url = ran
            .or_else(|| file.filter(|path| path.is_file()).and_then(|path| glib::filename_to_uri(path, None).ok().map(String::from)))
            .or_else(|| address::keyword(typed, &self.settings.borrow().keywords))
            .or_else(|| address::url(typed))
            .unwrap_or_else(|| {
                let s = self.settings.borrow();
                address::search(typed, &s.engine, &s.custom_engine)
            });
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
        let words: Vec<&str> = needle.split_whitespace().collect();
        // (begins the address, every word as typed, visits): a typo only ranks below.
        let mut found: Vec<(bool, bool, u32, String, String)> = Vec::new();
        let bookmarks = self.bookmarks.borrow();
        let history = self.history.borrow();
        let places = bookmarks.iter().map(|b| (&b.title, &b.url, u32::MAX)).chain(history.iter().map(|v| (&v.title, &v.url, v.count)));
        for (title, url, count) in places {
            let starts = bare(url).to_lowercase().starts_with(&needle);
            let exact = if starts { Some(true) } else { fuzzy::matches(&words, &format!("{} {}", url.to_lowercase(), title.to_lowercase())) };
            if let Some(exact) = exact.filter(|_| !found.iter().any(|f| &f.4 == url)) {
                found.push((starts, exact, count, title.clone(), url.clone()));
            }
        }
        found.sort_by(|a, b| (b.0, b.1, b.2).cmp(&(a.0, a.1, a.2)));
        found.into_iter().take(6).map(|f| (f.3, f.4)).collect()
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

    /// Where Return goes once the grey ending has finished the field (the Mac's
    /// History.finishedPlace): the place it was finished from, at its own address, as a click on
    /// its row goes. "youtube" finished as youtube.com from a visit to www.youtube.com went to
    /// https://youtube.com, sent on by the site, and drawn signed out. None when no place reads
    /// exactly as the field does: the words are an address as before.
    fn finished_place(&self, completed: &str) -> Option<String> {
        let mut visits: Vec<&store::Visit> = Vec::new();
        let history = self.history.borrow();
        visits.extend(history.iter());
        visits.sort_by_key(|v| std::cmp::Reverse(v.count));
        let bookmarks = self.bookmarks.borrow();
        finished(completed, visits.iter().map(|v| v.url.as_str()).chain(bookmarks.iter().map(|b| b.url.as_str())))
    }

    /// The lines under the field, sized again to what they hold: GTK 4.22 closes an open
    /// popover whose lines outgrow it rather than asking for more room, unless presented again.
    pub fn show_suggestions(&self) {
        self.suggestions.set_size_request(self.field.width(), -1);
        self.suggestions.popup();
        self.suggestions.present();
    }

    fn typing(self: &Rc<Self>) {
        if self.filling.get() {
            return;
        }
        let text = self.field.text().to_string();
        let before = self.typed.replace(text.clone());
        let mut found = if text.trim().is_empty() { Vec::new() } else { self.matches(text.trim()) };
        if !text.trim().is_empty() {
            self.omni_rows(&text, &mut found);
        }
        while let Some(row) = self.suggestion_list.row_at_index(0) {
            self.suggestion_list.remove(&row);
        }
        for (title, url) in &found {
            let detail = match url.strip_prefix("command:") {
                Some(action) => self.command_key(action),
                None => address::editable(url),
            };
            self.suggestion_row(if title.is_empty() { url } else { title }, &detail);
        }
        self.ask_engine(&text);
        self.suggested.replace(found.iter().map(|f| f.1.clone()).collect());
        if found.is_empty() {
            self.suggestions.popdown();
        } else {
            self.show_suggestions();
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
        // The built-in list, then your own filters and lists.
        let mut all: Vec<serde_json::Value> = serde_json::from_str(&shield::rules()).unwrap_or_default();
        let custom = filters::custom(&self.settings.borrow().filter_lists);
        all.extend(filters::convert(&custom));
        // What content rules can't do, the web process extension does (web_request.c).
        self.wr_strips(Some(filters::strips(&custom)));
        let rules = serde_json::Value::Array(all).to_string();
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
        // Built again: the old list comes off every page that has it, the new one goes on.
        if let Some(old) = self.filter.replace(filter) {
            let shielded: Vec<webkit::WebView> = self.state.borrow_mut().values_mut().filter(|t| t.shielded).filter_map(|t| {
                t.shielded = false;
                t.view.clone()
            }).collect();
            for view in shielded {
                if let Some(content) = view.user_content_manager() {
                    content.remove_filter(&old);
                }
            }
        }
        let held = self.held.borrow_mut().take().unwrap_or_default();
        for page in self.pages() {
            self.tune(&page, None);
        }
        for (view, url) in held {
            session_cookies::after_restore(move || view.load_uri(&url));
        }
    }

    /// Puts the block list on a tab or takes it off, by the site it is on or going to,
    /// and with it the scripts that go with it (`WITH_SHIELD`).
    fn tune(&self, page: &adw::TabPage, going: Option<&str>) {
        let Some((Some(view), was)) = self.tab(page, |t| (t.view.clone(), t.shielded)) else { return };
        let Some(filter) = self.filter.borrow().clone() else { return };
        let site = going.map(String::from).or_else(|| view.uri().map(String::from)).and_then(|url| address::site(&url));
        let want = self.settings.borrow().shield && site.is_none_or(|site| !shield::paused(&self.settings.borrow().shield_paused, &site));
        let Some(content) = view.user_content_manager().filter(|_| want != was) else { return };
        if want {
            content.add_filter(&filter);
            WITH_SHIELD.with(|all| all.iter().for_each(|s| content.add_script(s)));
        } else {
            content.remove_filter(&filter);
            WITH_SHIELD.with(|all| all.iter().for_each(|s| content.remove_script(s)));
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
        self.wr_strips(None);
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
        self.ext_styles(content);
        self.extra_styles(content);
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
    fn page_said(self: &Rc<Self>, page: &adw::TabPage, text: &str) {
        let Ok(said) = serde_json::from_str::<serde_json::Value>(text) else { return };
        // logins.js.
        if said.get("login").is_some() || said.get("wants_login").is_some() || said.get("accounts").is_some() || said.get("accounts_pick").is_some() || said.get("card").is_some() || said.get("payment").is_some() || said.get("card_sent").is_some() {
            return self.login_said(page, &said);
        }
        // keys.js.
        if let Some(key) = said["key"].as_str() {
            return self.single_key(page, key);
        }
        // drafts.js, from a frame inside the page.
        if let Some(frame) = said["draftFrame"].as_str() {
            let frame = frame.to_string();
            self.tab(page, |t| if said["has"] == true { t.draft_frames.insert(frame) } else { t.draft_frames.remove(&frame) });
            return;
        }
        // selection.js.
        if let Some(text) = said["selected"].as_str() {
            // What a menu item opens next is yours, as a key's is.
            popunders::pressed(page, false, "");
            return self.keep_selection(text);
        }
        if let Some(press) = said["press"].as_str() {
            return popunders::pressed(page, press == "mouse", said["link"].as_str().unwrap_or_default());
        }
        // LIVE_ICON (extras.rs).
        if let Some(href) = said["icon"].as_str() {
            return self.live_icon(page, href);
        }
        // snap.js.
        if said["snap"].is_object() {
            return self.snap_said(page, &said["snap"]);
        }
        // Only while hiding, and only from the tab that is.
        if self.picking.borrow().as_ref() != self.view(page).as_ref() {
            return;
        }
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
            DOWNLOADING.with_borrow_mut(|all| {
                if !all.contains(download) {
                    all.push(download.clone());
                }
            });
            let (b1, from) = (b.clone(), download.web_view());
            download.connect_decide_destination(move |download, suggested| {
                let folder = b1.downloads_folder();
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
                DOWNLOADING.with_borrow_mut(|all| all.retain(|d| d != download));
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
    /// button at its end, when there is one, takes it out of the list. Its header bar, for buttons of its own.
    fn panel(
        self: &Rc<Self>,
        title: &str,
        empty: &'static str,
        items: impl Fn(&Browser) -> Vec<Item> + 'static,
        pick: impl Fn(&Rc<Browser>, &str) + 'static,
        remove: Option<Rc<dyn Fn(&Rc<Browser>, &str)>>,
    ) -> adw::HeaderBar {
        // No delay: Return right after typing must pick from what was typed.
        let search = gtk::SearchEntry::builder().placeholder_text("Search").search_delay(0).margin_start(12).margin_end(12).margin_bottom(8).build();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).margin_top(4).margin_bottom(12).margin_start(12).margin_end(12).valign(gtk::Align::Start).build();
        let stack = gtk::Stack::new();
        stack.add_named(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&list).build(), Some("list"));
        stack.add_named(&adw::StatusPage::builder().title(empty).build(), Some("empty"));
        let bars = adw::ToolbarView::new();
        let header = adw::HeaderBar::new();
        bars.add_top_bar(&header);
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
        header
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
        let header = self.panel(
            "Bookmarks",
            "No bookmarks yet",
            |b| {
                b.bookmarks
                    .borrow()
                    .iter()
                    .map(|k| Item { title: k.title.clone(), subtitle: if k.folder.is_empty() { address::editable(&k.url) } else { format!("{} · {}", k.folder, address::editable(&k.url)) }, key: k.url.clone() })
                    .collect()
            },
            |b, url| b.open(url),
            Some(Rc::new(|b: &Rc<Browser>, url: &str| {
                b.bookmarks.borrow_mut().retain(|k| k.url != url);
                b.bookmarks_changed();
            })),
        );
        // The panel goes, and comes back with the bookmark in it.
        let new = gtk::Button::builder().label("New Bookmark…").build();
        let b = self.clone();
        new.connect_clicked(move |button| {
            if let Some(panel) = button.ancestor(adw::Dialog::static_type()).and_downcast::<adw::Dialog>() {
                panel.close();
            }
            b.new_bookmark("", "", false);
        });
        header.pack_start(&new);
    }

    fn show_history(self: &Rc<Self>) {
        let header = self.panel(
            "History",
            "No history yet",
            |b| b.history.borrow().iter().map(|v| Item { title: if v.title.is_empty() { address::pretty(&v.url) } else { v.title.clone() }, subtitle: address::editable(&v.url), key: v.url.clone() }).collect(),
            |b, url| b.open(url),
            Some(Rc::new(|b: &Rc<Browser>, url: &str| {
                b.history.borrow_mut().retain(|v| v.url != url);
                store::write(&b.history_file(), &*b.history.borrow());
            })),
        );
        // As the Mac's History has them at its foot. Clear… takes the list away, as what it shows goes.
        header.pack_start(&gtk::Button::builder().label("Export…").action_name("win.export-history").build());
        let clear = gtk::Button::builder().label("Clear…").build();
        let b = self.clone();
        clear.connect_clicked(move |button| {
            if let Some(panel) = button.ancestor(adw::Dialog::static_type()).and_downcast::<adw::Dialog>() {
                panel.close();
            }
            b.clear_history();
        });
        header.pack_start(&clear);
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
        let (top, folded, bare) = {
            let settings = self.settings.borrow();
            // A column of icons has no room for the address.
            (settings.tabs_on_top, settings.folded, settings.hide_toolbar && !settings.tabs_icons)
        };
        // A floating sidebar goes back in whatever changes (the Mac's floatingSidebarHeld).
        self.split.set_collapsed(false);
        self.split.set_show_sidebar(!top && !folded);
        self.tab_bar.set_visible(top && !folded);
        self.enable("floating-sidebar", !top && folded);
        // Show Toolbar is the sidebar's, as on the Mac: with the tabs across the top the bar stays.
        self.enable("toolbar", !top && !self.settings.borrow().tabs_icons);
        self.show_toolbar(top || !bare);
        self.side_top.edge.set_visible(!top && folded && bare);
        self.icons_only();
    }

    /// The address and the page's buttons above the page, or at the sidebar's top with the
    /// window's buttons, the page then the window's whole height (View › Show Toolbar).
    fn show_toolbar(&self, on: bool) {
        let s = &self.side_top;
        if s.field_row.get_visible() != on {
            return;
        }
        self.header.set_visible(on);
        s.buttons.set_visible(!on);
        s.window_buttons.set_visible(!on);
        // Its own, so the sidebar laid over the page shows them once.
        s.header.set_show_end_title_buttons(on);
        s.field_row.set_visible(!on);
        // The space's button at the sidebar's foot, as Arc's, leaving the header room.
        let air = if on { 0 } else { 6 };
        self.space_button.set_margin_start(air);
        self.space_button.set_margin_top(air);
        self.space_button.set_margin_bottom(air);
        if on {
            s.field_row.remove(&s.field_line);
            s.field_row.remove(&self.ext_box);
            s.clamp.set_child(Some(&s.field_line));
            self.header.pack_end(&self.ext_box);
            s.foot.remove(&self.space_button);
            s.header.pack_start(&self.space_button);
        } else {
            s.clamp.set_child(None::<&gtk::Widget>);
            self.header.remove(&self.ext_box);
            s.field_row.append(&s.field_line);
            s.field_row.append(&self.ext_box);
            s.header.remove(&self.space_button);
            s.foot.append(&self.space_button);
        }
    }

    /// View › Toggle Floating Sidebar (the Mac's, no keys until given some in Settings): the folded
    /// sidebar out over the page, and back in again, by Escape, or by a click on the page.
    fn toggle_floating_sidebar(&self) {
        let (top, folded) = {
            let settings = self.settings.borrow();
            (settings.tabs_on_top, settings.folded)
        };
        if top || !folded {
            return;
        }
        // Collapsed, the split view lays the sidebar over the page; folded it stays so, unseen.
        if self.floating_sidebar() {
            self.split.set_show_sidebar(false);
        } else {
            self.split.set_collapsed(true);
            self.split.set_show_sidebar(true);
        }
    }

    /// The folded sidebar out over the page.
    fn floating_sidebar(&self) -> bool {
        self.split.is_collapsed() && self.split.shows_sidebar()
    }

    /// Escape puts the floating sidebar back, as on the Mac.
    fn watch_floating_sidebar(self: &Rc<Self>) {
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let b = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, _| match b.upgrade() {
            Some(b) if key == gdk::Key::Escape && b.floating_sidebar() => {
                b.toggle_floating_sidebar();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        self.window.add_controller(keys);
        // The pointer at the page's left edge brings it out, as the Mac's folded column comes.
        let motion = gtk::EventControllerMotion::new();
        let b = Rc::downgrade(self);
        motion.connect_enter(move |_, _, _| {
            if let Some(b) = b.upgrade().filter(|b| !b.floating_sidebar()) {
                b.toggle_floating_sidebar();
            }
        });
        self.side_top.edge.add_controller(motion);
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
        // Back from a document is the page it was opened from.
        let document = self.current().is_some_and(|p| markdown::showing(&p));
        self.enable("back", view.as_ref().is_some_and(|v| v.can_go_back() || (document && markdown::shows(v).is_some())));
        self.enable("forward", view.as_ref().is_some_and(|v| v.can_go_forward()));
        let site = address::site(&self.current_url());
        self.enable("shield", site.is_some());
        self.state_of("shield", site.as_ref().is_none_or(|s| !shield::paused(&self.settings.borrow().shield_paused, s)));
        self.enable("dusk", site.is_some());
        self.enable("site-style", site.is_some());
        self.state_of("dusk", site.as_ref().is_some_and(|s| self.dusk_on(s)));
        self.enable("float-here", site.is_some());
        self.state_of("float-here", site.as_ref().is_none_or(|s| !self.settings.borrow().grounded.contains(s)));
        self.enable("popups-here", site.is_some());
        self.enable("reopen-tab", !self.closed.borrow().is_empty());
        self.enable("clear-site-reload", self.current_url().starts_with("http"));
        self.state_of("popups-here", site.as_ref().is_some_and(|s| self.settings.borrow().popups_allowed.contains(s)));
        if let Some(page) = self.current() {
            self.show_progress(&page);
        }
        self.device_sync();
    }

    fn save_settings(&self) {
        store::write("settings.json", &*self.settings.borrow());
        syncing::changed();
    }

    fn save(&self) {
        self.save_tabs();
        syncing::changed();
        if self.history_changed.replace(false) {
            store::write(&self.history_file(), &*self.history.borrow());
        }
    }

    /// The tabs open now, as session.json keeps them.
    fn session(&self) -> store::Session {
        let mut session = store::Session { tabs: Vec::new(), active: -1, groups: self.groups.borrow().clone() };
        let front = self.current();
        for page in self.pages() {
            // shortcut: a pin's home is taken at the first save after pinning, not the moment of it.
            let pinned = page.is_pinned();
            let Some((url, private, touched, folder, home, named, muted)) = self.tab(&page, |t| {
                if !pinned {
                    t.home.clear();
                } else if t.home.is_empty() {
                    t.home.clone_from(&t.url);
                }
                (t.url.clone(), t.private, t.seen, t.folder.clone(), t.home.clone(), t.named, t.muted)
            }) else { continue };
            // Private tabs and an agent's are never written down. One in front: the tab kept just
            // before it is, not the first of the row; an empty one stays an empty one (the Mac's).
            if private || url.is_empty() || agent::is_agents(&page) {
                if front.as_ref() == Some(&page) && (private || !url.is_empty()) {
                    session.active = session.tabs.len().max(1) as i32 - 1;
                }
                continue;
            }
            let mut touched = touched;
            if front.as_ref() == Some(&page) {
                session.active = session.tabs.len() as i32;
                touched = store::now();
            }
            let title = page.title().to_string();
            let pin = page.is_pinned().then(|| title.chars().next().unwrap_or('•').to_uppercase().to_string());
            let folder = if pin.is_some() { folder } else { String::new() };
            let group = self.group_of(&page).unwrap_or_default();
            session.tabs.push(store::Entry { url, title, pin, touched, folder, home, group, named, muted, ..Default::default() });
        }
        // A group whose tabs are none of those written (private ones) isn't kept.
        session.groups.retain(|g| session.tabs.iter().any(|t| t.group == g.id));
        session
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
        // Start with a fresh window keeps what you said to keep: pins, groups and named tabs.
        let session: store::Session = store::read("session.json");
        let session = if self.settings.borrow().restore { session } else { store::fresh(session) };
        self.open_session(&session);
        // Started for a link: the link is the page in front, and last time's stays asleep.
        if opening {
            return;
        }
        if session.tabs.is_empty() || session.active < 0 {
            self.new_tab("", false);
        } else {
            self.selected();
        }
        // Tabs left alone while Search was quit go now, as on the Mac at launch.
        let front: Vec<adw::TabPage> = self.current().into_iter().collect();
        self.close_idle(&front, store::now());
    }

    /// A set of tabs in the row, none loaded yet.
    fn open_session(&self, session: &store::Session) {
        self.restoring.set(true);
        self.groups.replace(session.groups.clone());
        let pages: Vec<_> = session
            .tabs
            .iter()
            .map(|entry| {
                let page = self.add_page(&entry.url, Some(&entry.title), false, None);
                self.tabs.set_page_pinned(&page, entry.pin.is_some());
                self.tab(&page, |t| {
                    if entry.touched > 0 {
                        t.seen = entry.touched;
                    }
                    (t.named, t.muted) = (entry.named, entry.muted);
                });
                if entry.pin.is_some() {
                    self.tab(&page, |t| (t.folder.clone_from(&entry.folder), t.home.clone_from(&entry.home)));
                } else {
                    self.tab(&page, |t| t.group.clone_from(&entry.group));
                }
                page
            })
            .collect();
        if let Some(front) = usize::try_from(session.active).ok().and_then(|i| pages.get(i)) {
            self.tabs.set_selected_page(front);
        }
        self.restoring.set(false);
        self.folders_changed();
        // What extensions are told of the groups from now on is measured from these.
        self.ext_groups_told();
    }

    fn connect(self: &Rc<Self>) {
        let b = self.clone();
        self.tabs.connect_selected_page_notify(move |_| b.selected());
        let b = self.clone();
        self.tabs.connect_close_page(move |tabs, page| {
            // Pinned tabs stay until they are unpinned, as in the tab bar.
            let closes = !page.is_pinned();
            // A document with edits asks first, then closes again.
            if closes && markdown::dirty(page) {
                let (b2, p2) = (b.clone(), page.clone());
                b.leave_markdown(page, move || b2.tabs.close_page(&p2));
                tabs.close_page_finish(page, false);
                return glib::Propagation::Stop;
            }
            if closes && b.in_pair(page) {
                b.leave_split(page);
            }
            // Switching spaces takes tabs away without closing them.
            if let Some((url, false, named, muted, state)) = b.tab(page, |t| (t.url.clone(), t.private, t.named, t.muted, t.view.as_ref().map_or_else(|| t.kept.clone(), |v| if v.is_loading() { None } else { v.session_state() }))).filter(|t| closes && !t.0.is_empty() && !b.restoring.get()) {
                // When it closed, for Clear History's range; its group, to come back into; its
                // name, mute and own history, to come back with (the Mac's Ghost).
                let group = b.group_leaving(page);
                let mut closed = b.closed.borrow_mut();
                closed.push(store::Entry { url, title: page.title().into(), touched: store::now(), group, named, muted, state, batch: BATCH.get().0, ..Default::default() });
                // The pages' histories of the last 25 kept, the addresses of all.
                if let Some(old) = closed.len().checked_sub(26).and_then(|i| closed.get_mut(i)) {
                    old.state = None;
                }
                drop(closed);
                b.enable("reopen-tab", true);
            }
            if closes {
                b.forget_picture(page);
                permissions::forget(page);
                pull_request::forget(page);
                PAGE_COLOURS.with_borrow_mut(|c| c.remove(page));
                popunders::forget(page);
                markdown::forget(page);
                b.float_follows(page, true);
            }
            tabs.close_page_finish(page, closes);
            if closes {
                b.show_sharing();
            }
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
                b.ext_tab_removed(tab.id, tab.view.as_ref(), tab.private);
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
            if tabs.n_pages() == 0 && !b.restoring.get() {
                b.new_tab("", false);
            }
            b.save_soon();
        });
        let b = self.clone();
        self.tabs.connect_page_reordered(move |_, page, at| {
            b.group_reordered(page, at);
            b.save_soon();
        });
        let b = self.clone();
        self.tabs.connect_setup_menu(move |_, page| {
            if let Some(page) = page {
                b.state_of("menu-pin", page.is_pinned());
                b.enable("menu-split", b.split_takes(page));
                b.fill_group_menu(page);
                b.menu_page.replace(Some(page.clone()));
            }
        });

        // The row of tabs down the left is the same row, drawn as a list; a tab dragged from it onto the page splits.
        self.split_on_drop(&self.tabs);
        self.folders_setup();
        self.column_menu();
        self.strip_menu();
        self.live_setup();
        // Once for the profile, by its first window.
        if self.first {
            self.sync_start();
            if self.settings.borrow().agents {
                self.agents_listen(true);
            }
        }
        let b = self.clone();
        self.list.bind_model(Some(&self.tabs.pages()), move |object| {
            let page = object.downcast_ref::<adw::TabPage>().expect("a tab").clone();
            let line = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(8).build();
            // The site's icon, or its letter until it has one.
            let icon = gtk::Image::builder().pixel_size(16).valign(gtk::Align::Center).build();
            page.bind_property("icon", &icon, "gicon").sync_create().build();
            folders::backdrop(&icon, page.icon());
            let i = icon.clone();
            page.connect_icon_notify(move |p| folders::backdrop(&i, p.icon()));
            let letter = adw::Avatar::builder().size(16).show_initials(true).build();
            page.bind_property("title", &letter, "text").sync_create().build();
            page.bind_property("icon", &icon, "visible").transform_to(|_, icon: Option<gio::Icon>| Some(icon.is_some())).sync_create().build();
            page.bind_property("icon", &letter, "visible").transform_to(|_, icon: Option<gio::Icon>| Some(icon.is_none())).sync_create().build();
            line.append(&letter);
            let title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build();
            page.bind_property("title", &title, "label").sync_create().build();
            let pin = gtk::Image::builder().icon_name("view-pin-symbolic").css_classes(["dim-label"]).build();
            let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close Tab").valign(gtk::Align::Center).css_classes(["flat", "circular"]).build();
            let (b2, p) = (b.clone(), page.clone());
            close.connect_clicked(move |_| b2.close(&p));
            line.append(&icon);
            // A GitHub pull request's state, after its title and with it (pull_request.rs).
            let pull = gtk::Image::builder().pixel_size(16).valign(gtk::Align::Center).build();
            pull_request::sign(&page, &pull);
            let titled = gtk::Box::builder().spacing(8).hexpand(true).build();
            title.set_hexpand(false);
            titled.append(&title);
            titled.append(&pull);
            line.append(&titled);
            let marks = gtk::Box::builder().spacing(2).build();
            b.capture_marks(&page, &marks);
            line.append(&marks);
            // The tab bar's indicator (a coding agent's tab) in the row too.
            let indicator = gtk::Image::new();
            page.bind_property("indicator-icon", &indicator, "gicon").sync_create().build();
            page.bind_property("indicator-icon", &indicator, "visible").transform_to(|_, icon: Option<gio::Icon>| Some(icon.is_some())).sync_create().build();
            page.bind_property("indicator-tooltip", &indicator, "tooltip-text").sync_create().build();
            line.append(&indicator);
            line.append(&pin);
            line.append(&close);
            // Its pin and close shown as it is pinned or not, and the title as icons-only says.
            folders::tab_line(line.upcast_ref(), b.settings.borrow().tabs_icons, page.is_pinned());
            let (b2, l) = (b.clone(), line.clone());
            page.connect_pinned_notify(move |p| folders::tab_line(l.upcast_ref(), b2.settings.borrow().tabs_icons, p.is_pinned()));
            let row = gtk::ListBoxRow::builder().child(&line).build();
            Browser::drag_to_split(&row);
            b.drop_on_row(&row);
            b.glance(&row, &page);
            b.memory_title(&row, &page, &title);

            let menu = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
            let (b2, r) = (b.clone(), row.clone());
            menu.connect_pressed(move |_, _, x, y| {
                b2.state_of("menu-pin", page.is_pinned());
                b2.enable("menu-split", b2.split_takes(&page));
                b2.fill_group_menu(&page);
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
                // The other side of the split in front: only the keyboard moves.
                match b.view(&page).filter(|_| b.in_pair(&page) && b.tabs.selected_page().is_some_and(|s| b.in_pair(&s))) {
                    Some(view) => drop(view.grab_focus()),
                    None => b.tabs.set_selected_page(&page),
                }
            }
        });
        let b = self.clone();
        self.tabs.pages().connect_items_changed(move |_, _, _, _| {
            if let Some(page) = b.current() {
                b.list.select_row(b.list.row_at_index(b.tabs.page_position(&page)).as_ref());
            }
            // The groups looked at again once the row has changed: a group's last tab gone, a
            // new tab among a group's put after them (groups.rs).
            b.groups_soon();
        });

        // The field.
        let b = self.clone();
        self.field.connect_changed(move |_| b.typing());
        let b = self.clone();
        self.site_chip.connect_clicked(move |_| {
            b.site_off();
            b.field.grab_focus();
        });
        let b = self.clone();
        self.field.connect_activate(move |field| {
            let chosen = b.suggestion_list.selected_row().filter(|_| b.suggestions.is_visible()).and_then(|row| b.suggested.borrow().get(row.index() as usize).cloned());
            let text = field.text().to_string();
            // The grey ending taken: the place it came from, at its own address.
            let ending = text != *b.typed.borrow() && text.starts_with(b.typed.borrow().as_str());
            let finished = chosen.or_else(|| ending.then(|| b.finished_place(&text)).flatten());
            b.go(&finished.unwrap_or(text));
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
                gdk::Key::Tab if b.site_tab() => glib::Propagation::Stop,
                gdk::Key::BackSpace if b.field.text().is_empty() && { let on = b.site_search.borrow().is_some(); on } => {
                    b.site_off();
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
        self.store_banner.connect_button_clicked(move |banner| {
            if let Some(id) = crx::store_id(&b.current_url()) {
                banner.set_revealed(false);
                b.ext_install_from_store(&id);
            }
        });

        let b = self.clone();
        self.window.connect_close_request(move |window| {
            // Each document with edits asks in turn, the other windows' too when the first takes
            // them with it; Cancel keeps the window.
            let windows = if b.first { windows::all() } else { vec![b.clone()] };
            if let Some((owner, page)) = windows.into_iter().find_map(|w| w.pages().into_iter().find(markdown::dirty).map(|p| (w, p))) {
                let window = window.clone();
                owner.window.present();
                owner.leave_markdown(&page, move || window.close());
                return glib::Propagation::Stop;
            }
            // Quitting stops the downloads under way: asked first, Cancel the default (the Mac's shouldQuit).
            let running = DOWNLOADING.with_borrow(Vec::len);
            if b.first && running > 0 && !QUIT_AGREED.get() {
                let body = if running == 1 { "A download is still in progress. Quitting now will stop it.".to_string() } else { format!("{running} downloads are still in progress. Quitting now will stop them.") };
                let dialog = adw::AlertDialog::builder().heading("Quit Search?").body(body).close_response("cancel").default_response("cancel").build();
                dialog.add_responses(&[("cancel", "Cancel"), ("quit", "Quit")]);
                dialog.set_response_appearance("quit", adw::ResponseAppearance::Destructive);
                let w = window.clone();
                dialog.connect_response(Some("quit"), move |_, _| {
                    QUIT_AGREED.set(true);
                    w.close();
                });
                dialog.present(Some(window));
                return glib::Propagation::Stop;
            }
            b.closing.set(true);
            // The first window's size is the one a new start takes.
            if b.first {
                let mut settings = b.settings.borrow_mut();
                (settings.width, settings.height) = window.default_size();
            }
            b.save_settings();
            b.save();
            if let Some(app) = window.application().filter(|_| b.first) {
                session_cookies::save_before_quit(&app);
            }
            b.window_closing();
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
            let keys = shortcuts::keys_for(name, keys, &self.settings.borrow().shortcuts);
            app.set_accels_for_action(&format!("win.{name}"), &keys.iter().map(String::as_str).collect::<Vec<_>>());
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

        // From a private tab, a private one, as the Mac's #121.
        action!("new-tab", ["<Ctrl>t"], |b| drop(b.new_tab("", b.current().and_then(|p| b.tab(&p, |t| t.private)).unwrap_or(false))));
        action!("new-window", ["<Ctrl>n"], |b| b.new_window());
        action!("new-private-tab", ["<Ctrl><Shift>n"], |b| drop(b.new_tab("", true)));
        action!("close-tab", ["<Ctrl>w"], |b| {
            if let Some(page) = b.current() {
                // A grouped tab's page is put away first, its row kept (groups.rs).
                if b.puts_away(&page) {
                    b.put_away(&page);
                } else {
                    b.close(&page);
                }
            }
        });
        action!("reopen-tab", ["<Ctrl><Shift>t"], |b| b.reopen_closed());
        action!("fold-groups", ["<Alt>bracketleft"], |b| b.fold_all_groups(true));
        action!("unfold-groups", ["<Alt>bracketright"], |b| b.fold_all_groups(false));
        action!("duplicate-tab", ["<Ctrl>d"], |b| {
            if let Some(page) = b.current() {
                b.duplicate(&page);
            }
        });
        action!("switch-tab", ["<Ctrl>k"], |b| b.show_tabs());
        action!("next-tab", ["<Ctrl><Shift>bracketright", "<Ctrl>braceright", "<Ctrl>Page_Down"], |b| { b.tabs.select_next_page(); });
        action!("previous-tab", ["<Ctrl><Shift>bracketleft", "<Ctrl>braceleft", "<Ctrl>Page_Up"], |b| { b.tabs.select_previous_page(); });
        action!("address", ["<Ctrl>l", "<Alt>d", "F6"], |b| {
            // The field in the folded sidebar, with Show Toolbar off: out over the page with it.
            if b.side_top.field_row.get_visible() && b.settings.borrow().folded && !b.floating_sidebar() {
                b.toggle_floating_sidebar();
            }
            b.field.grab_focus();
        });
        action!("back", ["<Ctrl>bracketleft", "<Alt>Left"], |b| {
            if let Some(page) = b.current().filter(markdown::showing) {
                return b.leave_markdown(&page, || {});
            }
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
            if b.current().is_some_and(|page| b.reload_markdown(&page)) {
                return;
            }
            if let Some(view) = b.current_view() {
                view.reload();
            }
        });
        action!("reload-origin", ["<Ctrl><Alt>r", "<Ctrl>F5"], |b| {
            if let Some(view) = b.current_view() {
                view.reload_bypass_cache();
            }
        });
        action!("clear-site-reload", none, |b| b.clear_site_and_reload());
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
            // In a Markdown document the keys are its Save As, as its menu says.
            if let Some(page) = b.current().filter(markdown::showing) {
                return b.save_markdown(&page, true, |_| {});
            }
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
        action!("live-new", none, |b| b.live_new());
        action!("tabs-icons", none, self.settings.borrow().tabs_icons, |b| {
            let icons = {
                let mut settings = b.settings.borrow_mut();
                settings.tabs_icons = !settings.tabs_icons;
                settings.tabs_icons
            };
            b.state_of("tabs-icons", icons);
            b.layout();
            b.save_settings();
        });
        action!("tab-memory", none, self.settings.borrow().tab_memory, |b| {
            let on = {
                let mut settings = b.settings.borrow_mut();
                settings.tab_memory = !settings.tab_memory;
                settings.tab_memory
            };
            b.state_of("tab-memory", on);
            b.save_settings();
        });
        action!("fold", ["<Ctrl>s"], |b| {
            if let Some(page) = b.current().filter(markdown::showing) {
                return b.save_markdown(&page, false, |_| {});
            }
            {
                let mut settings = b.settings.borrow_mut();
                settings.folded = !settings.folded;
            }
            b.layout();
            b.save_settings();
        });
        action!("floating-sidebar", none, |b| b.toggle_floating_sidebar());
        // As the Mac's and Arc's View › Show Toolbar, no keys at first.
        action!("toolbar", none, !self.settings.borrow().hide_toolbar, |b| {
            let hidden = {
                let mut settings = b.settings.borrow_mut();
                settings.hide_toolbar = !settings.hide_toolbar;
                settings.hide_toolbar
            };
            b.state_of("toolbar", !hidden);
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
                    bookmarks.insert(0, store::Bookmark { id: String::new(), title: page.title().into(), url, folder: String::new() });
                }
                had
            };
            b.bookmarks_changed();
            b.toast(if had { "Bookmark removed" } else { "Bookmarked" });
        });
        action!("edit-bookmark", ["<Ctrl><Alt>b"], |b| b.edit_bookmark());
        action!("bookmark-all", none, |b| b.bookmark_all_tabs());
        action!("new-bookmark", none, |b| b.new_bookmark("", "", false));
        action!("import-bookmarks", none, |b| b.import_bookmarks());
        action!("export-bookmarks", none, |b| b.export_bookmarks());
        action!("import-browsers", none, |b| b.import_from_browsers());
        action!("settings", ["<Ctrl>comma"], |b| b.show_settings());
        action!("passwords", none, |b| b.show_passwords());
        action!("import-passwords", none, |b| b.import_passwords());
        action!("cards", none, |b| b.show_cards());
        action!("addresses", none, |b| b.show_addresses());
        action!("site-choices", none, |b| b.show_site_choices());
        action!("float", ["<Ctrl><Shift>p"], |b| b.toggle_float());
        action!("fill-password", ["<Ctrl><Shift>l"], |b| b.fill_password());
        action!("split", ["<Ctrl><Shift>backslash"], |b| b.toggle_split());
        action!("split-stack", none, false, |b| b.toggle_stacked());
        action!("menu-split", none, |b| {
            let (Some(front), Some(page)) = (b.tabs.selected_page(), b.menu_page.borrow().clone()) else { return };
            b.split_with(&front, &page);
        });
        action!("new-space", none, |b| b.new_space());
        action!("rename-space", none, |b| b.rename_space());
        action!("space-sites", none, |b| b.edit_space_sites());
        action!("space-gradient", none, |b| b.edit_space_gradient());
        action!("delete-space", none, |b| b.delete_space());
        action!("new-profile", none, |b| b.new_profile());
        let here = match store::profile() {
            "" => "Personal",
            name => name,
        };
        let profile = gio::SimpleAction::new_stateful("profile", Some(glib::VariantTy::STRING), &here.to_variant());
        let b = self.clone();
        profile.connect_activate(move |_, name| {
            if let Some(name) = name.and_then(|n| n.get::<String>()) {
                b.open_profile(&name);
            }
        });
        self.window.add_action(&profile);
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
        action!("dusk", ["<Ctrl><Shift>k"], false, |b| b.toggle_dusk());
        // The Mac's Don't Float Videos Here: leaving this site's tab floats nothing; the keys still do.
        action!("float-here", none, true, |b| {
            let Some(site) = address::site(&b.current_url()) else { return };
            {
                let mut settings = b.settings.borrow_mut();
                match settings.grounded.iter().position(|s| s == &site) {
                    Some(i) => drop(settings.grounded.remove(i)),
                    None => settings.grounded.push(site),
                }
            }
            b.save_settings();
            b.sync();
        });
        // The Mac's Always Allow for a site's blocked windows; ticked again, its windows need a click.
        action!("popups-here", none, false, |b| {
            let Some(site) = address::site(&b.current_url()) else { return };
            {
                let mut settings = b.settings.borrow_mut();
                match settings.popups_allowed.iter().position(|s| s == &site) {
                    Some(i) => drop(settings.popups_allowed.remove(i)),
                    None => settings.popups_allowed.push(site),
                }
            }
            b.save_settings();
            b.sync();
        });
        action!("site-style", none, |b| b.edit_site_style());
        action!("recorder", none, |b| b.recorder_show());
        action!("recorder-record", none, |b| b.recorder_toggle());
        action!("recorder-play", none, |b| b.recorder_play());
        action!("lighthouse", none, |b| b.lighthouse_show());
        action!("extension-devtools", none, |b| b.devtools_show());
        action!("lighthouse-run", none, |b| b.lighthouse_run());
        action!("lighthouse-save", none, |b| b.lighthouse_save());
        action!("archive", none, |b| b.show_archive());
        action!("bookmarks-bar", none, self.settings.borrow().bookmarks_bar, |b| {
            let on = {
                let mut settings = b.settings.borrow_mut();
                settings.bookmarks_bar = !settings.bookmarks_bar;
                settings.bookmarks_bar
            };
            b.state_of("bookmarks-bar", on);
            b.marks_bar.set_visible(on);
            b.save_settings();
        });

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
        action!("capture", none, |b| b.capture());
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
        action!("quit", ["<Ctrl>q"], |b| b.quit());
        action!("close-window", ["<Ctrl><Shift>w"], |b| b.window.close());
        action!("fullscreen", ["F11"], |b| b.window.set_fullscreened(!b.window.is_fullscreen()));
        action!("open-file", ["<Ctrl>o"], |b| {
            let b = b.clone();
            gtk::FileDialog::builder().title("Open File").modal(true).build().open(Some(&b.window.clone()), NO_CANCEL, move |file| {
                if let Ok(file) = file {
                    b.open(&file.uri());
                }
            });
        });
        action!("save-page", none, |b| {
            let Some(view) = b.current_view() else { return };
            let name = format!("{}.mhtml", b.current().map(|p| p.title().replace('/', "-")).unwrap_or_else(|| "Page".into()));
            let window = b.window.clone();
            gtk::FileDialog::builder().title("Save Page As").initial_name(name).modal(true).build().save(Some(&window), NO_CANCEL, move |file| {
                if let Ok(file) = file {
                    view.save_to_file(&file, webkit::SaveMode::Mhtml, NO_CANCEL, |_| {});
                }
            });
        });
        action!("copy-clean", none, |b| {
            let url = b.current_url();
            if !url.is_empty() {
                b.window.clipboard().set_text(&address::clean(&url));
                b.toast("Clean link copied");
            }
        });
        action!("copy-markdown", none, |b| {
            let Some(page) = b.current().filter(|p| !b.url(p).is_empty()) else { return };
            b.window.clipboard().set_text(&format!("[{}]({})", page.title().replace(['[', ']'], ""), b.url(&page)));
            b.toast("Link copied");
        });
        action!("pin-tab", none, |b| {
            if let Some(page) = b.current() {
                b.tabs.set_page_pinned(&page, !page.is_pinned());
                b.save_soon();
            }
        });
        action!("rename-tab", none, |b| {
            if let Some(page) = b.current() {
                b.rename_tab(&page);
            }
        });
        action!("menu-rename", none, |b| {
            let page = b.menu_page.borrow().clone();
            if let Some(page) = page {
                b.rename_tab(&page);
            }
        });
        action!("menu-sleep", none, |b| {
            let page = b.menu_page.borrow().clone();
            if let Some(page) = page {
                b.sleep_unless_typed(&page, true);
            }
        });
        action!("clear-data", ["<Ctrl><Shift>Delete"], |b| {
            let dialog = adw::AlertDialog::builder().heading("Clear Browsing Data?").body("History, cookies, site data and the cache are all removed. You will be signed out of websites. Bookmarks and open tabs stay.").build();
            dialog.add_responses(&[("cancel", "Cancel"), ("clear", "Clear")]);
            dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
            dialog.set_close_response("cancel");
            let b2 = b.clone();
            dialog.connect_response(Some("clear"), move |_, _| {
                b2.history.borrow_mut().clear();
                store::write(&b2.history_file(), &*b2.history.borrow());
                omni::forget_learned();
                b2.closed.borrow_mut().clear();
                // The copies of the rows of tabs too, as the Mac's Backups.wipe.
                store::backups::wipe(&store::dir(), None);
                b2.sync();
                site_data::clear_all(&b2.network);
                // Every space's: those signed out of the others, their cookies and the history each kept alone.
                b2.wipe_own_spaces();
                b2.toast("Browsing data cleared");
            });
            dialog.present(Some(&b.window));
        });
        action!("close-others", none, |b| b.close_tabs(false));
        action!("close-below", none, |b| b.close_tabs(true));
        action!("mute", ["<Ctrl><Shift>m"], |b| {
            if let (Some(page), Some(view)) = (b.current(), b.current_view()) {
                view.set_is_muted(!view.is_muted());
                b.tab(&page, |t| t.muted = view.is_muted());
                b.save_soon();
            }
        });
        action!("clear-history", none, |b| b.clear_history());
        action!("export-history", none, |b| b.export_history());

        // Edit: on the field when it has the cursor, on the page otherwise.
        for (name, text_action, page_command) in [
            ("undo", "text.undo", webkit::EDITING_COMMAND_UNDO),
            ("redo", "text.redo", webkit::EDITING_COMMAND_REDO),
            ("cut", "clipboard.cut", webkit::EDITING_COMMAND_CUT),
            ("copy", "clipboard.copy", webkit::EDITING_COMMAND_COPY),
            ("paste", "clipboard.paste", webkit::EDITING_COMMAND_PASTE),
            ("paste-plain", "clipboard.paste", webkit::EDITING_COMMAND_PASTE_AS_PLAIN_TEXT),
            ("select-all", "selection.select-all", webkit::EDITING_COMMAND_SELECT_ALL),
        ] {
            // No shortcut: the keys already do this where the cursor is.
            add(name, &none, None, Box::new(move |b| match gtk::prelude::GtkWindowExt::focus(&b.window).filter(|w| w.is::<gtk::Text>()) {
                Some(text) => drop(text.activate_action(text_action, None)),
                None => {
                    if let Some(view) = b.current_view() {
                        view.execute_editing_command(page_command);
                    }
                }
            }));
        }

        action!("extensions", none, |b| b.ext_manage());
        action!("web-store", none, |b| b.ext_open_store());
        action!("load-unpacked", none, |b| b.ext_load_unpacked());
        for (name, run) in [
            ("ext-command", Browser::ext_command as fn(&Rc<Browser>, &str)),
            ("ext-do", Browser::ext_do),
            ("ext-menu", Browser::ext_menu_clicked),
        ] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let b = self.clone();
            action.connect_activate(move |_, target| {
                if let Some(target) = target.and_then(|t| t.get::<String>()) {
                    run(&b, &target);
                }
            });
            self.window.add_action(&action);
        }
        // A notification's buttons reach the program, not a window.
        let notified = gio::SimpleAction::new("ext-notification", Some(glib::VariantTy::STRING));
        let b = self.clone();
        notified.connect_activate(move |_, target| {
            if let Some(target) = target.and_then(|t| t.get::<String>()) {
                b.ext_notification(&target);
            }
        });
        app.add_action(&notified);
        // The menu bar's program menu shows About for this.
        let about = gio::SimpleAction::new("about", None);
        let b = self.clone();
        about.connect_activate(move |_, _| {
            adw::AboutDialog::builder()
                .application_name("Search")
                .application_icon(APP_ID)
                .version(env!("CARGO_PKG_VERSION"))
                .developer_name("Office Commun")
                .comments("A small, fast, quiet web browser. This is the unofficial Linux port, on WebKitGTK.")
                .website("https://github.com/KoukeNeko/Search-Linux")
                .license_type(gtk::License::MitX11)
                .build()
                .present(Some(&b.window));
        });
        app.add_action(&about);

        // The tab a menu was opened on, rather than the one in front.
        action!("menu-pin", none, false, |b| {
            let page = b.menu_page.borrow().clone();
            if let Some(page) = page {
                b.tabs.set_page_pinned(&page, !page.is_pinned());
                b.save_soon();
            }
        });
        self.group_actions();
        action!("menu-folder", none, |b| {
            let page = b.menu_page.borrow().clone();
            if let Some(page) = page {
                b.ask_folder(page);
            }
        });
        for (name, remove) in [("rename-folder", false), ("remove-folder", true)] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let b = self.clone();
            action.connect_activate(move |_, folder| {
                let Some(folder) = folder.and_then(|f| f.get::<String>()) else { return };
                if remove {
                    b.refolder(&folder, folders::parent(&folder));
                } else {
                    b.rename_folder(folder);
                }
            });
            self.window.add_action(&action);
        }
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
            // From 1; anything less, asked from outside over D-Bus, is the first rather than a crash.
            let n = n.and_then(|n| n.get::<i32>()).unwrap_or(1).max(1);
            let count = b.tabs.n_pages();
            if count > 0 {
                b.tabs.set_selected_page(&b.tabs.nth_page(if n >= 9 { count - 1 } else { (n - 1).min(count - 1) }));
            }
        });
        self.window.add_action(&jump);
        for n in 1..=9 {
            app.set_accels_for_action(&format!("win.tab({n})"), &[&format!("<Ctrl>{n}")]);
        }

        let space = gio::SimpleAction::new_stateful("space", Some(glib::VariantTy::INT32), &(self.spaces.borrow().current as i32).to_variant());
        let b = self.clone();
        space.connect_activate(move |_, n| {
            if let Some(n) = n.and_then(|n| n.get::<i32>()).and_then(|n| usize::try_from(n).ok()) {
                b.switch_space(n);
            }
        });
        self.window.add_action(&space);
        // Another profile's space, with profiles in one window (onewindow.rs).
        let profile_space = gio::SimpleAction::new("profile-space", Some(glib::VariantTy::new("(si)").unwrap()));
        let b = self.clone();
        profile_space.connect_activate(move |_, v| {
            if let Some((profile, space)) = v.and_then(|v| v.get::<(String, i32)>()) {
                b.go_profile_space(&profile, space);
            }
        });
        self.window.add_action(&profile_space);
        let colour = self.spaces.borrow().list.get(self.spaces.borrow().current).map_or(0, |s| s.colour);
        let space_colour = gio::SimpleAction::new_stateful("space-colour", Some(glib::VariantTy::INT32), &(colour as i32).to_variant());
        let b = self.clone();
        space_colour.connect_activate(move |_, n| {
            if let Some(n) = n.and_then(|n| n.get::<i32>()).and_then(|n| usize::try_from(n).ok()) {
                b.colour_space(n);
            }
        });
        self.window.add_action(&space_colour);
        // Spaces › Sign-ins: true signed in with the other spaces, false with cookies of its own; its state the space in front's.
        let sign_ins = gio::SimpleAction::new_stateful("space-sign-ins", Some(glib::VariantTy::BOOLEAN), &true.to_variant());
        let b = self.clone();
        sign_ins.connect_activate(move |_, shared| {
            if let Some(shared) = shared.and_then(|v| v.get::<bool>()) {
                b.ask_space_sign_ins(shared);
            }
        });
        self.window.add_action(&sign_ins);
        let b = self.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| b.wash());
        for n in 0..9 {
            app.set_accels_for_action(&format!("win.space({n})"), &[&format!("<Ctrl><Alt>{}", n + 1)]);
        }
        // Any address, from the Bookmarks menu.
        let open_url = gio::SimpleAction::new("open-url", Some(glib::VariantTy::STRING));
        let b = self.clone();
        open_url.connect_activate(move |_, url| {
            if let Some(url) = url.and_then(|u| u.get::<String>()) {
                b.open(&url);
            }
        });
        self.window.add_action(&open_url);
        // In a new tab beside, private when the tab in front is.
        let open_tab = gio::SimpleAction::new("open-tab", Some(glib::VariantTy::STRING));
        let b = self.clone();
        open_tab.connect_activate(move |_, url| {
            if let Some(url) = url.and_then(|u| u.get::<String>()) {
                let private = b.current().and_then(|p| b.tab(&p, |t| t.private)).unwrap_or(false);
                b.new_tab(&url, private);
            }
        });
        self.window.add_action(&open_tab);
        // The program menu's Settings, in the desktop's menu bar.
        let preferences = gio::SimpleAction::new("preferences", None);
        let b = self.clone();
        preferences.connect_activate(move |_, _| b.show_settings());
        app.add_action(&preferences);

        let engine = gio::SimpleAction::new_stateful("engine", Some(glib::VariantTy::STRING), &self.settings.borrow().engine.to_variant());
        let b = self.clone();
        engine.connect_activate(move |action, chosen| {
            let Some(chosen) = chosen.and_then(|c| c.get::<String>()) else { return };
            action.set_state(&chosen.to_variant());
            b.settings.borrow_mut().engine = chosen;
            b.save_settings();
        });
        self.window.add_action(&engine);

        // A Settings page by its name, for the field's commands: win.settings-page::privacy.
        let page = gio::SimpleAction::new("settings-page", Some(glib::VariantTy::STRING));
        let b = self.clone();
        page.connect_activate(move |_, name| {
            b.show_settings();
            if let (Some(name), Some(dialog)) = (name.and_then(|n| n.get::<String>()), b.window.visible_dialog().and_downcast::<adw::PreferencesDialog>()) {
                dialog.set_visible_page_name(&name);
            }
        });
        self.window.add_action(&page);
    }
}

/// Whether the desktop shows programs' menus in a menu bar of its own, as Nekoland does.
fn global_menu_bar() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d.eq_ignore_ascii_case("nekoland")))
}

/// The menus, as the Mac app's menu bar has them. Each item shows its shortcut.
fn menubar(app: &adw::Application, marks: &gio::Menu, spaces: &gio::Menu) -> gio::Menu {
    let menu = |sections: &[&[(&str, &str)]]| {
        let menu = gio::Menu::new();
        for section in sections {
            let part = gio::Menu::new();
            for (label, action) in *section {
                let item = gio::MenuItem::new(Some(label), Some(action));
                if let Some(accel) = app.accels_for_action(action).first() {
                    item.set_attribute_value("accel", Some(&accel.to_variant()));
                }
                part.append_item(&item);
            }
            menu.append_section(None, &part);
        }
        menu
    };
    let bar = gio::Menu::new();
    let file = menu(&[
        &[("New Tab", "win.new-tab"), ("New Window", "win.new-window"), ("New Private Tab", "win.new-private-tab"), ("Reopen Closed Tab", "win.reopen-tab")],
        &[("Open Address…", "win.address"), ("Open File…", "win.open-file")],
        &[("Close Tab", "win.close-tab"), ("Close Window", "win.close-window")],
        &[("Save Page As…", "win.save-page"), ("Export History…", "win.export-history"), ("Print…", "win.print")],
    ]);
    // Each profile opens as a window of its own; this one is ticked by the action's state.
    let profiles = gio::Menu::new();
    for name in std::iter::once("Personal".to_string()).chain(store::profiles()) {
        let item = gio::MenuItem::new(Some(&name), None);
        item.set_action_and_target_value(Some("win.profile"), Some(&name.to_variant()));
        profiles.append_item(&item);
    }
    let all = gio::Menu::new();
    all.append_section(None, &profiles);
    all.append_section(None, &menu(&[&[("New Profile…", "win.new-profile")]]));
    file.insert_submenu(1, Some("Profiles"), &all);
    bar.append_submenu(Some("File"), &file);
    bar.append_submenu(
        Some("Edit"),
        &menu(&[
            &[("Undo", "win.undo"), ("Redo", "win.redo")],
            &[("Cut", "win.cut"), ("Copy", "win.copy"), ("Paste", "win.paste"), ("Paste and Match Style", "win.paste-plain"), ("Select All", "win.select-all")],
            &[("Copy Address", "win.copy-address"), ("Copy Clean Link", "win.copy-clean"), ("Copy as Markdown Link", "win.copy-markdown"), ("Fill Saved Password", "win.fill-password")],
            &[("Find…", "win.find"), ("Find Next", "win.find-next"), ("Find Previous", "win.find-previous")],
            &[("Settings…", "win.settings")],
        ]),
    );
    let view = menu(&[
        &[("Show Tabs in Sidebar", "win.tabs-in-sidebar"), ("Tabs as Icons Only", "win.tabs-icons"), ("Show Tab Memory on Hover", "win.tab-memory"), ("Hide Sidebar", "win.fold"), ("Show Toolbar", "win.toolbar"), ("Toggle Floating Sidebar", "win.floating-sidebar"), ("Show Bookmarks Bar", "win.bookmarks-bar")],
        &[("Fold All Groups", "win.fold-groups"), ("Unfold All Groups", "win.unfold-groups")],
        &[("Reload Page", "win.reload"), ("Reload From Origin", "win.reload-origin"), ("Clear Site Data and Reload…", "win.clear-site-reload"), ("Reading Mode", "win.reader"), ("Float Video", "win.float"), ("Float Videos From This Site", "win.float-here")],
        &[("Capture…", "win.capture"), ("Hide Elements…", "win.hide"), ("Hidden on This Site…", "win.hidden"), ("Block Ads on This Site", "win.shield"), ("Allow Pop-ups on This Site", "win.popups-here")],
        &[("Dark Pages on This Site", "win.dusk"), ("Style This Site…", "win.site-style")],
        &[("Zoom In", "win.zoom-in"), ("Zoom Out", "win.zoom-out"), ("Actual Size", "win.zoom-reset")],
    ]);
    let engines = gio::Menu::new();
    for (id, name, _) in address::ENGINES {
        engines.append(Some(name), Some(&format!("win.engine::{id}")));
    }
    let more = gio::Menu::new();
    more.append_submenu(Some("Search Engine"), &engines);
    view.append_section(None, &more);
    view.append_section(None, &menu(&[&[("Web Inspector", "win.inspector"), ("Device Toolbar", "win.device-toolbar"), ("Recorder", "win.recorder"), ("Lighthouse", "win.lighthouse"), ("Extension DevTools", "win.extension-devtools")], &[("Full Screen", "win.fullscreen")]]));
    bar.append_submenu(Some("View"), &view);
    bar.append_submenu(
        Some("Tabs"),
        &menu(&[
            &[("Back", "win.back"), ("Forward", "win.forward")],
            &[("Show Next Tab", "win.next-tab"), ("Show Previous Tab", "win.previous-tab"), ("Search Tabs…", "win.switch-tab")],
            &[("Pin Tab", "win.pin-tab"), ("Rename Tab…", "win.rename-tab"), ("Duplicate Tab", "win.duplicate-tab"), ("Paste and Go", "win.paste-go")],
            &[("Split View", "win.split"), ("Split Above and Below", "win.split-stack")],
            &[("Close Other Tabs", "win.close-others"), ("Close Tabs Below", "win.close-below"), ("Mute Tab", "win.mute")],
        ]),
    );
    bar.append_submenu(Some("Spaces"), spaces);
    let bookmarks = menu(&[
        &[("Add This Page", "win.bookmark"), ("Edit Bookmark…", "win.edit-bookmark"), ("Bookmark All Tabs…", "win.bookmark-all"), ("Show Bookmarks…", "win.bookmarks")],
        &[("Import From Another Browser…", "win.import-browsers"), ("Import Bookmarks…", "win.import-bookmarks"), ("Export Bookmarks…", "win.export-bookmarks")],
    ]);
    bookmarks.append_section(None, marks);
    bar.append_submenu(Some("Bookmarks"), &bookmarks);
    bar.append_submenu(Some("History"), &menu(&[&[("Show History…", "win.history"), ("Archived Tabs…", "win.archive"), ("Downloads…", "win.downloads")], &[("Clear History…", "win.clear-history"), ("Clear Browsing Data…", "win.clear-data")]]));
    bar.append_submenu(Some("Extensions"), &menu(&[&[("Manage Extensions…", "win.extensions")], &[("Chrome Web Store", "win.web-store"), ("Load Unpacked…", "win.load-unpacked")]]));
    bar
}

fn main() -> glib::ExitCode {
    // --profile NAME: that profile, as a Search of its own. Taken off before GTK reads the rest.
    let mut args: Vec<String> = std::env::args().collect();
    if let Some(at) = args.iter().position(|a| a == "--profile") {
        if let Some(name) = args.get(at + 1) {
            store::set_profile(name);
        }
        args.drain(at..(at + 2).min(args.len()));
        if let Ok(me) = std::env::current_exe() {
            store::profile_launcher(&me, APP_ID);
        }
    }
    // --gapplication-app-id runs a second Search beside the first, as for trying a build.
    let app = adw::Application::builder().application_id(store::app_id(APP_ID)).flags(gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::CAN_OVERRIDE_APP_ID).build();
    owner::end_on_lock(&app);
    let browser: Rc<RefCell<Option<Rc<Browser>>>> = Rc::default();
    onewindow::listen(&app, browser.clone());
    let window = move |app: &adw::Application, opening: bool| -> Rc<Browser> {
        let b = browser.borrow_mut().get_or_insert_with(|| Browser::build(app, opening, None)).clone();
        b.window.present();
        b
    };
    // With no DPI from the desktop (-1), WebKitGTK 2.52 gives every view made after the first a
    // NaN zoom, and its pages draw nothing; 96 is what -1 stands for anyway.
    app.connect_startup(|_| {
        if let Some(settings) = gtk::Settings::default().filter(|s| s.gtk_xft_dpi() <= 0) {
            settings.set_gtk_xft_dpi(96 * 1024);
        }
    });
    let activate = window.clone();
    app.connect_activate(move |app| drop(activate(app, false)));
    // Links from other apps, and addresses on the command line.
    app.connect_open(move |app, files, _| {
        let b = window(app, true);
        for file in files {
            b.open_routed(&file.uri());
        }
    });
    app.run_with_args(&args)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_on_a_grey_ending() {
        let places = ["https://www.youtube.com/watch?v=x", "https://www.youtube.com/", "https://youtube.com/feed"];
        // The row that reads as the field, at its own www address.
        assert_eq!(finished("youtube.com", places.into_iter()).as_deref(), Some("https://www.youtube.com/"));
        assert_eq!(finished("YouTube.com", places.into_iter()).as_deref(), Some("https://www.youtube.com/"));
        assert_eq!(finished("youtube.com/feed", places.into_iter()).as_deref(), Some("https://youtube.com/feed"));
        // None that reads so: the words as an address, as before.
        assert_eq!(finished("youtube.co", places.into_iter()), None);
        // Finished as the site alone from a page inside it: that site's front door, www. and all.
        let inside = ["http://www.localtest.me:8771/b.html", "https://www.example.org/a?q=1"];
        assert_eq!(finished("localtest.me:8771", inside.into_iter()).as_deref(), Some("http://www.localtest.me:8771/"));
        assert_eq!(finished("example.org", inside.into_iter()).as_deref(), Some("https://www.example.org/"));
        assert_eq!(finished("localtest.me:8771/b.html", inside.into_iter()).as_deref(), Some("http://www.localtest.me:8771/b.html"));
        assert_eq!(finished("example.org", ["file:///example.org"].into_iter()), None);
    }
}