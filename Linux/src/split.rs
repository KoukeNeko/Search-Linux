//! Split View: two to four tabs side by side in one window, as the Mac app's Split.swift
//! (`TabSplit.most = 4`). All stay tabs in the list; the one in front is whichever has the keyboard.
//! Laid out as Arc lays them (the Mac's lanes): side by side, one above the other, or both, one page
//! on the left and two stacked on its right, or four in a square, by where a tab is let go on a page.

use crate::Browser;
use adw::prelude::*;
use gtk::{gdk, glib};
use webkit::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Past four side by side, each is too narrow to read.
const MOST: usize = 4;

thread_local! {
    /// One above the other rather than side by side (Tabs → Split Above and Below).
    static STACKED: Cell<bool> = const { Cell::new(false) };
    /// A tab of the sidebar is being dragged, so a drop on the page means "split with it".
    static DRAGGING: Cell<Option<u32>> = const { Cell::new(None) };
    /// How the split showing is laid out, its pages in `Browser::pair`'s order.
    static LAID: RefCell<Layout> = RefCell::new(Layout::flat(0, false));
}

/// A side of a page, where another goes beside it (the Mac's TabSplit.Edge).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    const ALL: [Edge; 4] = [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom];

    /// Left and right lie across; top and bottom down.
    fn across(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }

    /// Before the page: on its left, or above it.
    fn before(self) -> bool {
        matches!(self, Edge::Left | Edge::Top)
    }
}

/// The pages stand in lanes along the split's axis, as the Mac's TabSplit: across (`down` false),
/// each lane a column; down, each lane a row. `lanes` says how many pages each holds, in order; a
/// lane of more than one stacks them the other way. A lane each is a plain row of pages.
#[derive(Clone, PartialEq, Debug)]
pub struct Layout {
    pub down: bool,
    pub lanes: Vec<usize>,
}

impl Layout {
    pub fn flat(count: usize, down: bool) -> Layout {
        Layout { down, lanes: vec![1; count] }
    }

    fn count(&self) -> usize {
        self.lanes.iter().sum()
    }

    fn is_flat(&self) -> bool {
        self.lanes.iter().all(|&n| n == 1)
    }

    /// Where lane `lane`'s pages are among them all.
    fn places(&self, lane: usize) -> std::ops::Range<usize> {
        let start: usize = self.lanes[..lane].iter().sum();
        start..start + self.lanes[lane]
    }

    /// The lane page `index` stands in.
    fn lane_of(&self, index: usize) -> Option<usize> {
        (0..self.lanes.len()).find(|&lane| self.places(lane).contains(&index))
    }

    /// A page put on `edge` takes a lane of its own (the side the lanes run along) rather than
    /// joining that page's lane.
    fn along_lanes(&self, edge: Edge) -> bool {
        edge.across() != self.down
    }

    /// A page added on `edge` of page `index`: a lane of its own before or after that page's
    /// lane, or into its lane before or after it. Where it goes among the pages; None when full.
    pub fn insert_beside(&mut self, index: usize, edge: Edge) -> Option<usize> {
        let lane = self.lane_of(index).filter(|_| self.count() < MOST)?;
        let place = if self.along_lanes(edge) {
            let range = self.places(lane);
            self.lanes.insert(if edge.before() { lane } else { lane + 1 }, 1);
            if edge.before() { range.start } else { range.end }
        } else {
            self.lanes[lane] += 1;
            index + usize::from(!edge.before())
        };
        self.normalize();
        Some(place)
    }

    /// Whether a page can go on `edge` of the whole split: along the lanes always, the other way
    /// only while every page has a lane of its own (a third level would be needed).
    pub fn takes_whole(&self, edge: Edge) -> bool {
        self.count() < MOST && (self.along_lanes(edge) || self.is_flat())
    }

