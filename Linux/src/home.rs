//! A new tab's page of the places you go most, and the bookmarks bar
//! (the Mac app's NewTabView.swift and BookmarksBar.swift).

use crate::{address, store::{Bookmark, Settings}, Browser};
use adw::prelude::*;
use gtk::{gio, glib, pango};
use std::{collections::HashMap, rc::Rc};

/// The Mac app's backgrounds behind a blank tab (HomeTheme.swift): (id, name, from, to, angle);
/// a solid colour and your own picture are the settings' own.
pub const THEMES: [(&str, &str, u32, u32, u32); 8] = [
    ("", "None", 0, 0, 0),
    ("dusk", "Dusk", 0xE9B8A0, 0x8E86B8, 150),
    ("sea", "Sea", 0xBFE0DC, 0x5E8FA8, 160),
    ("peach", "Peach", 0xFBE0C8, 0xF0A58F, 135),
    ("mint", "Mint", 0xDDF0DC, 0x8FC7AA, 140),
    ("mono", "Mono", 0xF1EFEB, 0xB9B5AE, 90),
    ("solid", "Solid colour", 0, 0, 0),
    ("image", "Your picture", 0, 0, 0),
];

thread_local!(static STYLE: std::cell::OnceCell<gtk::CssProvider> = const { std::cell::OnceCell::new() });

/// Each background as a style class, light, and dimmed to .42 for a dark desktop, as on the Mac;
/// under a veil of the plain ground as thick as the intensity is short of 100%.
fn theme_css(s: &Settings) -> String {
    let colour = |c: u32, k: f64| format!("rgb({},{},{})", (f64::from(c >> 16) * k) as u8, (f64::from((c >> 8) & 255) * k) as u8, (f64::from(c & 255) * k) as u8);
    let veil = |dark: bool| {
        let (a, g) = (1.0 - s.home_intensity.clamp(0.0, 1.0), if dark { "36,36,36" } else { "250,250,250" });
        format!("linear-gradient(rgba({g},{a:.2}),rgba({g},{a:.2}))")
    };
    let solid = u32::from_str_radix(s.home_solid.trim_start_matches('#'), 16).unwrap_or(0xE8DFD0);
    let mut css = String::new();
    for (dark, k, suffix) in [(false, 1.0, ""), (true, 0.42, "-dark")] {
        for (id, _, a, b, angle) in THEMES.iter().filter(|t| t.2 != 0) {
            css += &format!(".home-{id}{suffix}{{background-image:{},linear-gradient({angle}deg,{},{});}}", veil(dark), colour(*a, k), colour(*b, k));
        }
        css += &format!(".home-solid{suffix}{{background-image:{},linear-gradient({c},{c});}}", veil(dark), c = colour(solid, k));
        if !s.home_picture.is_empty() {
            let at = gio::File::for_path(&s.home_picture).uri();
            css += &format!(".home-image{suffix}{{background-image:{},url(\"{at}\");background-size:auto,cover;background-position:center;background-repeat:no-repeat;}}", veil(dark));
        }
    }
    css
}

impl Browser {
    /// An empty tab shows your most visited places until it goes somewhere.
    pub fn show_home(&self, page: &adw::TabPage) {
        let Some(holder) = self.tab(page, |t| t.holder.clone()) else { return };
        if let Some(home) = self.home() {
            holder.set_child(Some(&home));
        }
    }

    /// The new tab's page: the places you go most, on the background chosen; None with neither.
    pub fn home(&self) -> Option<gtk::Widget> {
        STYLE.with(|style| {
            style.get_or_init(|| {
                let provider = gtk::CssProvider::new();
                provider.load_from_string(&theme_css(&self.settings.borrow()));
                gtk::style_context_add_provider_for_display(&gtk::prelude::WidgetExt::display(&self.window), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
                provider
            });
        });
        let theme = self.settings.borrow().home_theme.clone();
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
            return None;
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
        Some(home.upcast())
    }

    /// The background as the settings now say, on every new tab open.
    pub fn restyle_home(&self) {
        STYLE.with(|style| {
            if let Some(provider) = style.get() {
                provider.load_from_string(&theme_css(&self.settings.borrow()));
            }
        });
        for page in self.pages() {
            if self.tab(&page, |t| t.url.is_empty() && !t.private && t.view.is_none()) == Some(true) {
                self.show_home(&page);
            }
        }
    }

    /// A picture of yours, copied into Search's folder, behind new tabs.
    pub fn choose_home_picture(self: &Rc<Self>, then: impl Fn(&str) + 'static) {
        let images = gtk::FileFilter::new();
        images.add_mime_type("image/*");
        images.set_name(Some("Pictures"));
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&images);
        let b = self.clone();
        gtk::FileDialog::builder().title("Choose a Picture").modal(true).filters(&filters).build().open(Some(&self.window), crate::NO_CANCEL, move |chosen| {
            let Some(from) = chosen.ok().and_then(|f| f.path()) else { return };
            let folder = crate::store::dir().join("Theme");
            // One picture at a time: the old one goes, so none pile up.
            let _ = std::fs::remove_dir_all(&folder);
            let to = folder.join(format!("home.{}", from.extension().and_then(|e| e.to_str()).unwrap_or("img")));
            if let Err(trouble) = std::fs::create_dir_all(&folder).and_then(|_| std::fs::copy(&from, &to)) {
                return b.toast(&format!("Couldn't keep the picture: {trouble}"));
            }
            let mut s = b.settings.borrow_mut();
            s.home_picture = to.to_string_lossy().into();
            s.home_theme = "image".into();
            drop(s);
            b.save_settings();
            b.restyle_home();
            then(&to.to_string_lossy());
        });
    }

