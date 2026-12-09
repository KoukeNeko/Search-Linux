//! A new tab's page of the places you go most, and the bookmarks bar
//! (the Mac app's NewTabView.swift and BookmarksBar.swift).

use crate::{address, store::Bookmark, Browser};
use adw::prelude::*;
use gtk::{gio, pango};
use std::collections::HashMap;

/// The Mac app's gradients behind a blank tab (HomeTheme.swift): (id, name, from, to, angle).
pub const THEMES: [(&str, &str, u32, u32, u32); 6] = [
    ("", "None", 0, 0, 0),
    ("dusk", "Dusk", 0xE9B8A0, 0x8E86B8, 150),
    ("sea", "Sea", 0xBFE0DC, 0x5E8FA8, 160),
    ("peach", "Peach", 0xFBE0C8, 0xF0A58F, 135),
    ("mint", "Mint", 0xDDF0DC, 0x8FC7AA, 140),
    ("mono", "Mono", 0xF1EFEB, 0xB9B5AE, 90),
];

/// Each gradient as a style class, light, and dimmed to .42 for a dark desktop, as on the Mac.
fn theme_css() -> String {
    let colour = |c: u32, k: f64| format!("rgb({},{},{})", (f64::from(c >> 16) * k) as u8, (f64::from((c >> 8) & 255) * k) as u8, (f64::from(c & 255) * k) as u8);
    THEMES[1..].iter().flat_map(|(id, _, a, b, angle)| [(format!("home-{id}"), 1.0, a, b, angle), (format!("home-{id}-dark"), 0.42, a, b, angle)].map(|(class, k, a, b, angle)| format!(".{class}{{background:linear-gradient({angle}deg,{},{});}}", colour(*a, k), colour(*b, k)))).collect()
}

impl Browser {
    /// An empty tab shows your most visited places until it goes somewhere.
    pub fn show_home(&self, page: &adw::TabPage) {
        thread_local!(static STYLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        if !STYLED.replace(true) {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&theme_css());
            gtk::style_context_add_provider_for_display(&gtk::prelude::WidgetExt::display(&self.window), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let theme = self.settings.borrow().home_theme.clone();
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
        if sites.is_empty() && theme.is_empty() {
            return;
        }
        let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(18).valign(gtk::Align::Center).margin_top(24).margin_bottom(24).margin_start(24).margin_end(24).build();
        if !sites.is_empty() {
            column.append(&gtk::Label::builder().label("Most Visited").xalign(0.0).css_classes(["title-4"]).build());
            column.append(&tiles);
        }
        let home = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&adw::Clamp::builder().maximum_size(760).child(&column).build()).build();
        if !theme.is_empty() {
            let dark = if adw::StyleManager::default().is_dark() { "-dark" } else { "" };
            home.add_css_class(&format!("home-{theme}{dark}"));
        }
        holder.set_child(Some(&home));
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
