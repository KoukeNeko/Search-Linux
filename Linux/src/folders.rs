//! Folders among the pinned tabs (the Mac's PinFolders, as Arc's pinned list has them): a
//! pinned tab may be in a named folder, drawn in the sidebar under the folder's line, which a
//! click folds and opens. Which folder is the tab's own, kept with it in session.json; which
//! folders are folded, in settings.json. A folder's tabs stay side by side in the row.
//! A folder in a folder is named by its path, `Work/Docs`, as the Mac's PinFolders nest them.

use crate::Browser;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::{cell::{Cell, RefCell}, collections::HashMap, rc::Rc, time::Duration};
use webkit::prelude::*;

thread_local! {
    /// The tab line of a row showing its folded folder's line instead.
    static ASIDE: RefCell<HashMap<gtk::ListBoxRow, gtk::Widget>> = RefCell::default();
    /// Each pinned tab's page as it was last in front, for its card (PinPreview).
    static KEPT: RefCell<HashMap<adw::TabPage, gdk::Texture>> = RefCell::default();
}

/// A process's memory as Chrome counts it on Linux, its private footprint (anonymous resident
/// memory and swap, from /proc/<pid>/status), the nearest to the Mac's phys_footprint; in bytes.
fn footprint(status: &str) -> Option<u64> {
    let kb = |key: &str| status.lines().find_map(|l| l.strip_prefix(key)?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    Some((kb("RssAnon:")? + kb("VmSwap:").unwrap_or(0)) * 1024)
}

/// A process's pid in the innermost pid namespace it is in, from its status's NSpid line.
fn inner_pid(status: &str) -> Option<u32> {
    status.lines().find_map(|l| l.strip_prefix("NSpid:"))?.split_whitespace().last()?.parse().ok()
}

/// The status of the process that is `pid` in the pid namespace of inode `ns`: a web process runs
/// in a sandbox of its own (bubblewrap), where its pid isn't this computer's.
fn process_status(pid: u32, ns: u64) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::read_dir("/proc").ok()?.flatten().find_map(|entry| {
        entry.file_name().to_str()?.parse::<u32>().ok()?;
        (std::fs::metadata(entry.path().join("ns/pid")).ok()?.ino() == ns).then_some(())?;
        let status = std::fs::read_to_string(entry.path().join("status")).ok()?;
        (inner_pid(&status)? == pid).then_some(status)
    })
}

/// As the Mac's ByteCountFormatter says memory: "183 MB", "1.2 GB".
fn memory_text(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    if mb < 1024.0 { format!("{} MB", mb.round()) } else { format!("{:.1} GB", mb / 1024.0) }
}

/// A tab's line in the sidebar (letter, icon, title, camera and microphone, pin, close) with its
/// title or as its icon only.
pub fn tab_line(line: &gtk::Widget, icons: bool, pinned: bool) {
    let parts: Vec<gtk::Widget> = std::iter::successors(line.first_child(), gtk::Widget::next_sibling).collect();
    let [_, _, title, _, pin, close] = parts.as_slice() else { return };
    title.set_visible(!icons);
    pin.set_visible(pinned && !icons);
    close.set_visible(!pinned && !icons);
    line.set_halign(if icons { gtk::Align::Center } else { gtk::Align::Fill });
}

