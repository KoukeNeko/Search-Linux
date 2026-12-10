//! Tab groups (the Mac's TabGroup and TabGroups): a named run of ordinary tabs in a space's row,
//! drawn in the sidebar under a quiet heading in the group's colour, folded and opened by a click
//! on it. Each tab names its group, kept with it in session.json, and the groups are kept with the
//! row they are in, the session's or a space's. The row is always pins, each group's tabs in the
//! groups' order, then the tabs in none (`arranged`). A group goes with its last tab.

use crate::{folders, spaces, store, Browser};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};
use webkit::prelude::*;

thread_local! {
    /// Search is putting the row in order itself: what moves isn't a tab dragged.
    static ARRANGING: Cell<bool> = const { Cell::new(false) };
    /// A look at the groups is due once what is changing now is over.
    static DUE: Cell<bool> = const { Cell::new(false) };
    /// Groups that went with their last tab, and where they were among the others, kept while
    /// Reopen Closed Tab can bring a tab of theirs back (the Mac's closedGroups).
    static GONE: RefCell<HashMap<String, (store::Group, usize)>> = RefCell::default();
    /// Groups gone by Close Group, to come back whole at one Reopen Closed Tab: how many of
    /// their tabs went, and where among them the tab in front was (it went last).
    static WHOLE: RefCell<HashMap<String, (usize, Option<usize>)>> = RefCell::default();
    /// Each group's heading as last drawn, for the actions that act on it.
    static HEADINGS: RefCell<HashMap<String, glib::WeakRef<gtk::Button>>> = RefCell::default();
    /// The group whose heading is being dragged, to be let go on another's.
    static CARRIED: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Group `id` put at `to` among the others (the Mac's moveTabGroup); false if nothing moves.
pub fn reorder(groups: &mut Vec<store::Group>, id: &str, to: usize) -> bool {
    let Some(from) = groups.iter().position(|g| g.id == id) else { return false };
    if to >= groups.len() || from == to {
        return false;
    }
    let group = groups.remove(from);
    groups.insert(to, group);
    true
}

/// How many of the last closed tabs, whose groups are `groups` oldest first, came from closing
/// group `id` at once: those at the end in it, `most` at most.
pub fn together(groups: &[&str], id: &str, most: usize) -> usize {
    groups.iter().rev().take_while(|g| **g == id).count().min(most)
}

/// The order `n` tabs closed together go back in, as indices into their closing order: that
/// order, but for the tab in front, closed last, which goes back to `front` among them.
pub fn row_order(n: usize, front: Option<usize>) -> Vec<usize> {
    match front.filter(|f| *f < n) {
        Some(f) => (0..f).chain(std::iter::once(n - 1)).chain(f..n - 1).collect(),
        None => (0..n).collect(),
    }
}

/// A peek's order: the tab in front first, then the one looked at last (FolderPeek's groupPeek).
pub fn looked_first(tabs: &[(u64, bool)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..tabs.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(tabs[i].1), std::cmp::Reverse(tabs[i].0)));
    order
}

/// The number an extension knows a group by, as Chrome numbers its groups: taken from its id, as
/// the Mac's TabGroup.number takes it from the UUID's first four bytes, so it stays the same
/// across launches with nothing to keep.
pub fn number(id: &str) -> i64 {
    let hex: String = id.chars().filter(char::is_ascii_hexdigit).take(8).collect();
    let n = u32::from_str_radix(&hex, 16).unwrap_or(0) & 0x7FFF_FFFF;
    if n == 0 { 1 } else { i64::from(n) }
}

/// A group as chrome.tabGroups describes it. Its colour is grey, Chrome's first, whatever Search
/// washes it with, as the Mac says it; its window is the one extensions see, as its tabs' is.
pub fn chrome(group: &store::Group) -> Value {
    json!({"id": number(&group.id), "title": group.name, "collapsed": group.collapsed, "color": "grey", "windowId": 1, "shared": false})
}

/// Whether a group, as Chrome describes it, answers tabGroups.query's `spec`.
pub fn answers(group: &Value, spec: &Value) -> bool {
    ["title", "collapsed", "color"].iter().all(|k| spec[k].is_null() || spec[k] == group[k])
}

/// The row in the order it is shown (the Mac's arrangeGroupedTabs), as the places each tab goes
/// to: the pins, each group's tabs in the groups' order, then the tabs in none, each keeping its
/// order. `rows` is each tab's (pinned, group); a group not among `groups` is none.
pub fn arranged(rows: &[(bool, &str)], groups: &[store::Group]) -> Vec<usize> {
    let loose = |g: &str| !groups.iter().any(|x| x.id == g);
    let pins = (0..rows.len()).filter(|&i| rows[i].0);
    let grouped = groups.iter().flat_map(|g| (0..rows.len()).filter(move |&i| !rows[i].0 && rows[i].1 == g.id));
    let rest = (0..rows.len()).filter(|&i| !rows[i].0 && loose(rows[i].1));
    pins.chain(grouped).chain(rest).collect()
}

/// The group a tab dragged along the row lands in, between tabs of groups `before` and `after`:
/// the group both are in, its own still beside one of its own, none otherwise.
pub fn landed<'a>(before: &'a str, after: &'a str, own: &'a str) -> &'a str {
    if !before.is_empty() && before == after {
        before
    } else if !own.is_empty() && (before == own || after == own) {
        own
    } else {
        ""
    }
}

/// A new group's name, as the Mac names one: "Group 3" with two before it.
pub fn new_name(groups: &[store::Group]) -> String {
    format!("Group {}", groups.len() + 1)
}

