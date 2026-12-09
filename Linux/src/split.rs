//! Split View: two tabs side by side in one window, as the Mac app's Split.swift.
//! Both stay tabs in the list; the one in front is whichever side has the keyboard.

use crate::Browser;
use adw::prelude::*;
use gtk::glib;
use std::rc::Rc;

impl Browser {
    pub fn in_pair(&self, page: &adw::TabPage) -> bool {
        self.pair.borrow().as_ref().is_some_and(|(l, r)| l == page || r == page)
    }

    /// The tab in front and the next one (or a new one), side by side; again, apart.
    pub fn toggle_split(self: &Rc<Self>) {
        if self.pair.borrow().is_some() {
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
        self.split_with(&left, &right);
    }

    pub fn split_with(self: &Rc<Self>, left: &adw::TabPage, right: &adw::TabPage) {
        if left == right {
            return;
        }
        self.unsplit();
        let (Some(a), Some(b)) = (self.ensure_view(left), self.ensure_view(right)) else { return };
        let (Some(home), Some(away)) = (self.tab(left, |t| t.holder.clone()), self.tab(right, |t| t.holder.clone())) else { return };
        home.set_child(gtk::Widget::NONE);
        away.set_child(gtk::Widget::NONE);
        let paned = gtk::Paned::builder().orientation(gtk::Orientation::Horizontal).start_child(&a).end_child(&b).shrink_start_child(false).shrink_end_child(false).wide_handle(true).build();
        home.set_child(Some(&paned));
        let width = home.width();
        if width > 0 {
            paned.set_position(width / 2);
        } else {
            glib::idle_add_local_once(move || paned.set_position(paned.width() / 2));
        }
        self.pair.replace(Some((left.clone(), right.clone())));
        self.right_focus.set(false);
        self.tabs.set_selected_page(left);
        self.selected();
    }

    /// Each tab gets its own page back.
    pub fn unsplit(&self) {
        let Some((left, right)) = self.pair.take() else { return };
        self.right_focus.set(false);
        for page in [&left, &right] {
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
        let right = match &*self.pair.borrow() {
            Some((l, r)) if self.tabs.selected_page().as_ref() == Some(l) && (page == l || page == r) => page == r,
            _ => return,
        };
        if self.right_focus.replace(right) != right {
            self.list.select_row(self.list.row_at_index(self.tabs.page_position(page)).as_ref());
            self.show_address(true);
            self.sync();
            self.ext_tab_selected(page);
        }
    }
}
