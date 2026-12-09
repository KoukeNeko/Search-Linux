//! Split View: two to four tabs side by side in one window, as the Mac app's Split.swift
//! (`TabSplit.most = 4`). All stay tabs in the list; the one in front is whichever has the keyboard.

use crate::Browser;
use adw::prelude::*;
use gtk::{gdk, glib};
use std::{cell::Cell, rc::Rc};

/// Past four side by side, each is too narrow to read.
const MOST: usize = 4;

thread_local! {
    /// One above the other rather than side by side (Tabs → Split Above and Below).
    static STACKED: Cell<bool> = const { Cell::new(false) };
    /// A tab of the sidebar is being dragged, so a drop on the page means "split with it".
    static DRAGGING: Cell<Option<u32>> = const { Cell::new(None) };
}

/// Whether a tab of the sidebar is being dragged.
pub fn dragging() -> bool {
    DRAGGING.get().is_some()
}

/// The position of the tab dragged, once, as it is dropped.
pub fn take_dragged() -> Option<u32> {
    DRAGGING.take()
}

impl Browser {
    /// Side by side, or one above the other; a split already showing turns at once.
    pub fn toggle_stacked(self: &Rc<Self>) {
        let stacked = !STACKED.get();
        STACKED.set(stacked);
        self.state_of("split-stack", stacked);
        let pages = self.pair.borrow().clone();
        if pages.len() >= 2 {
            self.split_of(pages);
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

    /// The page takes a tab dropped on it, before the web view could take it as text.
    pub fn split_on_drop(self: &Rc<Self>, area: &impl IsA<gtk::Widget>) {
        let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).propagation_phase(gtk::PropagationPhase::Capture).build();
        target.set_types(&[glib::Type::STRING]);
        target.connect_accept(|_, _| DRAGGING.get().is_some());
        let b = self.clone();
        target.connect_drop(move |_, _, _, _| {
            let Some(at) = DRAGGING.take() else { return false };
            let (Some(front), page) = (b.tabs.selected_page(), b.tabs.nth_page(at as i32)) else { return false };
            if page != front {
                b.split_with(&front, &page);
            }
            true
        });
        area.add_controller(target);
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

    /// `page` beside the tab in front: joins its split while there is room, or starts one.
    pub fn split_with(self: &Rc<Self>, front: &adw::TabPage, page: &adw::TabPage) {
        let mut pages = self.pair.borrow().clone();
        if pages.first() != Some(front) || pages.len() >= MOST {
            pages = vec![front.clone()];
        }
        if !pages.contains(page) {
            pages.push(page.clone());
        }
        self.split_of(pages);
    }

    /// A tab leaving the split (closed, say): the others stay side by side while there are two.
    pub fn leave_split(self: &Rc<Self>, page: &adw::TabPage) {
        let rest: Vec<_> = self.pair.borrow().iter().filter(|p| *p != page).cloned().collect();
        self.unsplit();
        if rest.len() >= 2 {
            self.split_of(rest);
        }
    }

    fn split_of(self: &Rc<Self>, pages: Vec<adw::TabPage>) {
        self.unsplit();
        if self.floating().is_some_and(|f| pages.contains(&f)) {
            self.land();
        }
        if pages.len() < 2 {
            return;
        }
        let Some(views) = pages.iter().map(|p| self.ensure_view(p)).collect::<Option<Vec<_>>>() else { return };
        let Some(holders) = pages.iter().map(|p| self.tab(p, |t| t.holder.clone())).collect::<Option<Vec<_>>>() else { return };
        for holder in &holders {
            holder.set_child(gtk::Widget::NONE);
        }
        // Nested from the right: [a | [b | [c | d]]]. Every divider at a 1/n of the whole keeps them even.
        let stacked = STACKED.get();
        let orientation = if stacked { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal };
        let mut inner: gtk::Widget = views[views.len() - 1].clone().upcast();
        let mut paneds = Vec::new();
        for view in views[..views.len() - 1].iter().rev() {
            let paned = gtk::Paned::builder().orientation(orientation).start_child(view).end_child(&inner).shrink_start_child(false).shrink_end_child(false).wide_handle(true).build();
            paneds.push(paned.clone());
            inner = paned.upcast();
        }
        let home = holders[0].clone();
        home.set_child(Some(&inner));
        let n = pages.len() as i32;
        let even = move |length: i32| {
            for paned in &paneds {
                paned.set_position(length / n);
            }
        };
        let home: gtk::Widget = home.upcast();
        let length = move |home: &gtk::Widget| if stacked { home.height() } else { home.width() };
        match length(&home) {
            0 => drop(glib::idle_add_local_once(move || even(length(&home)))),
            whole => even(whole),
        }
        let first = pages[0].clone();
        self.pair.replace(pages);
        self.focus.set(0);
        self.tabs.set_selected_page(&first);
        self.selected();
    }

    /// Each tab gets its own page back.
    pub fn unsplit(&self) {
        let pages = self.pair.take();
        self.focus.set(0);
        for page in &pages {
            let Some((holder, view)) = self.tab(page, |t| (t.holder.clone(), t.view.clone())) else { continue };
            if let Some(view) = view {
                if let Some(paned) = view.parent().and_downcast::<gtk::Paned>() {
                    if paned.start_child().as_ref() == Some(view.upcast_ref()) {
                        paned.set_start_child(gtk::Widget::NONE);
                    } else {
                        paned.set_end_child(gtk::Widget::NONE);
                    }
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