    /// Each top folder as a menu, then the bookmarks outside folders as buttons; what the window's
    /// width can't hold goes into a » at the end, a menu of the rest (the Mac's BookmarksBar), so
    /// the bar never makes the window wider.
    pub fn fill_marks_bar(&self, marks: &[Bookmark], folders: &HashMap<String, gio::Menu>) {
        while let Some(child) = self.marks_bar.first_child() {
            self.marks_bar.remove(&child);
        }
        let row = gtk::Box::builder().spacing(GAP).build();
        // Each one on the bar, and as it is in the »'s menu.
        let mut items: Vec<(gtk::Widget, gio::MenuItem)> = Vec::new();
        let mut tops: Vec<&String> = folders.keys().filter(|path| !path.contains(" / ")).collect();
        tops.sort();
        for name in tops {
            let button = gtk::MenuButton::builder().label(name).menu_model(&folders[name]).css_classes(["flat"]).build();
            items.push((button.upcast(), gio::MenuItem::new_submenu(Some(name), &folders[name])));
        }
        for b in marks.iter().filter(|b| b.folder.is_empty()).take(30) {
            let name = if b.title.is_empty() { &b.url } else { &b.title };
            let label = gtk::Label::builder().label(name).ellipsize(pango::EllipsizeMode::End).max_width_chars(18).build();
            let button = gtk::Button::builder().child(&label).tooltip_text(&b.url).css_classes(["flat"]).build();
            button.set_action_name(Some("win.open-url"));
            button.set_action_target_value(Some(&b.url.to_variant()));
            let item = gio::MenuItem::new(Some(name), None);
            item.set_action_and_target_value(Some("win.open-url"), Some(&b.url.to_variant()));
            items.push((button.upcast(), item));
        }
        for (widget, _) in &items {
            row.append(widget);
        }
        // The row clipped to the bar's width, the » over its end.
        let clip = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).hexpand(true).child(&row).build();
        let rest = gio::Menu::new();
        let more = gtk::MenuButton::builder().child(&gtk::Label::new(Some("»"))).tooltip_text("More Bookmarks").menu_model(&rest).css_classes(["flat"]).halign(gtk::Align::End).visible(false).build();
        let bar = gtk::Overlay::builder().child(&clip).hexpand(true).build();
        bar.add_overlay(&more);
        self.marks_bar.append(&bar);
        // Widths as last measured shown: one hidden measures nothing.
        let widths = std::cell::RefCell::new(vec![0; items.len()]);
        let shown = std::cell::Cell::new(items.len());
        clip.hadjustment().connect_changed(move |adjustment| {
            let mut widths = widths.borrow_mut();
            for ((widget, _), width) in items.iter().zip(widths.iter_mut()) {
                if widget.is_visible() {
                    *width = widget.measure(gtk::Orientation::Horizontal, -1).1;
                }
            }
            let more_width = more.measure(gtk::Orientation::Horizontal, -1).1.max(24) + GAP;
            let fits = fit(&widths, adjustment.page_size() as i32, more_width);
            if fits == shown.replace(fits) {
                return;
            }
            rest.remove_all();
            for (i, (widget, item)) in items.iter().enumerate() {
                if i >= fits {
                    rest.append_item(item);
                }
                // Not while the bar is being laid out.
                let (widget, on) = (widget.clone(), i < fits);
                glib::idle_add_local_once(move || widget.set_visible(on));
            }
            more.set_visible(fits < items.len());
        });
    }
}

/// The space between two on the bookmarks bar.
const GAP: i32 = 2;

/// How many, from the first, the bookmarks bar holds in `room`, given their widths: all of them if
/// they fit, or as many as fit beside the », `more` wide (the Mac's BookmarksBar.fit).
fn fit(widths: &[i32], room: i32, more: i32) -> usize {
    let all = widths.iter().sum::<i32>() + GAP * widths.len().saturating_sub(1) as i32;
    if all <= room {
        return widths.len();
    }
    let mut end = 0;
    for (i, width) in widths.iter().enumerate() {
        end += if i == 0 { 0 } else { GAP } + width;
        if end > room - more {
            return i;
        }
    }
    widths.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_bar_fit() {
        assert_eq!(fit(&[100, 100, 100], 400, 30), 3, "all fit, no »");
        assert_eq!(fit(&[100, 100, 100], 304, 30), 3, "exactly, the gaps counted");
        // 100 + 2 + 100 = 202 fits in 250 - 30; a third doesn't.
        assert_eq!(fit(&[100, 100, 100], 250, 30), 2);
        assert_eq!(fit(&[100, 100, 100], 120, 30), 0, "none beside the »");
        assert_eq!(fit(&[], 0, 30), 0);
    }
}
