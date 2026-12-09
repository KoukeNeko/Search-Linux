//! Float Video (the Mac's Float, `Ctrl+Shift+P`): the tab in front comes out into a small card in
//! the corner of the page, over whatever tab is shown, playing on; its own tab says where it went.
//! Going back to that tab, the card's button or the keys again put it back. Wayland lets no
//! window keep itself above others, so the card stays inside Search's window. Its title bar drags
//! it anywhere over the page, and the grip at its start sizes it, the other corner staying put.
//! Leaving a tab where a video is being watched floats it by itself (Settings › Tabs), as the
//! Mac's does: heard, big enough, longer than a loop, and not a link's preview.
//! shortcut: a tab in Split View is never floated by itself.
//! shortcut: where it was and its size are kept only while Search runs.

use crate::Browser;
use adw::prelude::*;
use gtk::glib;
use webkit::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

thread_local! {
    /// The floating tab, its card, and what places the card.
    static FLOAT: RefCell<Option<(adw::TabPage, gtk::Widget, glib::SignalHandlerId)>> = const { RefCell::new(None) };
    /// Where the card is, and its size.
    static PLACE: Cell<Place> = const { Cell::new((16, 16, 400, 260)) };
    /// Each window's tab in front, to know which one was left.
    static FRONT: RefCell<std::collections::HashMap<adw::TabView, glib::WeakRef<adw::TabPage>>> = RefCell::default();
}

/// The largest video fills the card, as the Mac's Isolate does; `UNFILL` puts it back. Any video,
/// playing or not: WebKit pauses a page's for the moment it is out of sight, moving into the card.
const FILL: &str = "(() => { const v = [...document.querySelectorAll('video')].sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight)[0]; if (!v) return; v.dataset.searchFloat = v.getAttribute('style') || ''; v.setAttribute('style', 'position:fixed !important;inset:0 !important;width:100vw !important;height:100vh !important;max-width:none !important;max-height:none !important;margin:0 !important;transform:none !important;z-index:2147483647 !important;object-fit:contain !important;background:#000 !important'); })()";
const UNFILL: &str = "document.querySelectorAll('video[data-search-float]').forEach(v => { const was = v.dataset.searchFloat; delete v.dataset.searchFloat; if (was) v.setAttribute('style', was); else v.removeAttribute('style'); })";

/// Whether a page has a video somebody is watching (the Mac's Isolate.real).
const WATCHED: &str = "String([...document.querySelectorAll('video')].some(v => { const b = v.getBoundingClientRect(); return !v.paused && !v.ended && !v.muted && v.volume > 0 && !(isFinite(v.duration) && v.duration < 10) && b.width * b.height >= 320 * 180 && !v.closest('a[href]'); }))";

/// The card's gap from the page's right and bottom edges, then its width and height.
type Place = (i32, i32, i32, i32);

/// The smallest the card is sized to.
const LEAST: (i32, i32) = (240, 150);

/// A place for the card, kept inside the page: `(right, bottom, width, height)` within `area`'s size.
fn within(place: Place, area: (i32, i32)) -> Place {
    let (right, bottom, width, height) = place;
    let (width, height) = (width.clamp(LEAST.0.min(area.0), area.0.max(0)), height.clamp(LEAST.1.min(area.1), area.1.max(0)));
    (right.clamp(0, area.0 - width), bottom.clamp(0, area.1 - height), width, height)
}

#[test]
fn card_places() {
    assert_eq!(within((16, 16, 400, 260), (1000, 700)), (16, 16, 400, 260));
    // Dragged past the left and top edges, it stops at them.
    assert_eq!(within((900, 650, 400, 260), (1000, 700)), (600, 440, 400, 260));
    // Sized below the least, or beyond the page.
    assert_eq!(within((16, 16, 100, 2000), (1000, 700)), (16, 0, 240, 700));
    // A page smaller than the least.
    assert_eq!(within((16, 16, 400, 260), (200, 100)), (0, 0, 200, 100));
}