/// A group's colour behind its heading and tabs, at the strength a space's washes the column.
/// shortcut: worked out as the row is drawn; switching light and dark later redoes it at the next change.
fn wash(widget: &impl IsA<gtk::Widget>, colour: usize) {
    let widget = widget.upcast_ref::<gtk::Widget>();
    thread_local!(static STYLED: Cell<bool> = const { Cell::new(false) });
    if !STYLED.replace(true) {
        let mut css = String::new();
        for (i, (_, (r, g, b))) in spaces::COLOURS.iter().enumerate().skip(1) {
            for (suffix, a) in [("", 0.07), ("-dark", 0.11)] {
                css += &format!(".group-wash-{i}{suffix} {{ background-image: image(rgba({r},{g},{b},{a})); }}\n");
            }
        }
        let provider = gtk::CssProvider::new();
        provider.load_from_string(&css);
        gtk::style_context_add_provider_for_display(&widget.display(), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    for class in widget.css_classes() {
        if class.starts_with("group-wash-") {
            widget.remove_css_class(&class);
        }
    }
    if (1..spaces::COLOURS.len()).contains(&colour) {
        let dark = if adw::StyleManager::default().is_dark() { "-dark" } else { "" };
        widget.add_css_class(&format!("group-wash-{colour}{dark}"));
    }
}

impl Browser {
    fn page_at(&self, at: i32) -> Option<adw::TabPage> {
        u32::try_from(at).ok().and_then(|i| self.tabs.pages().item(i)).and_downcast()
    }

    /// The group a tab is shown in: none for a pin, or for a group the row doesn't have.
    pub fn group_of(&self, page: &adw::TabPage) -> Option<String> {
        let id = self.tab(page, |t| t.group.clone()).filter(|g| !g.is_empty() && !page.is_pinned())?;
        self.groups.borrow().iter().any(|g| g.id == id).then_some(id)
    }

    fn group_at(&self, at: i32) -> String {
        self.page_at(at).and_then(|p| self.group_of(&p)).unwrap_or_default()
    }

    fn group(&self, id: &str) -> Option<store::Group> {
        self.groups.borrow().iter().find(|g| g.id == id).cloned()
    }

    /// The group an action names, or with none the tab in front's.
    fn group_named(&self, target: &str) -> Option<String> {
        match target {
            "" => self.current().and_then(|p| self.group_of(&p)),
            id => self.group(id).map(|g| g.id),
        }
    }

    /// A tab's row in the sidebar, not a pinned one's: its group's heading above the first of the
    /// group's tabs, set in from it on the group's colour; folded, the first row holds the heading
    /// in place of its tab unless that tab is in front (as a folded folder's line does).
    pub fn group_header(self: &Rc<Self>, row: &gtk::ListBoxRow, at: i32) {
        let id = self.group_at(at);
        let group = self.group(&id);
        let first = group.is_some() && id != self.group_at(at - 1);
        let head = first && group.as_ref().is_some_and(|g| g.collapsed) && !self.is_front(at);
        row.set_activatable(!head);
        row.set_selectable(!head);
        folders::show_in_row(row, group.as_ref().filter(|_| head).map(|g| self.group_line(g)));
        if let Some(line) = row.child().filter(|_| !head) {
            line.set_margin_start(if group.is_some() { 14 } else { 0 });
        }
        wash(row, group.as_ref().map_or(0, |g| g.colour));
        let after_run = !self.group_at(at - 1).is_empty() || !self.folder_at(at - 1).is_empty();
        let header = match &group {
            Some(g) if first && !head => {
                // Above the rows, as wide as they are drawn.
                let line = self.group_line(g);
                line.set_margin_start(6);
                line.set_margin_end(6);
                Some(line)
            }
            None if after_run => Some(gtk::Separator::builder().margin_start(10).margin_end(10).margin_top(4).margin_bottom(4).build().upcast()),
            _ => None,
        };
        row.set_header(header.as_ref());
    }

    /// Whether a row not pinned is shown: in a folded group, only its first (the heading) and
    /// the tab in front. None for a pinned row, which folders.rs answers for.
    pub fn group_shown(&self, at: i32) -> Option<bool> {
        if self.page_at(at)?.is_pinned() {
            return None;
        }
        let id = self.group_at(at);
        let folded = self.group(&id).is_some_and(|g| g.collapsed);
        Some(!folded || self.is_front(at) || self.group_at(at - 1) != id)
    }

    /// A group's heading: its name, quiet, and its fold mark; a click folds or opens it, a
    /// right-click has the group's menu, and a tab dragged from the column onto it joins it.
    fn group_line(self: &Rc<Self>, group: &store::Group) -> gtk::Widget {
        let line = gtk::Box::builder().spacing(8).margin_start(10).margin_end(10).build();
        line.append(&gtk::Label::builder().label(&group.name).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label"]).build());
        line.append(&gtk::Image::builder().icon_name(if group.collapsed { "pan-end-symbolic" } else { "pan-down-symbolic" }).css_classes(["dim-label"]).build());
        // "folder-line": a row showing it in its tab's place keeps the tab aside (folders.rs).
        let button = gtk::Button::builder().child(&line).css_classes(["flat", "folder-line", "group-line"]).focus_on_click(false).margin_top(4).build();
        // Folded, the peek says what is in it.
        if !group.collapsed {
            button.set_tooltip_text(Some("Fold group"));
        } else {
            let id = group.id.clone();
            self.peek_on_hover(&button, move |b| b.group_peek(&id));
        }
        HEADINGS.with_borrow_mut(|h| h.insert(group.id.clone(), button.downgrade()));
        wash(&button, group.colour);
        let (b, id) = (self.clone(), group.id.clone());
        button.connect_clicked(move |_| {
            // Once the click is over: the row it was on is a tab again after.
            let (b, id) = (b.clone(), id.clone());
            glib::idle_add_local_once(move || b.toggle_group(&id));
        });
        let menu = gio::Menu::new();
        let item = |menu: &gio::Menu, label: &str, action: &str, target: &str| {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&target.to_variant()));
            menu.append_item(&item);
        };
        // First, as Chrome has it: a tab at the group's end, in front.
        item(&menu, "New Tab in Group", "win.group-new-tab", &group.id);
        let own = gio::Menu::new();
        item(&own, "Rename Group…", "win.group-rename", &group.id);
        item(&own, if group.collapsed { "Expand Group" } else { "Collapse Group" }, "win.group-toggle", &group.id);
        let colours = gio::Menu::new();
        for (i, (name, _)) in spaces::COLOURS.iter().enumerate() {
            item(&colours, name, "win.group-colour", &format!("{} {i}", group.id));
        }
        own.append_submenu(Some("Colour"), &colours);
        // The whole group into another space, still a group there; only the first window's
        // tabs are a space's.
        let spaces = self.spaces.borrow();
        if self.first && spaces.list.len() > 1 {
            let to = gio::Menu::new();
            for (i, space) in spaces.list.iter().enumerate().filter(|(i, _)| *i != spaces.current) {
                item(&to, &space.name, "win.group-space", &format!("{} {i}", group.id));
            }
            own.append_submenu(Some("Move Group to Space"), &to);
        }
        drop(spaces);
        menu.append_section(None, &own);
        let end = gio::Menu::new();
        item(&end, "Ungroup Tabs", "win.group-ungroup", &group.id);
        item(&end, "Close Group", "win.group-close", &group.id);
        menu.append_section(None, &end);
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let b2 = button.clone();
        click.connect_pressed(move |gesture, _, x, y| {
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
        // Picked up, the heading carries its group to another's place (the Mac's search-group: drag).
        let drag = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
        let id = group.id.clone();
        drag.connect_prepare(move |_, _, _| {
            CARRIED.replace(Some(id.clone()));
            Some(gdk::ContentProvider::for_value(&format!("search-group:{id}").to_value()))
        });
        let b2 = button.clone();
        drag.connect_drag_begin(move |drag, _| drag.set_icon(Some(&gtk::WidgetPaintable::new(Some(&b2))), 0, 0));
        drag.connect_drag_end(|_, _, _| drop(CARRIED.take()));
        button.add_controller(drag);
        let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).build();
        target.set_types(&[glib::Type::STRING]);
        target.connect_accept(|_, _| crate::split::dragging() || CARRIED.with_borrow(Option::is_some));
        let (b, id) = (self.clone(), group.id.clone());
        target.connect_drop(move |_, _, _, _| {
            if let Some(carried) = CARRIED.take() {
                let to = b.groups.borrow().iter().position(|g| g.id == id);
                let b = b.clone();
                glib::idle_add_local_once(move || to.into_iter().for_each(|to| b.move_group(&carried, to)));
                return true;
            }
            let Some(at) = crate::split::take_dragged() else { return false };
            let (b, id, page) = (b.clone(), id.clone(), b.tabs.nth_page(at as i32));
            glib::idle_add_local_once(move || b.join(&page, &id, None));
            true
        });
        button.add_controller(target);
        button.upcast()
    }

    /// A folded group's tabs as its peek lists them: the one in front, then the one looked at last.
    fn group_peek(&self, id: &str) -> Vec<adw::TabPage> {
        if !self.group(id).is_some_and(|g| g.collapsed) {
            return Vec::new();
        }
        let front = self.current();
        let members: Vec<_> = self.pages().into_iter().filter(|p| self.group_of(p).as_deref() == Some(id)).collect();
        let looked: Vec<(u64, bool)> = members.iter().map(|p| (self.tab(p, |t| t.seen).unwrap_or(0), front.as_ref() == Some(p))).collect();
        looked_first(&looked).into_iter().map(|i| members[i].clone()).collect()
    }

    /// The peek of group `id` at its heading, as the pointer resting there opens it.
    pub fn show_group_peek(self: &Rc<Self>, id: &str) {
        let Some(heading) = HEADINGS.with_borrow(|h| h.get(id).and_then(glib::WeakRef::upgrade)) else { return };
        let controllers = heading.observe_controllers();
        let Some(motion) = (0..controllers.n_items()).find_map(|i| controllers.item(i).and_downcast::<gtk::EventControllerMotion>()) else { return };
        self.list_peek(&heading, &motion, self.group_peek(id));
    }

    /// Group `id` put at `to` among the groups, its tabs with it in the row.
    pub fn move_group(self: &Rc<Self>, id: &str, to: usize) {
        if reorder(&mut self.groups.borrow_mut(), id, to) {
            self.groups_changed();
        }
    }

    /// Move Group to Space (the Mac's move(group:toSpace:)): every tab of the group, in its order,
    /// into space `to`'s row, where it is the same group after that space's own, loading there in
    /// that space's session when it is opened. The tab in front going with it, the one after the
    /// group comes to the front, or else the one before. Every tab goes, one not loaded yet and a
    /// new one with no page too. A page with form entries typed and not sent asks first, once for
    /// the group, as the Mac's does: its page is opened again there.
    pub fn move_group_to_space(self: &Rc<Self>, id: &str, to: usize) {
        let (now, count) = (self.spaces.borrow().current, self.spaces.borrow().list.len());
        if self.group(id).is_none() || !self.first || to == now || to >= count {
            return;
        }
        let members: Vec<_> = self.pages().into_iter().filter(|p| self.group_of(p).as_deref() == Some(id)).collect();
        // A frame inside a page says itself whether it holds any (drafts.js); the top is asked.
        let framed = members.iter().any(|p| self.tab(p, |t| !t.draft_frames.is_empty()) == Some(true));
        let views: Vec<webkit::WebView> = members.iter().filter_map(|p| self.view(p)).collect();
        let (b, id, name) = (self.clone(), id.to_string(), self.spaces.borrow().list[to].name.clone());
        self.drafts(views, move |unsaved| {
            if !unsaved && !framed {
                return b.finish_group_move(&id, to);
            }
            let dialog = adw::AlertDialog::builder()
                .heading("Move Group?")
                .body(format!("A page in this group has unsaved form entries. The group will reopen in “{name}” with that Space’s sign-ins, so the entries may be lost."))
                .close_response("cancel")
                .default_response("move")
                .build();
            dialog.add_responses(&[("cancel", "Cancel"), ("move", "Move")]);
            let (b2, id) = (b.clone(), id.clone());
            dialog.connect_response(Some("move"), move |_, _| b2.finish_group_move(&id, to));
            dialog.present(Some(&b.window));
        });
    }

    /// Whether any of `views` holds form entries typed and not sent (drafts.js, the Mac's
    /// PageDrafts), told to `done` once all have answered: the top frames'; the others tell themselves.
    pub(crate) fn drafts(&self, views: Vec<webkit::WebView>, done: impl FnOnce(bool) + 'static) {
        // What to do, how many are still to answer, and whether one said yes.
        type Asking = (RefCell<Option<Box<dyn FnOnce(bool)>>>, Cell<usize>, Cell<bool>);
        fn answered(a: &Asking) {
            if a.1.get() == 0 {
                if let Some(done) = a.0.take() {
                    done(a.2.get());
                }
            }
        }
        let asking: Rc<Asking> = Rc::new((RefCell::new(Some(Box::new(done))), Cell::new(views.len()), Cell::new(false)));
        answered(&asking);
        for view in views {
            let a = asking.clone();
            view.evaluate_javascript("!!globalThis.__searchDrafts?.()", Some(crate::WORLD), None, crate::NO_CANCEL, move |answer| {
                a.2.set(a.2.get() || answer.is_ok_and(|v| v.to_boolean()));
                a.1.set(a.1.get() - 1);
                answered(&a);
            });
        }
    }

    /// Move Group to Space, once nothing is asked or the move is agreed to.
    fn finish_group_move(self: &Rc<Self>, id: &str, to: usize) {
        let Some(group) = self.group(id).filter(|_| to != self.spaces.borrow().current && to < self.spaces.borrow().list.len()) else { return };
        let members: Vec<_> = self.pages().into_iter().filter(|p| self.group_of(p).as_deref() == Some(id)).collect();
        // Each as session.json keeps a tab, the one with no page yet as well, to open there as a new tab.
        let entries: Vec<store::Entry> = members
            .iter()
            .map(|p| store::Entry { url: self.url(p), title: p.title().into(), touched: self.tab(p, |t| t.seen).unwrap_or_default(), group: id.to_string(), ..Default::default() })
            .collect();
        if let Some(front) = self.current().filter(|f| members.contains(f)) {
            let at = self.tabs.page_position(&front);
            let stay: Vec<_> = self.pages().into_iter().filter(|p| !members.contains(p)).collect();
            let next = stay.iter().find(|p| self.tabs.page_position(p) > at).or_else(|| stay.last()).cloned();
            match next {
                Some(next) => self.tabs.set_selected_page(&next),
                None => drop(self.new_tab("", false)),
            }
        }
        let name = {
            let mut spaces = self.spaces.borrow_mut();
            let space = &mut spaces.list[to];
            if !space.groups.iter().any(|g| g.id == id) {
                space.groups.push(group.clone());
            }
            space.tabs.extend(entries);
            space.name.clone()
        };
        // Taken away, not closed: they are not in Reopen Closed Tab.
        self.restoring.set(true);
        for page in &members {
            self.tabs.close_page(page);
        }
        self.restoring.set(false);
        self.groups_changed();
        self.spaces_changed();
        self.save();
        self.toast(&format!("Moved {} to {name}", group.name));
    }

    /// A row of the column takes a tab dragged onto it: in front of it, in its group or in none,
    /// as the Mac's column takes a tab let go among a group's or among the loose tabs.
    pub fn drop_on_row(self: &Rc<Self>, row: &gtk::ListBoxRow) {
        let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).build();
        target.set_types(&[glib::Type::STRING]);
        target.connect_accept(|_, _| crate::split::dragging());
        let (b, r) = (self.clone(), row.downgrade());
        target.connect_drop(move |_, _, _, _| {
            let Some(onto) = r.upgrade().and_then(|r| b.page_at(r.index())) else { return false };
            let Some(page) = crate::split::take_dragged().map(|at| b.tabs.nth_page(at as i32)) else { return false };
            if page == onto || page.is_pinned() || onto.is_pinned() {
                return false;
            }
            let (b, group) = (b.clone(), b.group_of(&onto).unwrap_or_default());
            glib::idle_add_local_once(move || b.join(&page, &group, Some(&onto)));
            true
        });
        row.add_controller(target);
    }

    /// Puts a tab in group `id` ("" none), in front of `before` or at the group's end, and opens
    /// the group. Pins and private tabs are never in one.
    pub fn join(self: &Rc<Self>, page: &adw::TabPage, id: &str, before: Option<&adw::TabPage>) {
        if page.is_pinned() || self.tab(page, |t| t.private).unwrap_or(true) || (!id.is_empty() && self.group(id).is_none()) {
            return;
        }
        let last = self.pages().iter().filter(|p| *p != page && self.group_of(p).as_deref() == Some(id)).map(|p| self.tabs.page_position(p)).max();
        self.tab(page, |t| t.group = id.to_string());
        if let Some(g) = self.groups.borrow_mut().iter_mut().find(|g| g.id == id) {
            g.collapsed = false;
        }
        let at = self.tabs.page_position(page);
        let to = match (before.map(|p| self.tabs.page_position(p)), last) {
            (Some(b), _) => Some(if at < b { b - 1 } else { b }),
            (None, Some(last)) if !id.is_empty() => Some(if at < last { last } else { last + 1 }),
            _ => None,
        };
        if let Some(to) = to.filter(|to| *to != at) {
            ARRANGING.set(true);
            self.tabs.reorder_page(page, to);
            ARRANGING.set(false);
        }
        self.groups_changed();
    }

    /// A new group holding `pages`, named as the Mac names one, last among the groups; asked
    /// for its name after, as the Mac's heading takes it typed. None if none of them can be in one.
    pub fn new_group(self: &Rc<Self>, pages: &[adw::TabPage], ask: bool) -> Option<String> {
        let pages: Vec<_> = pages.iter().filter(|p| !p.is_pinned() && self.tab(p, |t| !t.private).unwrap_or(false)).collect();
        if pages.is_empty() {
            return None;
        }
        let id = glib::uuid_string_random().to_string();
        let name = new_name(&self.groups.borrow());
        self.groups.borrow_mut().push(store::Group { id: id.clone(), name, collapsed: false, colour: 0 });
        for page in pages {
            self.join(page, &id, None);
        }
        if ask {
            self.ask_group_name(&id);
        }
        Some(id)
    }

    pub fn rename_group(&self, id: &str, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Some(g) = self.groups.borrow_mut().iter_mut().find(|g| g.id == id) {
            g.name = name.to_string();
        }
    }

    pub fn ask_group_name(self: &Rc<Self>, id: &str) {
        let Some(group) = self.group(id) else { return };
        let entry = gtk::Entry::builder().text(&group.name).activates_default(true).build();
        let dialog = adw::AlertDialog::builder().heading("Rename Group").extra_child(&entry).focus_widget(&entry).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", "Rename")]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let (b, id) = (self.clone(), group.id);
        dialog.connect_response(Some("ok"), move |_, _| {
            b.rename_group(&id, &entry.text());
            b.groups_changed();
        });
        dialog.present(Some(&self.window));
    }

    pub fn toggle_group(self: &Rc<Self>, id: &str) {
        if let Some(g) = self.groups.borrow_mut().iter_mut().find(|g| g.id == id) {
            g.collapsed = !g.collapsed;
        }
        self.groups_changed();
    }

    /// Fold All Groups and Unfold All Groups (the Mac's View menu).
    pub fn fold_all_groups(self: &Rc<Self>, fold: bool) {
        self.groups.borrow_mut().iter_mut().for_each(|g| g.collapsed = fold);
        self.groups_changed();
    }

    /// Ungroup Tabs: the tabs stay, in none.
    pub fn ungroup(self: &Rc<Self>, id: &str) {
        for page in self.pages() {
            self.tab(&page, |t| {
                if t.group == id {
                    t.group.clear();
                }
            });
        }
        self.groups.borrow_mut().retain(|g| g.id != id);
        self.groups_changed();
    }

    /// Close Group: every tab in it, the one on screen last, so no neighbour wakes only to be
    /// closed. One Reopen Closed Tab brings the group back whole, as on the Mac.
    pub fn close_group(&self, id: &str) {
        let front = self.tabs.selected_page();
        let mut going: Vec<_> = self.pages().into_iter().filter(|p| self.group_of(p).as_deref() == Some(id)).collect();
        // Only the tabs Reopen Closed Tab can bring back count: those with a page.
        let kept: Vec<_> = going.iter().filter(|p| self.tab(p, |t| !t.url.is_empty()).unwrap_or(false)).collect();
        let front_at = kept.iter().position(|p| Some(*p) == front.as_ref());
        WHOLE.with_borrow_mut(|w| w.insert(id.to_string(), (kept.len(), front_at)));
        going.sort_by_key(|p| Some(p) == front.as_ref());
        for page in going {
            self.close(&page);
        }
    }

    /// Reopen Closed Tab: the tab closed last, in its group again; a group gone by Close Group
    /// comes back whole, its tabs in their order and the one that was in front in front.
    /// Tabs closed together by Close Other Tabs or Close Tabs Below come back together, behind
    /// the tab in front, as they were closed from it (the Mac's reopen(batch:)). Each with its name,
    /// mute and own history.
    pub fn reopen_closed(self: &Rc<Self>) {
        let batch = {
            let mut closed = self.closed.borrow_mut();
            let Some(last) = closed.last() else { return };
            let behind = last.batch != 0;
            let (n, front) = if behind {
                (closed.iter().rev().take_while(|e| e.batch == last.batch).count(), None)
            } else {
                let whole = WHOLE.with_borrow_mut(|w| w.remove(&last.group)).filter(|_| !last.group.is_empty());
                (whole.map_or(1, |(most, _)| together(&closed.iter().map(|e| e.group.as_str()).collect::<Vec<_>>(), &last.group, most).max(1)), whole.and_then(|(_, front)| front))
            };
            let from = closed.len() - n;
            (closed.split_off(from), behind, front)
        };
        let (batch, behind, front) = batch;
        let mut shown = None;
        for i in row_order(batch.len(), front) {
            let entry = &batch[i];
            let page = self.add_page(&entry.url, Some(&entry.title), false, None);
            self.tab(&page, |t| (t.named, t.muted, t.kept) = (entry.named, entry.muted, entry.state.clone()));
            self.group_returning(&page, &entry.group);
            if i == batch.len() - 1 {
                shown = Some(page);
            }
        }
        if let Some(page) = shown.filter(|_| !behind) {
            self.tabs.set_selected_page(&page);
        }
        self.save_soon();
    }

    /// New Tab in Group: a new tab at the group's end, in front.
    pub fn new_tab_in_group(self: &Rc<Self>, id: &str) {
        if self.group(id).is_some() {
            let page = self.new_tab("", false);
            self.join(&page, id, None);
        }
    }

    /// A closing tab's group, written with it for Reopen Closed Tab; the group itself kept if
    /// this is its last tab.
    pub fn group_leaving(&self, page: &adw::TabPage) -> String {
        let Some(id) = self.group_of(page) else { return String::new() };
        if !self.pages().iter().any(|p| p != page && self.group_of(p).as_deref() == Some(&id)) {
            let at = self.groups.borrow().iter().position(|g| g.id == id).unwrap_or(0);
            if let Some(group) = self.group(&id) {
                GONE.with_borrow_mut(|gone| gone.insert(id.clone(), (group, at)));
            }
        }
        id
    }

    /// A tab Reopen Closed Tab brought back goes into its group again, the group too if it went
    /// with its last tab, named as it was and where it was among the others.
    pub fn group_returning(self: &Rc<Self>, page: &adw::TabPage, id: &str) {
        if id.is_empty() {
            return;
        }
        if self.group(id).is_none() {
            let Some((group, at)) = GONE.with_borrow_mut(|gone| gone.remove(id)) else { return };
            let mut groups = self.groups.borrow_mut();
            let at = at.min(groups.len());
            groups.insert(at, group);
        }
        self.join(page, id, None);
    }

    /// Whether Ctrl+W puts this tab's page away rather than closing it (the Mac's putsAway): a
    /// page open in a group, unless Settings says Ctrl+W closes grouped tabs. Not an empty tab or
    /// one asleep, nor one put away, gone back to and still at that page: that one closes.
    pub fn puts_away(&self, page: &adw::TabPage) -> bool {
        !self.settings.borrow().close_grouped_tabs
            && self.group_of(page).is_some()
            && self.tab(page, |t| t.view.is_some() && !t.url.is_empty() && t.put_away != t.url).unwrap_or(false)
    }

    /// Its page goes and its row stays in the group, loading again when clicked; the tab looked
    /// at last comes to the front, ordinary tabs first (the Mac's putAway and leave).
    pub fn put_away(self: &Rc<Self>, page: &adw::TabPage) {
        self.tab(page, |t| t.put_away.clone_from(&t.url));
        if self.in_pair(page) {
            self.leave_split(page);
        }
        if self.tabs.selected_page().as_ref() == Some(page) {
            let others: Vec<_> = self.pages().into_iter().filter(|p| p != page).collect();
            let seen = |p: &adw::TabPage| self.tab(p, |t| t.seen).unwrap_or(0);
            let awake = |p: &&adw::TabPage| self.view(p).is_some();
            let ordinary = |p: &&adw::TabPage| !p.is_pinned() && self.group_of(p).is_none();
            let next = others.iter().filter(awake).filter(ordinary).max_by_key(|p| seen(p))
                .or_else(|| others.iter().filter(awake).max_by_key(|p| seen(p)))
                .or_else(|| others.iter().max_by_key(|p| seen(p)))
                .cloned();
            match next {
                Some(next) => self.tabs.set_selected_page(&next),
                None => drop(self.new_tab("", false)),
            }
        }
        self.sleep_tab(page);
        // Put away, it starts afresh where it was, as the Mac's rest() does.
        self.tab(page, |t| t.kept = None);
        self.save_soon();
    }

    /// The row put in order after a tab moved by hand along it: into the group it was let go in.
    pub fn group_reordered(self: &Rc<Self>, page: &adw::TabPage, at: i32) {
        if ARRANGING.get() || page.is_pinned() || self.restoring.get() {
            return;
        }
        let own = self.group_of(page).unwrap_or_default();
        let lands = landed(&self.group_at(at - 1), &self.group_at(at + 1), &own).to_string();
        if lands != own {
            self.tab(page, |t| t.group = lands);
        }
        self.groups_soon();
    }

    /// Once what is changing the row now is over, a look at the groups.
    pub fn groups_soon(self: &Rc<Self>) {
        if DUE.replace(true) {
            return;
        }
        let b = self.clone();
        glib::idle_add_local_once(move || {
            DUE.set(false);
            b.groups_changed();
        });
    }

    /// After any change to the groups or their tabs: a group without a tab goes, the row is put
    /// in order, the sidebar redrawn, extensions told and the row saved.
    pub fn groups_changed(self: &Rc<Self>) {
        if self.restoring.get() || self.closing.get() {
            return;
        }
        let used: Vec<String> = self.pages().iter().filter(|p| !p.is_pinned()).filter_map(|p| self.tab(p, |t| t.group.clone())).collect();
        self.groups.borrow_mut().retain(|g| used.contains(&g.id));
        let pages = self.pages();
        let rows: Vec<(bool, String)> = pages.iter().map(|p| (p.is_pinned(), self.tab(p, |t| t.group.clone()).unwrap_or_default())).collect();
        let order = arranged(&rows.iter().map(|(pin, g)| (*pin, g.as_str())).collect::<Vec<_>>(), &self.groups.borrow());
        if order.iter().enumerate().any(|(i, &j)| i != j) {
            ARRANGING.set(true);
            for (to, &from) in order.iter().enumerate() {
                self.tabs.reorder_page(&pages[from], to as i32);
            }
            ARRANGING.set(false);
        }
        self.folders_changed();
        self.ext_groups_told();
        self.save_soon();
    }

    /// The tab menu's Move to Group, for `page`: a new group, each group it isn't in, and out of its own.
    pub fn fill_group_menu(&self, page: &adw::TabPage) {
        self.group_menu.remove_all();
        if page.is_pinned() || self.tab(page, |t| t.private).unwrap_or(true) {
            return;
        }
        let item = |menu: &gio::Menu, label: &str, target: &str| {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some("win.menu-group"), Some(&target.to_variant()));
            menu.append_item(&item);
        };
        let first = gio::Menu::new();
        item(&first, "New Group", "");
        self.group_menu.append_section(None, &first);
        let own = self.group_of(page);
        let others = gio::Menu::new();
        for g in self.groups.borrow().iter().filter(|g| Some(&g.id) != own.as_ref()) {
            item(&others, &g.name, &g.id);
        }
        self.group_menu.append_section(None, &others);
        if own.is_some() {
            let out = gio::Menu::new();
            out.append(Some("Remove from Group"), Some("win.menu-ungroup"));
            self.group_menu.append_section(None, &out);
        }
    }

    /// The tab a menu was opened on, or the one in front.
    fn menu_tab(&self) -> Option<adw::TabPage> {
        self.menu_page.borrow().clone().or_else(|| self.current())
    }

    /// The groups' commands, as the Mac's menus have them; each takes a group's id ("" the
    /// group of the tab in front), the colour after it for Colour.
    pub fn group_actions(self: &Rc<Self>) {
        type Run = fn(&Rc<Browser>, &str);
        // "ID N": a group's id and a number after it, the number parsed.
        fn and_number(b: &Rc<Browser>, t: &str) -> Option<(String, usize)> {
            let (target, n) = t.rsplit_once(' ')?;
            Some((b.group_named(target)?, n.parse().ok()?))
        }
        let commands: [(&str, Run); 10] = [
            ("menu-group", |b, target| {
                let Some(page) = b.menu_tab() else { return };
                if target.is_empty() {
                    b.new_group(&[page], true);
                } else {
                    b.join(&page, target, None);
                }
            }),
            ("group-new-tab", |b, t| b.group_named(t).into_iter().for_each(|id| b.new_tab_in_group(&id))),
            ("group-rename", |b, t| b.group_named(t).into_iter().for_each(|id| b.ask_group_name(&id))),
            ("group-toggle", |b, t| b.group_named(t).into_iter().for_each(|id| b.toggle_group(&id))),
            ("group-colour", |b, t| {
                let (target, colour) = t.rsplit_once(' ').unwrap_or((t, ""));
                let (Some(id), Ok(colour)) = (b.group_named(target), colour.parse::<usize>()) else { return };
                if let Some(g) = b.groups.borrow_mut().iter_mut().find(|g| g.id == id) {
                    g.colour = colour.min(spaces::COLOURS.len() - 1);
                }
                b.groups_changed();
            }),
            ("group-ungroup", |b, t| b.group_named(t).into_iter().for_each(|id| b.ungroup(&id))),
            ("group-close", |b, t| b.group_named(t).into_iter().for_each(|id| b.close_group(&id))),
            // What the heading's own hover and drag do, and its Move Group to Space, by name.
            ("group-peek", |b, t| b.group_named(t).into_iter().for_each(|id| b.show_group_peek(&id))),
            ("group-move", |b, t| and_number(b, t).into_iter().for_each(|(id, to)| b.move_group(&id, to))),
            ("group-space", |b, t| and_number(b, t).into_iter().for_each(|(id, to)| b.move_group_to_space(&id, to))),
        ];
        for (name, run) in commands {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let b = self.clone();
            action.connect_activate(move |_, target| {
                if let Some(target) = target.and_then(|t| t.get::<String>()) {
                    run(&b, &target);
                }
            });
            self.window.add_action(&action);
        }
        let out = gio::SimpleAction::new("menu-ungroup", None);
        let b = self.clone();
        out.connect_activate(move |_, _| {
            if let Some(page) = b.menu_tab() {
                b.join(&page, "", None);
            }
        });
        self.window.add_action(&out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str) -> store::Group {
        store::Group { id: id.into(), name: id.to_uppercase(), ..store::Group::default() }
    }

    #[test]
    fn numbers_from_ids() {
        assert_eq!(number("0a0b0c0d-1111-2222-3333-444455556666"), 0x0a0b0c0d);
        assert_eq!(number("ff0b0c0d-1111-2222-3333-444455556666"), 0x7f0b0c0d, "the top bit off, as the Mac's");
        assert_eq!(number("00000000-0000-0000-0000-000000000000"), 1);
        assert_eq!(number("abc"), 0xabc);
    }

    #[test]
    fn rows_in_order() {
        let groups = [group("b"), group("a")];
        // pin, loose, a, b, a, gone (a group the row doesn't have), pin
        let rows = [(true, ""), (false, ""), (false, "a"), (false, "b"), (false, "a"), (false, "gone"), (true, "a")];
        assert_eq!(arranged(&rows, &groups), [0, 6, 3, 2, 4, 1, 5]);
        assert_eq!(arranged(&rows, &[]), [0, 6, 1, 2, 3, 4, 5], "with no groups nothing moves but the pins first");
    }

    #[test]
    fn where_a_dragged_tab_lands() {
        assert_eq!(landed("a", "a", ""), "a", "between two of a group: in it");
        assert_eq!(landed("a", "a", "b"), "a");
        assert_eq!(landed("a", "", "a"), "a", "at its own group's end: stays");
        assert_eq!(landed("", "a", "a"), "a");
        assert_eq!(landed("a", "b", "c"), "", "between two groups: out of them");
        assert_eq!(landed("", "", "a"), "", "among the loose: out");
        assert_eq!(landed("a", "", ""), "");
    }

    #[test]
    fn groups_reordered() {
        let ids = |g: &[store::Group]| g.iter().map(|g| g.id.clone()).collect::<Vec<_>>().join("");
        let mut g = vec![group("a"), group("b"), group("c")];
        assert!(reorder(&mut g, "a", 2), "onto the last heading: last");
        assert_eq!(ids(&g), "bca");
        assert!(reorder(&mut g, "a", 0));
        assert_eq!(ids(&g), "abc");
        assert!(!reorder(&mut g, "b", 1), "onto itself: nothing");
        assert!(!reorder(&mut g, "b", 3) && !reorder(&mut g, "x", 0));
        assert_eq!(ids(&g), "abc");
    }

    #[test]
    fn a_closed_group_comes_back_whole() {
        // Closed one by one before, then Close Group of g's three.
        assert_eq!(together(&["g", "", "g", "g", "g"], "g", 3), 3, "not the g tab closed on its own before");
        assert_eq!(together(&["g", "g"], "g", 3), 2, "one cleared from history since");
        assert_eq!(together(&["g", "h"], "g", 3), 0);
        // Closed in order, the front (row place 1) last: a, c, b back as a, b, c.
        assert_eq!(row_order(3, Some(1)), [0, 2, 1]);
        assert_eq!(row_order(3, Some(0)), [2, 0, 1]);
        assert_eq!(row_order(3, Some(2)), [0, 1, 2]);
        assert_eq!(row_order(3, None), [0, 1, 2], "the front was elsewhere");
        assert_eq!(row_order(2, Some(5)), [0, 1], "fewer came back than went");
        assert_eq!(row_order(1, Some(0)), [0]);
    }

    #[test]
    fn peek_lists_front_then_looked_at_last() {
        assert_eq!(looked_first(&[(5, false), (9, false), (1, true), (7, false)]), [2, 1, 3, 0]);
        assert!(looked_first(&[]).is_empty());
    }

    #[test]
    fn chrome_view_and_query() {
        let g = store::Group { id: "0000000a-x".into(), name: "Work".into(), collapsed: true, colour: 3 };
        let c = chrome(&g);
        assert_eq!(c, json!({"id": 10, "title": "Work", "collapsed": true, "color": "grey", "windowId": 1, "shared": false}));
        assert!(answers(&c, &json!({})));
        assert!(answers(&c, &json!({"title": "Work", "collapsed": true, "color": "grey"})));
        assert!(!answers(&c, &json!({"title": "work"})));
        assert!(!answers(&c, &json!({"color": "blue"})));
        assert_eq!(new_name(&[group("a"), group("b")]), "Group 3");
    }

    #[test]
    fn session_round_trip() {
        let session = store::Session {
            tabs: vec![
                store::Entry { url: "https://a/".into(), title: "A".into(), group: "g1".into(), ..store::Entry::default() },
                store::Entry { url: "https://b/".into(), title: "B".into(), ..store::Entry::default() },
            ],
            active: 0,
            groups: vec![store::Group { id: "g1".into(), name: "Work".into(), collapsed: true, colour: 2 }],
        };
        let text = serde_json::to_string(&session).unwrap();
        let back: store::Session = serde_json::from_str(&text).unwrap();
        assert_eq!(back.groups, session.groups);
        assert_eq!(back.tabs.iter().map(|t| t.group.as_str()).collect::<Vec<_>>(), ["g1", ""]);
        // A loose tab and an uncoloured, open group write nothing of their own.
        assert!(!text.contains(r#""group":"""#));
        let plain = serde_json::to_string(&store::Group { id: "g".into(), name: "G".into(), ..store::Group::default() }).unwrap();
        assert_eq!(plain, r#"{"id":"g","name":"G","collapsed":false}"#);
        // Last year's session, and a group written without its folded state.
        let old: store::Session = serde_json::from_str(r#"{"tabs":[{"url":"https://a/","title":"A"}],"active":0}"#).unwrap();
        assert!(old.groups.is_empty() && old.tabs[0].group.is_empty());
        let open: store::Group = serde_json::from_str(r#"{"id":"g","name":"G"}"#).unwrap();
        assert!(!open.collapsed && open.colour == 0);
        // A space keeps its groups as the session does.
        let space: store::Space = serde_json::from_str(r#"{"name":"S","groups":[{"id":"g","name":"G","colour":1}]}"#).unwrap();
        assert_eq!(space.groups[0].colour, 1);
    }
}
