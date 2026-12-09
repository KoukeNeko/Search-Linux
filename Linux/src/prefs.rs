//! The settings window (the Mac app's Settings.swift, the parts WebKitGTK can do).

use crate::{address, Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;
use webkit::prelude::*;

impl Browser {
    /// What the settings say, put on what is already open.
    pub fn apply_settings(&self) {
        let s = self.settings.borrow();
        if let Some(cookies) = self.network.cookie_manager() {
            cookies.set_accept_policy(if s.third_party_cookies { webkit::CookieAcceptPolicy::Always } else { webkit::CookieAcceptPolicy::NoThirdParty });
        }
        self.web_settings.set_enable_javascript(s.javascript);
    }

    pub fn downloads_folder(&self) -> std::path::PathBuf {
        let chosen = self.settings.borrow().download_dir.clone();
        if chosen.is_empty() {
            glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"))
        } else {
            chosen.into()
        }
    }

    /// A switch for one setting, saved as soon as it changes.
    fn switch(self: &Rc<Self>, title: &str, subtitle: &str, on: bool, set: impl Fn(&Rc<Browser>, bool) + 'static) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder().title(title).active(on).build();
        if !subtitle.is_empty() {
            row.set_subtitle(subtitle);
        }
        let b = self.clone();
        row.connect_active_notify(move |row| {
            set(&b, row.is_active());
            b.save_settings();
            b.apply_settings();
        });
        row
    }

    fn button_row(title: &str, subtitle: &str, action: &str) -> adw::ActionRow {
        let row = adw::ActionRow::builder().title(title).activatable(true).action_name(action).build();
        if !subtitle.is_empty() {
            row.set_subtitle(subtitle);
        }
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        row
    }

    pub fn show_settings(self: &Rc<Self>) {
        let s = self.settings.borrow();
        let dialog = adw::PreferencesDialog::builder().title("Settings").search_enabled(true).build();
        let group = |title: &str, rows: &[&gtk::Widget]| {
            let group = adw::PreferencesGroup::builder().title(title).build();
            for row in rows {
                group.add(*row);
            }
            group
        };

        // General.
        let names: Vec<&str> = address::ENGINES.iter().map(|e| e.1).collect();
        let engine = adw::ComboRow::builder().title("Search engine").model(&gtk::StringList::new(&names)).build();
        engine.set_selected(address::ENGINES.iter().position(|e| e.0 == s.engine).unwrap_or(0) as u32);
        let b = self.clone();
        engine.connect_selected_notify(move |row| {
            if let Some((id, _, _)) = address::ENGINES.get(row.selected() as usize) {
                ActionGroupExt::activate_action(&b.window, "engine", Some(&id.to_variant()));
            }
        });
        let restore = self.switch("Reopen last time's tabs", "When Search opens", s.restore, |b, on| b.settings.borrow_mut().restore = on);
        let next = self.switch("Open new tabs next to the current one", "", s.new_tab_next, |b, on| b.settings.borrow_mut().new_tab_next = on);
        let sidebar = adw::SwitchRow::builder().title("Show tabs in the sidebar").subtitle("Or across the top").active(!s.tabs_on_top).build();
        let b = self.clone();
        sidebar.connect_active_notify(move |row| {
            if row.is_active() == b.settings.borrow().tabs_on_top {
                ActionGroupExt::activate_action(&b.window, "tabs-in-sidebar", None);
            }
        });
        let folder = adw::ActionRow::builder().title("Save downloads to").subtitle(self.downloads_folder().to_string_lossy()).build();
        let choose = gtk::Button::builder().label("Choose…").valign(gtk::Align::Center).build();
        let (b, f) = (self.clone(), folder.clone());
        choose.connect_clicked(move |_| {
            let (b, f) = (b.clone(), f.clone());
            gtk::FileDialog::builder().title("Save Downloads To").modal(true).initial_folder(&gio::File::for_path(b.downloads_folder())).build().select_folder(Some(&b.window.clone()), NO_CANCEL, move |chosen| {
                if let Some(path) = chosen.ok().and_then(|c| c.path()) {
                    b.settings.borrow_mut().download_dir = path.to_string_lossy().into();
                    b.save_settings();
                    f.set_subtitle(&path.to_string_lossy());
                }
            });
        });
        folder.add_suffix(&choose);
        let general = adw::PreferencesPage::builder().title("General").icon_name("preferences-system-symbolic").build();
        general.add(&group("Search", &[engine.upcast_ref()]));
        general.add(&group("Tabs", &[restore.upcast_ref(), next.upcast_ref(), sidebar.upcast_ref()]));
        general.add(&group("Downloads", &[folder.upcast_ref()]));

        // Privacy.
        let shield = self.switch("Block ads and trackers", "Turn it off for one site from the View menu", s.shield, |b, on| {
            b.settings.borrow_mut().shield = on;
            for page in b.pages() {
                b.tune(&page, None);
            }
            b.sync();
        });
        let cookies = self.switch("Block third-party cookies", "Sites can't follow you from one to another", !s.third_party_cookies, |b, on| b.settings.borrow_mut().third_party_cookies = !on);
        let offer = self.switch("Offer to save passwords", "Kept in your desktop's keyring", s.offer_passwords, |b, on| b.settings.borrow_mut().offer_passwords = on);
        let privacy = adw::PreferencesPage::builder().title("Privacy").icon_name("security-high-symbolic").build();
        privacy.add(&group("Blocking", &[shield.upcast_ref(), cookies.upcast_ref()]));
        privacy.add(&group("Passwords", &[offer.upcast_ref(), Self::button_row("Saved passwords", "", "win.passwords").upcast_ref()]));
        privacy.add(&group("Browsing Data", &[Self::button_row("Clear history…", "", "win.clear-history").upcast_ref(), Self::button_row("Clear browsing data…", "History, cookies, site data and the cache", "win.clear-data").upcast_ref()]));

        // Pages.
        let javascript = self.switch("JavaScript", "Most sites need it", s.javascript, |b, on| b.settings.borrow_mut().javascript = on);
        let zoom = adw::SpinRow::builder().title("Page zoom").subtitle("Percent, for every page").adjustment(&gtk::Adjustment::new((s.zoom * 100.0).round(), 30.0, 300.0, 10.0, 10.0, 0.0)).build();
        let b = self.clone();
        zoom.connect_value_notify(move |row| {
            let zoom = row.value() / 100.0;
            b.settings.borrow_mut().zoom = zoom;
            b.save_settings();
            let views: Vec<_> = b.state.borrow().values().filter_map(|t| t.view.clone()).collect();
            for view in views {
                view.set_zoom_level(zoom);
            }
        });
        const AUTOPLAY: [(&str, &str); 3] = [("allow", "Allow all"), ("no-sound", "Stop media with sound"), ("never", "Never auto-play")];
        let names: Vec<&str> = AUTOPLAY.iter().map(|a| a.1).collect();
        let autoplay = adw::ComboRow::builder().title("Auto-play").subtitle("For pages opened from now on").model(&gtk::StringList::new(&names)).build();
        autoplay.set_selected(AUTOPLAY.iter().position(|a| a.0 == s.autoplay).unwrap_or(1) as u32);
        let b = self.clone();
        autoplay.connect_selected_notify(move |row| {
            if let Some((id, _)) = AUTOPLAY.get(row.selected() as usize) {
                b.settings.borrow_mut().autoplay = id.to_string();
                b.save_settings();
            }
        });
        let pages = adw::PreferencesPage::builder().title("Pages").icon_name("web-browser-symbolic").build();
        pages.add(&group("Content", &[javascript.upcast_ref(), autoplay.upcast_ref(), zoom.upcast_ref()]));
        pages.add(&group("Bookmarks", &[Self::button_row("Import bookmarks…", "From an HTML file any browser exports", "win.import-bookmarks").upcast_ref(), Self::button_row("Export bookmarks…", "", "win.export-bookmarks").upcast_ref()]));
        pages.add(&group("Extensions", &[Self::button_row("Manage extensions…", "", "win.extensions").upcast_ref(), Self::button_row("Chrome Web Store", "", "win.web-store").upcast_ref()]));

        drop(s);
        dialog.add(&general);
        dialog.add(&privacy);
        dialog.add(&pages);
        dialog.present(Some(&self.window));
    }
}