    /// A page added on `edge` of the whole split: at that end of the lanes, or with every page
    /// there was one lane beside it. Where it goes among the pages.
    pub fn insert_whole(&mut self, edge: Edge) -> Option<usize> {
        if !self.takes_whole(edge) {
            return None;
        }
        let count = self.count();
        if self.along_lanes(edge) {
            if edge.before() { self.lanes.insert(0, 1) } else { self.lanes.push(1) }
        } else {
            self.down = !self.down;
            self.lanes = if edge.before() { vec![1, count] } else { vec![count, 1] };
        }
        self.normalize();
        Some(if edge.before() { 0 } else { count })
    }

    /// Page `index` out of it; its lane goes when it was alone there.
    pub fn remove(&mut self, index: usize) {
        if let Some(lane) = self.lane_of(index) {
            self.lanes[lane] -= 1;
            if self.lanes[lane] == 0 {
                self.lanes.remove(lane);
            }
        }
        self.normalize();
    }

    /// One shape for each layout: a single lane of several pages is the same pages along the
    /// other axis, a lane each.
    fn normalize(&mut self) {
        if self.lanes.len() == 1 && self.lanes[0] > 1 {
            *self = Layout::flat(self.lanes[0], !self.down);
        }
    }
}

/// The side of a page `rect` (x, y, width, height) a hand at (x, y) puts another on, None over its
/// middle (the Mac's TabDrag.edge): the band it is least deep into, of those it is in. A side's
/// band is 40% of the width, at least 120, at most half; the top and bottom's 18% of the height,
/// at least 64, and only on a page tall enough for two.
pub fn edge(x: f64, y: f64, rect: (f64, f64, f64, f64), allowed: &[Edge]) -> Option<Edge> {
    let (left, top, width, height) = rect;
    if x < left || x > left + width || y < top || y > top + height {
        return None;
    }
    let across = (width * 0.4).max(120.0).min(width / 2.0);
    let down = (height * 0.18).max(64.0).min(height / 2.0);
    let stacks = height >= 2.0 * 160.0 + 7.0;
    let sides = [(Edge::Left, x - left, across), (Edge::Right, left + width - x, across), (Edge::Top, y - top, down), (Edge::Bottom, top + height - y, down)];
    sides
        .into_iter()
        .filter(|(side, depth, band)| allowed.contains(side) && (side.across() || stacks) && depth <= band)
        .map(|(side, depth, band)| (side, depth / band.max(1.0)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(side, _)| side)
}

/// Whether `side` of page `rect` lies on the whole split's outside rather than facing another page.
fn outer(side: Edge, rect: (f64, f64, f64, f64), whole: (f64, f64, f64, f64)) -> bool {
    match side {
        Edge::Left => rect.0 <= whole.0 + 1.0,
        Edge::Right => rect.0 + rect.2 >= whole.0 + whole.2 - 1.0,
        Edge::Top => rect.1 <= whole.1 + 1.0,
        Edge::Bottom => rect.1 + rect.3 >= whole.1 + whole.3 - 1.0,
    }
}

/// Whether a tab of the sidebar is being dragged.
pub fn dragging() -> bool {
    DRAGGING.get().is_some()
}

/// The position of the tab dragged, once, as it is dropped.
pub fn take_dragged() -> Option<u32> {
    DRAGGING.take()
}

/// `widgets` one after another, `orientation`'s way: nested from the end, [a | [b | [c | d]]],
/// and the dividers.
fn chain(widgets: Vec<gtk::Widget>, orientation: gtk::Orientation) -> (gtk::Widget, Vec<gtk::Paned>) {
    let mut widgets = widgets;
    let mut inner = widgets.pop().expect("a page");
    let mut paneds = Vec::new();
    for widget in widgets.iter().rev() {
        let paned = gtk::Paned::builder().orientation(orientation).start_child(widget).end_child(&inner).shrink_start_child(false).shrink_end_child(false).wide_handle(true).build();
        paneds.push(paned.clone());
        inner = paned.upcast();
    }
    (inner, paneds)
}

impl Browser {
    /// Side by side, or one above the other; a split already showing turns at once.
    pub fn toggle_stacked(self: &Rc<Self>) {
        let stacked = !STACKED.get();
        STACKED.set(stacked);
        self.state_of("split-stack", stacked);
        let pages = self.pair.borrow().clone();
        if pages.len() >= 2 {
            let mut laid = LAID.with_borrow(Layout::clone);
            laid.down = !laid.down;
            self.split_laid(pages, laid);
        }
    }

    /// A tab row that can be dragged onto the page to show it beside the one in front (the Mac's PaneStage).
    pub fn drag_to_split(row: &gtk::ListBoxRow) {
        let drag = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
        // Where the row was taken, so it goes with the pointer held there (the Mac's TabLift).
        let (r, at) = (row.clone(), Rc::new(Cell::new((0, 0))));
        let held = at.clone();
        drag.connect_prepare(move |_, x, y| {
            DRAGGING.set(u32::try_from(r.index()).ok());
            held.set((x as i32, y as i32));
            Some(gdk::ContentProvider::for_value(&"search-tab".to_value()))
        });
        let r = row.clone();
        drag.connect_drag_begin(move |drag, _| drag.set_icon(Some(&gtk::WidgetPaintable::new(Some(&r))), at.get().0, at.get().1));
        drag.connect_drag_end(|_, _, _| DRAGGING.set(None));
        row.add_controller(drag);
    }

    /// The page takes a tab dropped on it, before the web view could take it as text: on the side
    /// of a page it is let go on, as Arc's; over a page's middle, beside the one in front.
    pub fn split_on_drop(self: &Rc<Self>, area: &impl IsA<gtk::Widget>) {
        let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).propagation_phase(gtk::PropagationPhase::Capture).build();
        target.set_types(&[glib::Type::STRING]);
        target.connect_accept(|_, _| DRAGGING.get().is_some());
        let (b, on) = (self.clone(), area.clone().upcast::<gtk::Widget>());
        target.connect_drop(move |_, _, x, y| {
            let Some(at) = DRAGGING.take() else { return false };
            let (Some(front), page) = (b.tabs.selected_page(), b.tabs.nth_page(at as i32)) else { return false };
            if !b.split_at_edge(&on, &page, x, y) && page != front {
                b.split_with(&front, &page);
            }
            true
        });
        area.add_controller(target);
    }

    /// `page` let go at (x, y) over `area`, on a side of a page: beside the page alone in front, on
    /// the whole split's outside when it isn't in it, or moved beside another of its own split.
    /// False over a page's middle.
    fn split_at_edge(self: &Rc<Self>, area: &gtk::Widget, page: &adw::TabPage, x: f64, y: f64) -> bool {
        let rect = |p: &adw::TabPage| self.view(p).and_then(|v| v.compute_bounds(area)).map(|r| (f64::from(r.x()), f64::from(r.y()), f64::from(r.width()), f64::from(r.height())));
        let mut pages = self.pair.borrow().clone();
        let mut laid = LAID.with_borrow(Layout::clone);
        if pages.len() < 2 {
            let Some(front) = self.tabs.selected_page().filter(|f| f != page) else { return false };
            let Some(side) = rect(&front).and_then(|r| edge(x, y, r, &Edge::ALL)) else { return false };
            let both = if side.before() { vec![page.clone(), front] } else { vec![front, page.clone()] };
            self.split_laid(both, Layout::flat(2, !side.across()));
        } else if let Some(from) = pages.iter().position(|p| p == page) {
            // Moved within its split: beside the page it is let go on.
            let Some((to, side)) = pages.iter().enumerate().filter(|(i, _)| *i != from).find_map(|(i, p)| rect(p).and_then(|r| edge(x, y, r, &Edge::ALL)).map(|s| (i, s))) else { return false };
            let target = pages[to].clone();
            pages.remove(from);
            laid.remove(from);
            let to = pages.iter().position(|p| *p == target).unwrap_or(0);
            let Some(place) = laid.insert_beside(to, side) else { return false };
            pages.insert(place, page.clone());
            self.split_laid(pages, laid);
        } else {
            // From outside: on a page's side that faces another page, between them; on the whole
            // split's outer edge, where it takes one (the Mac's dropsOnWholeSplit).
            let Some(whole) = pages.iter().filter_map(rect).reduce(|a, b| {
                let (left, top) = (a.0.min(b.0), a.1.min(b.1));
                (left, top, (a.0 + a.2).max(b.0 + b.2) - left, (a.1 + a.3).max(b.1 + b.3) - top)
            }) else {
                return false;
            };
            let inner = pages.iter().enumerate().find_map(|(i, p)| {
                let r = rect(p)?;
                edge(x, y, r, &Edge::ALL).filter(|side| !outer(*side, r, whole)).map(|side| (i, side))
            });
            let allowed: Vec<Edge> = Edge::ALL.into_iter().filter(|e| laid.takes_whole(*e)).collect();
            let place = match inner {
                Some((to, side)) => laid.insert_beside(to, side),
                None => edge(x, y, whole, &allowed).and_then(|side| laid.insert_whole(side)),
            };
            let Some(place) = place else { return false };
            pages.insert(place, page.clone());
            self.split_laid(pages, laid);
        }
        if let Some(view) = self.view(page) {
            view.grab_focus();
        }
        true
    }

    pub fn in_pair(&self, page: &adw::TabPage) -> bool {
        self.pair.borrow().contains(page)
    }

    /// The tab in front and the next one (or a new one), side by side; again, apart.
    pub fn toggle_split(self: &Rc<Self>) {
        if !self.pair.borrow().is_empty() {
            return self.unsplit();
        }
        let Some(left) = self.tabs.selected_page() else { return };
        let at = self.tabs.page_position(&left);
        let right = if at + 1 < self.tabs.n_pages() {
            self.tabs.nth_page(at + 1)
        } else if at > 0 {
            self.tabs.nth_page(at - 1)
        } else {
            self.add_page("", None, false, Some(&left))
        };
        self.split_of(vec![left, right]);
    }

    /// `page` beside the tab in front: in its split, after the page with the keyboard, while there
    /// is room, or a split of the two. A full split takes no more (the Mac's openInSplit).
    pub fn split_with(self: &Rc<Self>, front: &adw::TabPage, page: &adw::TabPage) {
        let mut pages = self.pair.borrow().clone();
        let mut laid = LAID.with_borrow(Layout::clone);
        if pages.first() != Some(front) {
            pages = vec![front.clone()];
            laid = Layout::flat(1, STACKED.get());
        }
        if pages.contains(page) {
            return;
        }
        let at = self.current().and_then(|c| pages.iter().position(|p| *p == c)).unwrap_or(0);
        let Some(place) = laid.insert_beside(at, if laid.down { Edge::Bottom } else { Edge::Right }) else { return };
        pages.insert(place, page.clone());
        self.split_laid(pages, laid);
    }

    /// Whether Show Beside This Tab has room for `page`: no split, or one with room or with it in.
    pub fn split_takes(&self, page: &adw::TabPage) -> bool {
        let pages = self.pair.borrow();
        pages.len() < MOST || pages.contains(page)
    }

    /// A tab leaving the split (closed, say): the others stay as they were laid while there are two.
    pub fn leave_split(self: &Rc<Self>, page: &adw::TabPage) {
        let mut rest = self.pair.borrow().clone();
        let mut laid = LAID.with_borrow(Layout::clone);
        self.unsplit();
        if let Some(at) = rest.iter().position(|p| p == page) {
            rest.remove(at);
            laid.remove(at);
        }
        if rest.len() >= 2 {
            self.split_laid(rest, laid);
        }
    }

    fn split_of(self: &Rc<Self>, pages: Vec<adw::TabPage>) {
        let laid = Layout::flat(pages.len(), STACKED.get());
        self.split_laid(pages, laid);
    }

    /// The split shown again, as it is, after a change to how its pages are drawn.
    pub fn split_again(self: &Rc<Self>) {
        let pages = self.pair.borrow().clone();
        if pages.len() >= 2 {
            self.split_laid(pages, LAID.with_borrow(Layout::clone));
        }
    }

    fn split_laid(self: &Rc<Self>, pages: Vec<adw::TabPage>, laid: Layout) {
        self.unsplit();
        if self.floating().is_some_and(|f| pages.contains(&f)) {
            self.land();
        }
        if pages.len() < 2 || laid.count() != pages.len() {
            return;
        }
        let Some(views) = pages.iter().map(|p| self.ensure_view(p)).collect::<Option<Vec<_>>>() else { return };
        let Some(holders) = pages.iter().map(|p| self.tab(p, |t| t.holder.clone())).collect::<Option<Vec<_>>>() else { return };
        for holder in &holders {
            holder.set_child(gtk::Widget::NONE);
        }
        let (along, other) = if laid.down { (gtk::Orientation::Vertical, gtk::Orientation::Horizontal) } else { (gtk::Orientation::Horizontal, gtk::Orientation::Vertical) };
        // Each lane, its pages stacked the other way; then the lanes along the axis.
        let mut chains = Vec::new();
        let lanes: Vec<gtk::Widget> = (0..laid.lanes.len())
            .map(|lane| {
                let widgets: Vec<gtk::Widget> = laid.places(lane).map(|i| self.pane(&pages[i], &views[i])).collect();
                let count = widgets.len();
                let (widget, paneds) = chain(widgets, other);
                chains.push((paneds, count, other));
                widget
            })
            .collect();
        let count = lanes.len();
        let (whole, paneds) = chain(lanes, along);
        chains.push((paneds, count, along));
        let home = holders[0].clone();
        home.set_child(Some(&whole));
        // Every divider at a 1/n of its chain's length keeps the pages even.
        let home: gtk::Widget = home.upcast();
        let even = move |home: &gtk::Widget| {
            for (paneds, n, orientation) in &chains {
                let length = if *orientation == gtk::Orientation::Vertical { home.height() } else { home.width() };
                for paned in paneds {
                    paned.set_position(length / *n as i32);
                }
            }
        };
        if home.width() == 0 {
            glib::idle_add_local_once(move || even(&home));
        } else {
            even(&home);
        }
        let first = pages[0].clone();
        self.pair.replace(pages);
        LAID.with_borrow_mut(|l| *l = laid);
        self.focus.set(0);
        self.tabs.set_selected_page(&first);
        self.selected();
    }

    /// A page of the split as drawn: with Settings' A toolbar on each page in Split View, under a
    /// row of its own (the Mac's PaneToolbar): back, forward and reload for that page, its address,
    /// a click on which edits it in the field, and a button to close it.
    fn pane(self: &Rc<Self>, page: &adw::TabPage, view: &webkit::WebView) -> gtk::Widget {
        // An empty page shows a new tab's page over it until it goes somewhere (the Mac's HomeGrid in a blank pane).
        let body: gtk::Widget = match self.tab(page, |t| t.url.is_empty() && !t.private).filter(|blank| *blank).and_then(|_| self.home()) {
            Some(home) => {
                let over = gtk::Overlay::builder().child(view).build();
                over.add_overlay(&home);
                // A click on it gives that page the keyboard first, so a tile or the field goes there.
                let click = gtk::GestureClick::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
                let v = view.downgrade();
                click.connect_pressed(move |_, _, _, _| {
                    if let Some(v) = v.upgrade() {
                        v.grab_focus();
                    }
                });
                home.add_controller(click);
                let h = home.downgrade();
                view.connect_uri_notify(move |v| {
                    if let Some(h) = h.upgrade().filter(|_| v.uri().is_some_and(|u| !u.is_empty())) {
                        h.set_visible(false);
                    }
                });
                over.upcast()
            }
            None => view.clone().upcast(),
        };
        if !self.settings.borrow().pane_toolbars {
            return body;
        }
        let bar = gtk::Box::builder().spacing(4).margin_start(6).margin_end(6).margin_top(4).margin_bottom(4).build();
        let button = |icon: &str, tip: &str| gtk::Button::builder().icon_name(icon).tooltip_text(tip).css_classes(["flat"]).valign(gtk::Align::Center).build();
        let (back, forward, reload) = (button("go-previous-symbolic", "Back"), button("go-next-symbolic", "Forward"), button("view-refresh-symbolic", "Reload Page"));
        let steppable = {
            let (v, back, forward) = (view.downgrade(), back.downgrade(), forward.downgrade());
            move || {
                if let (Some(v), Some(back), Some(forward)) = (v.upgrade(), back.upgrade(), forward.upgrade()) {
                    back.set_sensitive(v.can_go_back());
                    forward.set_sensitive(v.can_go_forward());
                }
            }
        };
        steppable();
        view.connect_uri_notify(move |_| steppable());
        // Each to that page, which comes to the front as a click on it would.
        let steps: [fn(&webkit::WebView); 3] = [|v| v.go_back(), |v| v.go_forward(), |v| v.reload()];
        for (button, go) in [&back, &forward, &reload].into_iter().zip(steps) {
            let v = view.downgrade();
            button.connect_clicked(move |_| {
                if let Some(v) = v.upgrade() {
                    v.grab_focus();
                    go(&v);
                }
            });
        }
        let label = gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::Middle).build();
        let line = gtk::Button::builder().child(&label).hexpand(true).css_classes(["flat"]).tooltip_text("Type an address or a search").build();
        let site_only = self.settings.borrow().site_only_address;
        view.bind_property("uri", &label, "label").transform_to(move |_, uri: Option<String>| Some(crate::address::at_rest(&uri.unwrap_or_default(), site_only))).sync_create().build();
        let (b, v) = (Rc::downgrade(self), view.downgrade());
        line.connect_clicked(move |_| {
            if let (Some(b), Some(v)) = (b.upgrade(), v.upgrade()) {
                // That page to the front first, as a click on it would, for the field to be its.
                v.grab_focus();
                b.field.grab_focus();
            }
        });
        let close = button("window-close-symbolic", "Close Tab");
        let (b, p) = (Rc::downgrade(self), page.downgrade());
        close.connect_clicked(move |_| {
            if let (Some(b), Some(p)) = (b.upgrade(), p.upgrade()) {
                b.close(&p);
            }
        });
        for part in [&back, &forward, &reload, &line, &close] {
            bar.append(part);
        }
        let pane = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        pane.append(&bar);
        pane.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        body.set_vexpand(true);
        pane.append(&body);
        pane.upcast()
    }

    /// Each tab gets its own page back.
    pub fn unsplit(&self) {
        let pages = self.pair.take();
        self.focus.set(0);
        for page in &pages {
            let Some((holder, view)) = self.tab(page, |t| (t.holder.clone(), t.view.clone())) else { continue };
            if let Some(view) = view {
                match view.parent() {
                    Some(parent) if parent.is::<gtk::Paned>() => {
                        let paned = parent.downcast::<gtk::Paned>().expect("a paned");
                        if paned.start_child().as_ref() == Some(view.upcast_ref()) {
                            paned.set_start_child(gtk::Widget::NONE);
                        } else {
                            paned.set_end_child(gtk::Widget::NONE);
                        }
                    }
                    // Under its own row (pane), or under a new tab's page (pane).
                    Some(parent) => {
                        if let Some(pane) = parent.downcast_ref::<gtk::Box>() {
                            pane.remove(&view);
                        } else if let Some(over) = parent.downcast_ref::<gtk::Overlay>() {
                            over.set_child(gtk::Widget::NONE);
                        }
                    }
                    None => {}
                }
                holder.set_child(Some(&view));
            } else {
                holder.set_child(gtk::Widget::NONE);
            }
        }
    }

    /// A side of the split got the keyboard: it is the tab in front now.
    pub fn view_focused(self: &Rc<Self>, page: &adw::TabPage) {
        let at = {
            let pages = self.pair.borrow();
            match pages.iter().position(|p| p == page) {
                Some(at) if self.tabs.selected_page().as_ref() == pages.first() => at,
                _ => return,
            }
        };
        if self.focus.replace(at) != at {
            self.list.select_row(self.list.row_at_index(self.tabs.page_position(page)).as_ref());
            self.show_address(true);
            self.sync();
            self.ext_tab_selected(page);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_layouts() {
        // Two side by side; a third under the right one: one on the left, two stacked on its right.
        let mut laid = Layout::flat(2, false);
        assert_eq!(laid.insert_beside(1, Edge::Bottom), Some(2));
        assert_eq!(laid, Layout { down: false, lanes: vec![1, 2] });
        // A fourth on the left one's top: a square.
        assert_eq!(laid.insert_beside(0, Edge::Top), Some(0));
        assert_eq!(laid.lanes, vec![2, 2]);
        assert_eq!(laid.insert_beside(0, Edge::Left), None, "four at most");
        // Taken out again, a lane of one goes back to a row.
        laid.remove(0);
        laid.remove(0);
        assert_eq!(laid, Layout { down: true, lanes: vec![1, 1] }, "the two that were stacked, a row each");
        // A lane of its own on a side the lanes run along.
        let mut laid = Layout::flat(2, false);
        assert_eq!(laid.insert_beside(0, Edge::Right), Some(1));
        assert_eq!(laid.lanes, vec![1, 1, 1]);
    }

    #[test]
    fn whole_split_edges() {
        let mut laid = Layout::flat(2, false);
        assert!(Edge::ALL.iter().all(|e| laid.takes_whole(*e)), "a row takes any side");
        // Under a row of two: the two are one row above it.
        assert_eq!(laid.insert_whole(Edge::Bottom), Some(2));
        assert_eq!(laid, Layout { down: true, lanes: vec![2, 1] });
        // Stacked both ways now: only along its lanes.
        assert!(!laid.takes_whole(Edge::Left) && laid.takes_whole(Edge::Top));
        assert_eq!(laid.insert_whole(Edge::Top), Some(0));
        assert_eq!(laid.lanes, vec![1, 2, 1]);
        // Two stacked by one alone: a single lane is turned to a row of the other way.
        let mut laid = Layout { down: false, lanes: vec![2] };
        laid.normalize();
        assert_eq!(laid, Layout::flat(2, true));
    }

    #[test]
    fn inner_and_outer_sides() {
        // Two side by side, 6 apart: the left one's right side and the right one's left face each other.
        let whole = (0.0, 0.0, 1006.0, 800.0);
        let (left, right) = ((0.0, 0.0, 500.0, 800.0), (506.0, 0.0, 500.0, 800.0));
        assert!(outer(Edge::Left, left, whole) && outer(Edge::Top, left, whole) && outer(Edge::Bottom, left, whole));
        assert!(!outer(Edge::Right, left, whole));
        assert!(!outer(Edge::Left, right, whole) && outer(Edge::Right, right, whole));
        // The right one's left side, where a tab from outside goes between the two.
        let side = edge(520.0, 400.0, right, &Edge::ALL);
        assert_eq!(side, Some(Edge::Left));
        let mut laid = Layout::flat(2, false);
        assert_eq!(laid.insert_beside(1, Edge::Left), Some(1));
        assert_eq!(laid.lanes, vec![1, 1, 1]);
    }

    #[test]
    fn sides_of_a_page() {
        let page = (0.0, 0.0, 1000.0, 800.0);
        assert_eq!(edge(10.0, 400.0, page, &Edge::ALL), Some(Edge::Left));
        assert_eq!(edge(990.0, 400.0, page, &Edge::ALL), Some(Edge::Right));
        assert_eq!(edge(500.0, 20.0, page, &Edge::ALL), Some(Edge::Top));
        assert_eq!(edge(500.0, 790.0, page, &Edge::ALL), Some(Edge::Bottom));
        assert_eq!(edge(500.0, 400.0, page, &Edge::ALL), None, "the middle");
        assert_eq!(edge(500.0, 20.0, (0.0, 0.0, 1000.0, 300.0), &Edge::ALL), None, "too short to stack");
        assert_eq!(edge(10.0, 400.0, page, &[Edge::Top, Edge::Bottom]), None, "only the sides allowed");
        assert_eq!(edge(1200.0, 400.0, page, &Edge::ALL), None, "outside it");
    }
}