/// A drag on `handle` that changes the card's place from where it was when the drag began.
fn dragging(handle: &impl IsA<gtk::Widget>, area: &gtk::Overlay, cursor: &str, step: fn(Place, i32, i32) -> Place) {
    let drag = gtk::GestureDrag::new();
    // Where the card was, and where the pointer began over the page: the handle moves as it is
    // dragged, so the pointer is measured on the page.
    let start = Rc::new(Cell::new((PLACE.get(), (0.0, 0.0))));
    let on_page = |drag: &gtk::GestureDrag, area: &gtk::Overlay, x: f64, y: f64| {
        drag.widget().and_then(|w| w.compute_point(area, &gtk::graphene::Point::new(x as f32, y as f32))).map(|p| (p.x() as f64, p.y() as f64))
    };
    let (s, a) = (start.clone(), area.downgrade());
    drag.connect_drag_begin(move |drag, x, y| {
        // The grip's drag, not the title bar's under it.
        drag.set_state(gtk::EventSequenceState::Claimed);
        if let Some(at) = a.upgrade().and_then(|a| on_page(drag, &a, x, y)) {
            s.set((PLACE.get(), at));
        }
    });
    let area = area.downgrade();
    drag.connect_drag_update(move |drag, dx, dy| {
        let Some(area) = area.upgrade() else { return };
        let (Some((sx, sy)), (place, (px, py))) = (drag.start_point(), start.get()) else { return };
        let Some((x, y)) = on_page(drag, &area, sx + dx, sy + dy) else { return };
        PLACE.set(within(step(place, (x - px) as i32, (y - py) as i32), (area.width(), area.height())));
        area.queue_allocate();
    });
    handle.set_cursor_from_name(Some(cursor));
    handle.add_controller(drag);
}

fn take_card() -> Option<(adw::TabPage, gtk::Widget)> {
    let (page, card, placing) = FLOAT.take()?;
    if let Some(area) = card.parent().and_downcast::<gtk::Overlay>() {
        area.disconnect(placing);
        area.remove_overlay(&card);
    }
    Some((page, card))
}

impl Browser {
    /// `Ctrl+Shift+P`: the tab in front out, or the floating one back.
    pub fn toggle_float(self: &Rc<Self>) {
        if self.floating().is_some() {
            return self.land();
        }
        let Some(page) = self.current() else { return };
        self.lift(&page);
        // Something else in front, as the Mac's lifts it beside another tab.
        if self.floating().is_some() && self.pages().len() > 1 && !self.tabs.select_previous_page() {
            self.tabs.select_next_page();
        }
    }

    /// The tab in front changed: a video being watched in the one left floats out.
    pub fn left_tab(self: &Rc<Self>) {
        let front = self.tabs.selected_page();
        let Some(left) = FRONT.with_borrow_mut(|f| f.insert(self.tabs.clone(), front.as_ref().map(|p| p.downgrade()).unwrap_or_default())).and_then(|was| was.upgrade()) else { return };
        if Some(&left) == front.as_ref() || self.floating().is_some() || !self.settings.borrow().floats_on_leave || self.in_pair(&left) || !self.pages().contains(&left) {
            return;
        }
        let Some(view) = self.view(&left) else { return };
        if crate::address::site(&view.uri().unwrap_or_default()).is_some_and(|s| self.settings.borrow().grounded.contains(&s)) {
            return;
        }
        let b = self.clone();
        view.evaluate_javascript(WATCHED, None, None, crate::NO_CANCEL, move |watched| {
            // Still left, and nothing floated meanwhile.
            if watched.is_ok_and(|w| w.to_str() == "true") && b.floating().is_none() && b.tabs.selected_page().as_ref() != Some(&left) && b.pages().contains(&left) {
                b.lift(&left);
            }
        });
    }

