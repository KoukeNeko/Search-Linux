//! A new tab's page of the places you go most, and the bookmarks bar
//! (the Mac app's NewTabView.swift and BookmarksBar.swift).

use crate::{address, store::Bookmark, Browser};
use adw::prelude::*;
use gtk::{gio, pango};
use std::collections::HashMap;

impl Browser {
    /// An empty tab shows your most visited places until it goes somewhere.
    pub fn show_home(&self, page: &adw::TabPage) {
        let Some(holder) = self.tab(page, |t| t.holder.clone()) else { return };
        let mut top: Vec<_> = self.history.borrow().iter().map(|v| (v.count, v.title.clone(), v.url.clone())).collect();
        top.sort_by(|a, b| b.0.cmp(&a.0));
        let tiles = gtk::FlowBox::builder().max_children_per_line(4).min_children_per_line(2).selection_mode(gtk::SelectionMode::None).column_spacing(12).row_spacing(12).homogeneous(true).build();
        let mut sites = Vec::new();
        for (_, title, url) in top {
            let Some(site) = address::site(&url) else { continue };
            if sites.contains(&site) {
                continue;
            }
            sites.push(site.clone());
            let lines = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build();
            lines.append(&gtk::Label::builder().label(if title.is_empty() { &site } else { &title }).ellipsize(pango::EllipsizeMode::End).xalign(0.0).css_classes(["heading"]).build());
            lines.append(&gtk::Label::builder().label(&site).ellipsize(pango::EllipsizeMode::Middle).xalign(0.0).css_classes(["dim-label", "caption"]).build());
            let tile = gtk::Button::builder().child(&lines).css_classes(["card"]).tooltip_text(&url).build();
            tile.set_action_name(Some("win.open-url"));
            tile.set_action_target_value(Some(&url.to_variant()));
            tiles.append(&tile);
            if sites.len() == 8 {
                break;
            }
        }
        if sites.is_empty() {
            return;
        }
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).valign(gtk::Align::Center).margin_top(24).margin_bottom(24).margin_start(24).margin_end(24).build();
        column.append(&gtk::Label::builder().label("Most Visited").xalign(0.0).css_classes(["title-4"]).build());
        column.append(&tiles);
        holder.set_child(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&adw::Clamp::builder().maximum_size(760).child(&column).build()).build()));
    }

    /// The bookmarks outside folders as buttons, then each top folder as a menu.
    pub fn fill_marks_bar(&self, marks: &[Bookmark], folders: &HashMap<String, gio::Menu>) {
        while let Some(child) = self.marks_bar.first_child() {
            self.marks_bar.remove(&child);
        }
        let mut tops: Vec<&String> = folders.keys().filter(|path| !path.contains(" / ")).collect();
        tops.sort();
        for name in tops {
            self.marks_bar.append(&gtk::MenuButton::builder().label(name).menu_model(&folders[name]).css_classes(["flat"]).build());
        }
        for b in marks.iter().filter(|b| b.folder.is_empty()).take(30) {
            let label = gtk::Label::builder().label(if b.title.is_empty() { &b.url } else { &b.title }).ellipsize(pango::EllipsizeMode::End).max_width_chars(18).build();
            let button = gtk::Button::builder().child(&label).tooltip_text(&b.url).css_classes(["flat"]).build();
            button.set_action_name(Some("win.open-url"));
            button.set_action_target_value(Some(&b.url.to_variant()));
            self.marks_bar.append(&button);
        }
    }
}
