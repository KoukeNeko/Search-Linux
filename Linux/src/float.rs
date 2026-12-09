//! Float Video (the Mac's Float, `Ctrl+Shift+P`): the tab in front comes out into a small card in
//! the corner of the page, over whatever tab is shown, playing on; its own tab says where it went.
//! Going back to that tab, the card's button or the keys again put it back. Wayland lets no
//! window keep itself above others, so the card stays inside Search's window.
//! shortcut: the card sits bottom right at one size; dragged and sized when asked.

use crate::Browser;
use adw::prelude::*;
use gtk::glib;
use std::{cell::RefCell, rc::Rc};

thread_local! {
    /// The floating tab, its card, and what places the card.
    static FLOAT: RefCell<Option<(adw::TabPage, gtk::Widget, glib::SignalHandlerId)>> = const { RefCell::new(None) };
}

/// The card's size, and its gap from the corner.
const CARD: (i32, i32, i32) = (400, 260, 16);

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
        if self.in_pair(&page) {
            self.leave_split(&page);
        }
        let Some(view) = self.ensure_view(&page) else { return };
        let Some(holder) = self.tab(&page, |t| t.holder.clone()) else { return };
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
        let top = gtk::Box::builder().spacing(6).margin_start(10).margin_end(4).margin_top(4).margin_bottom(4).build();
        top.append(&title);
        top.append(&home);
        let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).overflow(gtk::Overflow::Hidden).css_classes(["card"]).build();
        card.append(&top);
        view.set_vexpand(true);
        card.append(&view);
        area.add_overlay(&card);
        // At its size in the corner, whatever size the page would like.
        let placed = card.clone().upcast::<gtk::Widget>();
        let placing = area.connect_get_child_position(move |area, child| {
            let (width, height, gap) = CARD;
            (child == &placed).then(|| gtk::gdk::Rectangle::new((area.width() - width - gap).max(0), (area.height() - height - gap).max(0), width.min(area.width()), height.min(area.height())))
        });
        FLOAT.set(Some((page.clone(), card.upcast(), placing)));
        // Something else in front, as the Mac's lifts it beside another tab.
        if self.pages().len() > 1 && !self.tabs.select_previous_page() {
            self.tabs.select_next_page();
        }
    }

    /// The floating tab, if one is.
    pub fn floating(&self) -> Option<adw::TabPage> {
        FLOAT.with_borrow(|f| f.as_ref().map(|(page, _, _)| page.clone()))
    }

    /// The floating page back in its tab, and that tab in front.
    pub fn land(self: &Rc<Self>) {
        let Some((page, card)) = take_card() else { return };
        if let Some((holder, Some(view))) = self.tab(&page, |t| (t.holder.clone(), t.view.clone())) {
            if let Some(card) = card.downcast_ref::<gtk::Box>() {
                card.remove(&view);
            }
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