/// A site's icon that would all but vanish into the sidebar, a pale one on the light or a black
/// one on the dark, sits on a small plate of the other kind (the Mac's IconBackdrop).
/// shortcut: worked out as the icon comes; switching light and dark later doesn't redo it.
pub fn backdrop(image: &gtk::Image, icon: Option<gio::Icon>) {
    thread_local!(static STYLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if !STYLED.replace(true) {
        let css = gtk::CssProvider::new();
        css.load_from_string(".plate-dark, .plate-light { padding: 2px; border-radius: 5px; } .plate-dark { background: #3d3846; } .plate-light { background: #f6f5f4; }");
        gtk::style_context_add_provider_for_display(&WidgetExt::display(image), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    image.remove_css_class("plate-dark");
    image.remove_css_class("plate-light");
    let Some(texture) = icon.and_downcast::<gdk::Texture>() else { return };
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let mut pixels = vec![0u8; width * height * 4];
    texture.download(&mut pixels, width * 4);
    let Some(light) = lightness(&pixels) else { return };
    match adw::StyleManager::default().is_dark() {
        false if light > 0.85 => image.add_css_class("plate-dark"),
        true if light < 0.2 => image.add_css_class("plate-light"),
        _ => {}
    }
}

/// How light an icon is, 0 to 1: the mean luminance of its opaque pixels (premultiplied BGRA,
/// as GDK gives them); None for one mostly clear.
fn lightness(bgra: &[u8]) -> Option<f64> {
    let opaque: Vec<f64> = bgra
        .chunks_exact(4)
        .filter(|p| p[3] >= 200)
        .map(|p| (0.0722 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.2126 * f64::from(p[2])) / f64::from(p[3]))
        .collect();
    (opaque.len() * 10 >= bgra.len() / 4 && !opaque.is_empty()).then(|| opaque.iter().sum::<f64>() / opaque.len() as f64)
}

/// A folder's path and the paths of the folders it is in, outermost first: `A/B` gives `A`, `A/B`.
fn prefixes(path: &str) -> Vec<&str> {
    path.match_indices('/').map(|(i, _)| &path[..i]).chain((!path.is_empty()).then_some(path)).collect()
}

/// Whether a tab of folder `path` is in `folder`, or in a folder inside it.
fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// `path` with folder `old` become `new`, if it is in `old`.
fn moved(path: &str, old: &str, new: &str) -> Option<String> {
    within(path, old).then(|| [new, path[old.len()..].trim_start_matches('/')].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/"))
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(up, _)| up)
}

/// A typed folder path, its parts trimmed and empty ones gone.
fn tidy(path: &str) -> String {
    path.split('/').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")
}

#[test]
fn folder_paths() {
    assert_eq!(prefixes("A/B/C"), ["A", "A/B", "A/B/C"]);
    assert!(prefixes("").is_empty());
    assert!(within("A/B", "A") && within("A", "A") && !within("AB", "A"));
    assert_eq!(moved("A/B", "A", "X").as_deref(), Some("X/B"));
    assert_eq!(moved("A/B", "A/B", "A").as_deref(), Some("A"));
    assert_eq!(moved("A/B", "A", "").as_deref(), Some("B"));
    assert_eq!(moved("AB", "A", "X"), None);
    assert_eq!((parent("A/B"), parent("A")), ("A", ""));
    assert_eq!(tidy(" Work / /Docs/ "), "Work/Docs");
}

#[test]
fn lightness_of_icons() {
    let white = [255u8, 255, 255, 255].repeat(4);
    let navy = [128u8, 0, 0, 255].repeat(4);
    assert!(lightness(&white).unwrap() > 0.99);
    assert!(lightness(&navy).unwrap() < 0.1);
    assert_eq!(lightness(&[0u8; 16]), None);
}

/// A row showing `line` (a folder's or a group's, "folder-line") in place of its tab, the tab kept
/// aside; with None, its tab again.
pub fn show_in_row(row: &gtk::ListBoxRow, line: Option<gtk::Widget>) {
    match line {
        Some(line) => {
            if let Some(tab) = row.child().filter(|c| !c.has_css_class("folder-line")) {
                ASIDE.with_borrow_mut(|aside| aside.insert(row.clone(), tab));
            }
            row.set_child(Some(&line));
        }
        None => {
            if let Some(tab) = ASIDE.with_borrow_mut(|aside| aside.remove(row)) {
                row.set_child(Some(&tab));
            }
        }
    }
}

impl Browser {
    pub fn folder_at(&self, index: i32) -> String {
        let page = u32::try_from(index).ok().and_then(|i| self.tabs.pages().item(i)).and_downcast::<adw::TabPage>();
        page.filter(adw::TabPage::is_pinned).and_then(|p| self.tab(&p, |t| t.folder.clone())).unwrap_or_default()
    }

    pub fn is_front(&self, index: i32) -> bool {
        self.tabs.selected_page().is_some_and(|p| self.tabs.page_position(&p) == index)
    }

    fn folded(&self, folder: &str) -> bool {
        self.settings.borrow().folded_folders.iter().any(|f| f == folder)
    }

    /// The outermost folded folder a tab of `path` is in.
    fn shut<'a>(&self, path: &'a str) -> Option<&'a str> {
        prefixes(path).into_iter().find(|p| self.folded(p))
    }

    /// The sidebar's folder lines, and its folded tabs hidden but for the one in front.
    pub fn folders_setup(self: &Rc<Self>) {
        let b = self.clone();
        self.list.set_header_func(move |row, _| {
            let at = row.index();
            // A tab not pinned is among the groups (groups.rs).
            if !b.tabs.nth_page(at).is_pinned() {
                return b.group_header(row, at);
            }
            let (folder, was) = (b.folder_at(at), b.folder_at(at - 1));
            let shut = b.shut(&folder);
            // The lines of the folders this row is the first of, down to the outermost folded one.
            let old = prefixes(&was);
            let mut lines: Vec<&str> = prefixes(&folder).into_iter().filter(|p| !old.contains(p) && shut.is_none_or(|s| p.len() <= s.len())).collect();
            // Folded, a folder's first row holds the folder's line in place of its tab, kept aside
            // until the folder opens; the others are filtered out.
            let head = !b.is_front(at) && shut.is_some_and(|s| lines.last() == Some(&s));
            row.set_activatable(!head);
            row.set_selectable(!head);
            show_in_row(row, if head { lines.pop().map(|f| b.folder_line(f)) } else { None });
            // A folder's tabs sit in from its line; a line under the last of them.
            if let Some(line) = row.child().filter(|_| !head) {
                line.set_margin_start(18 * prefixes(&folder).len() as i32);
            }
            let header: Option<gtk::Widget> = match lines.as_slice() {
                [] if folder.is_empty() && !was.is_empty() => Some(gtk::Separator::builder().margin_start(10).margin_end(10).margin_top(4).margin_bottom(4).build().upcast()),
                [] => None,
                [one] => Some(b.folder_line(one)),
                many => {
                    let stack = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
                    many.iter().for_each(|f| stack.append(&b.folder_line(f)));
                    Some(stack.upcast())
                }
            };
            row.set_header(header.as_ref());
        });
        let b = self.clone();
        self.list.set_filter_func(move |row| {
            let at = row.index();
            if let Some(shown) = b.group_shown(at) {
                return shown;
            }
            let folder = b.folder_at(at);
            b.shut(&folder).is_none_or(|s| b.is_front(at) || !within(&b.folder_at(at - 1), s))
        });
        let b = self.clone();
        self.tabs.connect_selected_page_notify(move |_| b.folders_changed());
        let b = self.clone();
        self.tabs.pages().connect_items_changed(move |_, _, _, _| b.folders_changed());
    }

    /// The Mac's PinPreview: resting on a pinned tab not in front shows a card of its page's
    /// picture, title and site. The picture is the one kept when it was last in front
    /// (`keep_picture`), so a tab put to sleep keeps it; none for a private tab or before that.
    pub fn glance(self: &Rc<Self>, row: &gtk::ListBoxRow, page: &adw::TabPage) {
        row.set_has_tooltip(true);
        let (b, page) = (self.clone(), page.clone());
        row.connect_query_tooltip(move |row, _, _, _, tip| {
            // A folded folder's or group's line in the tab's place: not the hidden tab's title.
            if row.child().is_some_and(|c| c.has_css_class("folder-line")) {
                return false;
            }
            let title = page.title();
            if !page.is_pinned() || b.current().as_ref() == Some(&page) || b.in_pair(&page) {
                tip.set_text(Some(&title));
                return true;
            }
            let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
            if let Some(picture) = KEPT.with_borrow(|kept| kept.get(&page).cloned()) {
                let picture = gtk::Picture::builder().paintable(&picture).build();
                card.append(&adw::Clamp::builder().maximum_size(260).tightening_threshold(260).child(&picture).build());
            }
            card.append(&gtk::Label::builder().label(title.as_str()).xalign(0.0).wrap(true).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(34).build());
            let site = crate::address::site(&b.url(&page)).unwrap_or_default();
            let line = if b.view(&page).is_none() { format!("{site} · Asleep") } else { site };
            card.append(&gtk::Label::builder().label(&line).xalign(0.0).css_classes(["caption", "dim-label"]).build());
            tip.set_custom(Some(&card));
            true
        });
    }

    /// The Mac's TabMemory: with Show Tab Memory on Hover, the pointer resting a second on an
    /// awake tab shows its web process's memory in place of its title, until it leaves. The
    /// process is said by the page itself (web_request.c): WebKitGTK doesn't say. The number is
    /// the process's, so the pages sharing it are said too.
    pub fn memory_title(self: &Rc<Self>, row: &gtk::ListBoxRow, page: &adw::TabPage, title: &gtk::Label) {
        let motion = gtk::EventControllerMotion::new();
        let over = Rc::new(Cell::new(false));
        let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let (b, p, label, o, w) = (Rc::downgrade(self), page.clone(), title.downgrade(), over.clone(), waiting.clone());
        motion.connect_enter(move |_, _, _| {
            o.set(true);
            let (b, p, label, o, w2) = (b.clone(), p.clone(), label.clone(), o.clone(), w.clone());
            let id = glib::timeout_add_local_once(Duration::from_secs(1), move || {
                w2.replace(None);
                let Some(b) = b.upgrade().filter(|b| b.settings.borrow().tab_memory && !b.settings.borrow().tabs_icons) else { return };
                let Some(view) = b.view(&p) else { return };
                Browser::web_process(&view, move |said| {
                    let text = said.and_then(|(pid, ns, pages)| {
                        let bytes = footprint(&process_status(pid, ns)?)?;
                        Some(match pages {
                            0 | 1 => memory_text(bytes),
                            n => format!("{}, a process of {n} pages", memory_text(bytes)),
                        })
                    });
                    if let (Some(text), Some(label), true) = (text, label.upgrade(), o.get()) {
                        label.set_label(&text);
                    }
                });
            });
            if let Some(old) = w.replace(Some(id)) {
                old.remove();
            }
        });
        let (p, label) = (page.clone(), title.downgrade());
        motion.connect_leave(move |_| {
            over.set(false);
            if let Some(id) = waiting.take() {
                id.remove();
            }
            if let Some(label) = label.upgrade() {
                label.set_label(&p.title());
            }
        });
        row.add_controller(motion);
    }
    /// The sidebar as icons only, or with titles again (the Mac's SideIcons); the title is the
    /// row's tooltip either way. Each tab is closed from its menu meanwhile.
    /// shortcut: a folder's line keeps its name, cut short; its letter alone when asked.
    pub fn icons_only(&self) {
        let icons = self.settings.borrow().tabs_icons;
        self.split.set_min_sidebar_width(if icons { 64.0 } else { 220.0 });
        self.split.set_max_sidebar_width(if icons { 64.0 } else { 280.0 });
        let mut at = self.list.first_child();
        while let Some(row) = at.and_downcast::<gtk::ListBoxRow>() {
            at = row.next_sibling();
            let line = ASIDE.with_borrow(|aside| aside.get(&row).cloned()).or_else(|| row.child());
            if let Some(line) = line {
                tab_line(&line, icons, self.tabs.nth_page(row.index()).is_pinned());
            }
        }
    }

    /// The pinned tab in front, pictured as it is, for its card once it isn't.
    fn keep_picture(&self) {
        let Some(page) = self.current().filter(adw::TabPage::is_pinned) else { return };
        let Some(view) = self.view(&page).filter(|_| self.tab(&page, |t| !t.private).unwrap_or(false)) else { return };
        view.snapshot(webkit::SnapshotRegion::Visible, webkit::SnapshotOptions::NONE, crate::NO_CANCEL, move |picture| {
            if let Ok(picture) = picture {
                KEPT.with_borrow_mut(|kept| kept.insert(page, picture));
            }
        });
    }

    pub fn forget_picture(&self, page: &adw::TabPage) {
        KEPT.with_borrow_mut(|kept| kept.remove(page));
    }

    /// A right-click on the column where there is no tab (the Mac's ColumnMenu): a new tab, what
    /// is on the clipboard, and the column's own settings. A tab's and a folder's keep their own.
    pub fn column_menu(self: &Rc<Self>) {
        let Some(column) = self.list.ancestor(gtk::ScrolledWindow::static_type()) else { return };
        // The pointer going to the column is the moment before another tab comes to the front.
        let enter = gtk::EventControllerMotion::new();
        let b = self.clone();
        enter.connect_enter(move |_, _, _| b.keep_picture());
        column.add_controller(enter);
        let menu = gio::Menu::new();
        menu.append(Some("New Tab"), Some("win.new-tab"));
        // Where there is no tab to right-click, this is where a closed one is looked for (the Mac's #2293).
        menu.append(Some("Reopen Closed Tab"), Some("win.reopen-tab"));
        menu.append(Some("Paste and Go"), Some("win.paste-go"));
        menu.append(Some("New Live Folder…"), Some("win.live-new"));
        let own = gio::Menu::new();
        own.append(Some("Tabs in the Sidebar"), Some("win.tabs-in-sidebar"));
        own.append(Some("Icons Only"), Some("win.tabs-icons"));
        own.append(Some("Hide Sidebar"), Some("win.fold"));
        menu.append_section(None, &own);
        let popover = gtk::PopoverMenu::builder().menu_model(&menu).has_arrow(false).halign(gtk::Align::Start).build();
        popover.set_parent(&column);
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (list, over) = (self.list.clone(), column.clone());
        click.connect_pressed(move |click, _, x, y| {
            let Some(at) = over.compute_point(&list, &gtk::graphene::Point::new(x as f32, y as f32)) else { return };
            if list.row_at_y(at.y() as i32).is_some() {
                return;
            }
            click.set_state(gtk::EventSequenceState::Claimed);
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.popup();
        });
        column.add_controller(click);
    }

    /// With the tabs across the top, the empty run after them answers a right-click with the
    /// column's menu, less what only the column has.
    pub fn strip_menu(&self) {
        let menu = gio::Menu::new();
        menu.append(Some("New Tab"), Some("win.new-tab"));
        menu.append(Some("Reopen Closed Tab"), Some("win.reopen-tab"));
        menu.append(Some("Paste and Go"), Some("win.paste-go"));
        let own = gio::Menu::new();
        own.append(Some("Tabs in the Sidebar"), Some("win.tabs-in-sidebar"));
        menu.append_section(None, &own);
        let popover = gtk::PopoverMenu::builder().menu_model(&menu).has_arrow(false).halign(gtk::Align::Start).build();
        popover.set_parent(&self.tab_bar);
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let bar = self.tab_bar.clone();
        click.connect_pressed(move |click, _, x, y| {
            // A tab keeps its own menu: only the bar around the tabs (libadwaita's AdwTab is "tab").
            let on_tab = std::iter::successors(bar.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent()).take_while(|w| w != bar.upcast_ref::<gtk::Widget>()).any(|w| w.css_name() == "tab");
            if on_tab {
                return;
            }
            click.set_state(gtk::EventSequenceState::Claimed);
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.popup();
        });
        self.tab_bar.add_controller(click);
    }

    pub fn folders_changed(&self) {
        self.list.invalidate_headers();
        self.list.invalidate_filter();
    }

    /// A folder's line: a click folds it or opens it; a right-click renames or removes it.
    fn folder_line(self: &Rc<Self>, folder: &str) -> gtk::Widget {
        let folded = self.folded(folder);
        let depth = prefixes(folder).len() as i32 - 1;
        let line = gtk::Box::builder().spacing(8).margin_start(10 + 18 * depth).margin_end(10).margin_top(6).margin_bottom(2).build();
        line.append(&gtk::Image::from_icon_name(if folded { "pan-end-symbolic" } else { "pan-down-symbolic" }));
        line.append(&gtk::Image::from_icon_name("folder-symbolic"));
        line.append(&gtk::Label::builder().label(folder.rsplit('/').next().unwrap_or(folder)).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading"]).build());
        // Focus going into a row picks that row's tab: a click on the line keeps it where it is.
        let button = gtk::Button::builder().child(&line).css_classes(["flat", "folder-line"]).focus_on_click(false).build();
        // Folded, the peek says what is in it.
        if !folded {
            button.set_tooltip_text(Some("Fold folder"));
        }
        let (b, name) = (self.clone(), folder.to_string());
        button.connect_clicked(move |_| {
            {
                let mut s = b.settings.borrow_mut();
                if s.folded_folders.contains(&name) {
                    s.folded_folders.retain(|f| *f != name);
                } else {
                    s.folded_folders.push(name.clone());
                }
            }
            b.save_settings();
            // Once the click is over: the row it was on is a tab again after, and the list
            // would take the rest of this click as picking it.
            let b = b.clone();
            glib::idle_add_local_once(move || b.folders_changed());
        });
        let menu = gio::Menu::new();
        for (label, action) in [("Rename Folder…", "win.rename-folder"), ("Remove Folder", "win.remove-folder")] {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&folder.to_variant()));
            menu.append_item(&item);
        }
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let b2 = button.clone();
        click.connect_pressed(move |gesture, _, x, y| {
            // Not the tab menu of the row the line sits in when folded.
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let popover = gtk::PopoverMenu::from_model(Some(&menu));
            popover.set_parent(&b2);
            popover.set_has_arrow(false);
            popover.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
            popover.connect_closed(|p| {
                let p = p.clone();
                glib::idle_add_local_once(move || p.unparent());
            });
            popover.popup();
        });
        button.add_controller(click);
        // A tab dragged from the column onto the line goes into the folder.
        let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).build();
        target.set_types(&[glib::Type::STRING]);
        target.connect_accept(|_, _| crate::split::dragging());
        let (b, name) = (self.clone(), folder.to_string());
        target.connect_drop(move |_, _, _, _| {
            let Some(at) = crate::split::take_dragged() else { return false };
            let (b, name, page) = (b.clone(), name.clone(), b.tabs.nth_page(at as i32));
            // The line is made again as the folder changes: after the drop is over.
            glib::idle_add_local_once(move || b.put_in_folder(&page, &name));
            true
        });
        button.add_controller(target);
        if folded {
            let name = folder.to_string();
            self.peek_on_hover(&button, move |b| b.folder_pages(&name));
        }
        button.upcast()
    }

    /// A folder's pinned tabs, the one looked at last first.
    fn folder_pages(&self, folder: &str) -> Vec<adw::TabPage> {
        let mut pages: Vec<(u64, adw::TabPage)> = self.pages().into_iter().filter(|p| p.is_pinned()).filter_map(|p| self.tab(&p, |t| within(&t.folder, folder).then_some(t.seen)).flatten().map(|seen| (seen, p))).collect();
        pages.sort_by_key(|(seen, _)| std::cmp::Reverse(*seen));
        pages.into_iter().map(|(_, p)| p).collect()
    }

    /// The pointer resting on a folded folder's line (or a folded group's heading, groups.rs)
    /// shows its tabs beside it, `pages` as they are then (the Mac's FolderPeek); a click goes to
    /// one, the folder staying folded. It never takes the keys from the page, and goes once the
    /// pointer has been off the line and the list a moment.
    pub fn peek_on_hover(self: &Rc<Self>, line: &gtk::Button, pages: impl Fn(&Browser) -> Vec<adw::TabPage> + 'static) {
        let motion = gtk::EventControllerMotion::new();
        let (b, anchor, pages) = (self.clone(), line.clone(), Rc::new(pages));
        motion.connect_enter(move |motion, _, _| {
            let (b, anchor, motion, pages) = (b.clone(), anchor.clone(), motion.clone(), pages.clone());
            glib::timeout_add_local_once(Duration::from_millis(500), move || {
                if motion.contains_pointer() {
                    b.list_peek(&anchor, &motion, pages(&b));
                }
            });
        });
        line.add_controller(motion);
    }

    /// The peek's list beside `anchor`, unless one or its menu is open there already.
    pub fn list_peek(self: &Rc<Self>, anchor: &gtk::Button, on_line: &gtk::EventControllerMotion, pages: Vec<adw::TabPage>) {
        let open = std::iter::successors(anchor.first_child(), |c| c.next_sibling()).any(|c| c.is::<gtk::Popover>());
        if pages.is_empty() || open {
            return;
        }
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        let popover = gtk::Popover::builder().child(&list).autohide(false).has_arrow(false).position(gtk::PositionType::Right).build();
        for page in pages {
            let row = gtk::Box::builder().spacing(8).build();
            let icon = page.icon().map(|i| gtk::Image::from_gicon(&i)).unwrap_or_else(|| gtk::Image::from_icon_name("web-browser-symbolic"));
            row.append(&icon);
            row.append(&gtk::Label::builder().label(page.title()).xalign(0.0).max_width_chars(32).ellipsize(gtk::pango::EllipsizeMode::End).build());
            let button = gtk::Button::builder().child(&row).css_classes(["flat"]).focus_on_click(false).build();
            let (b, p, pop) = (self.clone(), page.clone(), popover.clone());
            button.connect_clicked(move |_| {
                pop.popdown();
                b.tabs.set_selected_page(&p);
            });
            list.append(&button);
        }
        popover.set_parent(anchor);
        let on_list = gtk::EventControllerMotion::new();
        popover.add_controller(on_list.clone());
        let away = {
            let (pop, on_line, on_list) = (popover.downgrade(), on_line.downgrade(), on_list.downgrade());
            move || {
                let (pop, on_line, on_list) = (pop.clone(), on_line.clone(), on_list.clone());
                glib::timeout_add_local_once(Duration::from_millis(300), move || {
                    let (Some(pop), Some(on_line), Some(on_list)) = (pop.upgrade(), on_line.upgrade(), on_list.upgrade()) else { return };
                    if !on_line.contains_pointer() && !on_list.contains_pointer() {
                        pop.popdown();
                    }
                });
            }
        };
        let left = away.clone();
        on_list.connect_leave(move |_| left());
        let left = on_line.connect_leave(move |_| away());
        let on_line = on_line.clone();
        let left = RefCell::new(Some(left));
        popover.connect_closed(move |p| {
            if let Some(id) = left.take() {
                on_line.disconnect(id);
            }
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    }

    /// Puts a tab in a folder, pinned, beside the folder's other tabs (or, a new folder, those of
    /// the folder it is in); empty takes it out.
    pub fn put_in_folder(self: &Rc<Self>, page: &adw::TabPage, folder: &str) {
        let folder = tidy(folder);
        if !folder.is_empty() && !page.is_pinned() {
            self.tabs.set_page_pinned(page, true);
        }
        self.tab(page, |t| t.folder.clone_from(&folder));
        let last = prefixes(&folder).into_iter().rev().find_map(|f| {
            self.pages().iter().filter(|p| *p != page && p.is_pinned() && self.tab(p, |t| within(&t.folder, f)).unwrap_or(false)).map(|p| self.tabs.page_position(p)).max()
        });
        if let (false, Some(last)) = (folder.is_empty(), last) {
            let at = self.tabs.page_position(page);
            self.tabs.reorder_page(page, if at < last { last } else { last + 1 });
        }
        self.folders_changed();
        self.save_soon();
    }

    /// The tab a menu was opened on, into a folder named in a dialog (an existing one's name puts it there).
    pub fn ask_folder(self: &Rc<Self>, page: adw::TabPage) {
        let now = self.tab(&page, |t| t.folder.clone()).filter(|_| page.is_pinned()).unwrap_or_default();
        let mut names: Vec<String> = self.pages().iter().filter(|p| p.is_pinned()).filter_map(|p| self.tab(p, |t| t.folder.clone())).filter(|f| !f.is_empty()).collect();
        names.sort();
        names.dedup();
        let body = format!("{}A folder in a folder is named Work/Docs. Leave it empty to take the tab out of folders.", if names.is_empty() { "The tab is pinned, in a folder of that name. ".to_string() } else { format!("Folders: {}. ", names.join(", ")) });
        let entry = gtk::Entry::builder().text(&now).activates_default(true).build();
        let dialog = adw::AlertDialog::builder().heading("Move to Folder").body(body).extra_child(&entry).focus_widget(&entry).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", "Move")]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("ok"), move |_, _| b.put_in_folder(&page, &entry.text()));
        dialog.present(Some(&self.window));
    }

    pub fn rename_folder(self: &Rc<Self>, old: String) {
        let entry = gtk::Entry::builder().text(&old).activates_default(true).build();
        let dialog = adw::AlertDialog::builder().heading("Rename Folder").extra_child(&entry).focus_widget(&entry).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", "Rename")]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("ok"), move |_, _| {
            let new = tidy(&entry.text());
            if !new.is_empty() {
                b.refolder(&old, &new);
            }
        });
        dialog.present(Some(&self.window));
    }

    /// Folder `old`, with the folders in it, becomes `new`; its parent's path removes it, what it
    /// held going up into its parent, still pinned (the Mac's Delete Folder).
    pub fn refolder(&self, old: &str, new: &str) {
        for page in self.pages() {
            self.tab(&page, |t| {
                if let Some(path) = moved(&t.folder, old, new) {
                    t.folder = path;
                }
            });
        }
        {
            let mut s = self.settings.borrow_mut();
            let gone = new == parent(old);
            let mut folded: Vec<String> = s.folded_folders.iter().filter(|f| !(gone && *f == old)).map(|f| moved(f, old, new).unwrap_or_else(|| f.clone())).collect();
            folded.sort();
            folded.dedup();
            s.folded_folders = folded;
        }
        self.save_settings();
        self.folders_changed();
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_from_status() {
        let status = "Name:\tWebKitWebProces\nVmRSS:\t  250000 kB\nRssAnon:\t  180000 kB\nRssFile:\t   70000 kB\nVmSwap:\t    7392 kB\n";
        assert_eq!(footprint(status), Some((180000 + 7392) * 1024));
        assert_eq!(footprint("RssAnon:\t 2048 kB\n"), Some(2048 * 1024));
        assert_eq!(footprint("VmRSS:\t 1 kB\n"), None);
        assert_eq!(inner_pid("Name:\tWebKitWebProces\nNSpid:\t294563\t3\n"), Some(3));
        assert_eq!(inner_pid("NSpid:\t812\n"), Some(812));
        assert_eq!(inner_pid("Pid:\t812\n"), None);
        assert_eq!(memory_text(183 * 1048576 + 1000), "183 MB");
        assert_eq!(memory_text(1288490188), "1.2 GB");
    }
}