    /// The tab's page out into the card.
    fn lift(self: &Rc<Self>, page: &adw::TabPage) {
        if self.in_pair(page) {
            self.leave_split(page);
        }
        let Some(view) = self.ensure_view(page) else { return };
        let Some(holder) = self.tab(page, |t| t.holder.clone()) else { return };
        let Some(area) = self.tabs.ancestor(gtk::Overlay::static_type()).and_downcast::<gtk::Overlay>() else { return };
        holder.set_child(gtk::Widget::NONE);
        // Its tab, meanwhile, says where its page is.
        let back = gtk::Button::builder().label("Put Back").css_classes(["pill", "suggested-action"]).halign(gtk::Align::Center).build();
        let b = self.clone();
        back.connect_clicked(move |_| b.land());
        holder.set_child(Some(&adw::StatusPage::builder().icon_name("view-restore-symbolic").title("Floating").description("This tab's page is in the corner").child(&back).build()));
        let title = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption-heading"]).build();
        page.bind_property("title", &title, "label").sync_create().build();
        let home = gtk::Button::builder().icon_name("view-restore-symbolic").tooltip_text("Back in Its Tab (Ctrl+Shift+P)").css_classes(["flat", "circular"]).build();
        let b = self.clone();
        home.connect_clicked(move |_| b.land());
        let grip = gtk::Image::builder().icon_name("list-drag-handle-symbolic").tooltip_text("Drag to Size").css_classes(["dim-label"]).build();
        let top = gtk::Box::builder().spacing(6).margin_start(6).margin_end(4).margin_top(4).margin_bottom(4).build();
        dragging(&top, &area, "move", |(right, bottom, width, height), dx, dy| (right - dx, bottom - dy, width, height));
        dragging(&grip, &area, "nw-resize", |(right, bottom, width, height), dx, dy| (right, bottom, width - dx, height - dy));
        top.append(&grip);
        top.append(&title);
        top.append(&home);
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).overflow(gtk::Overflow::Hidden).css_classes(["card"]).build();
        card.append(&top);
        view.set_vexpand(true);
        card.append(&view);
        area.add_overlay(&card);
        // At its place and size, whatever size the page would like.
        let placed = card.clone().upcast::<gtk::Widget>();
        let placing = area.connect_get_child_position(move |area, child| {
            let (aw, ah) = (area.width(), area.height());
            let (right, bottom, width, height) = within(PLACE.get(), (aw, ah));
            (child == &placed).then(|| gtk::gdk::Rectangle::new(aw - width - right, ah - height - bottom, width, height))
        });
        FLOAT.set(Some((page.clone(), card.upcast(), placing)));
        view.evaluate_javascript(FILL, None, None, crate::NO_CANCEL, |_| {});
    }

    /// The floating tab, if one is.
    pub fn floating(&self) -> Option<adw::TabPage> {
        FLOAT.with_borrow(|f| f.as_ref().map(|(page, _, _)| page.clone()))
    }

    /// The floating page back in its tab, and that tab in front.
    pub fn land(self: &Rc<Self>) {
        // Another window's card is that window's to land.
        if self.floating().is_none_or(|page| !self.state.borrow().contains_key(&page)) {
            return;
        }
        let Some((page, card)) = take_card() else { return };
        if let Some((holder, Some(view))) = self.tab(&page, |t| (t.holder.clone(), t.view.clone())) {
            if let Some(card) = card.downcast_ref::<gtk::Box>() {
                card.remove(&view);
            }
            view.evaluate_javascript(UNFILL, None, None, crate::NO_CANCEL, |_| {});
            holder.set_child(Some(&view));
            self.tabs.set_selected_page(&page);
        }
    }

    /// Its tab come to the front, or closed: the float ends.
    pub fn float_follows(self: &Rc<Self>, page: &adw::TabPage, closing: bool) {
        if self.floating().as_ref() != Some(page) {
            return;
        }
        if closing {
            take_card();
        } else {
            self.land();
        }
    }
}
