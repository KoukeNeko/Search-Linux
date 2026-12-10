//! The settings window (the Mac app's Settings.swift, the parts WebKitGTK can do).

use crate::{address, Browser, Item, NO_CANCEL};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;
use webkit::prelude::*;

/// A site shortcut's address as typed: one written without its scheme (www.youtube.com/…%s) is
/// taken as https, as the field takes a site typed without one (the Mac's Keyword.address, #1654).
fn keyword_address(typed: &str) -> String {
    let typed = typed.trim();
    if typed.contains("://") || !typed.starts_with(char::is_alphanumeric) { typed.to_string() } else { format!("https://{typed}") }
}

#[test]
fn keyword_addresses() {
    assert_eq!(keyword_address(" www.youtube.com/results?search_query=%s"), "https://www.youtube.com/results?search_query=%s");
    assert_eq!(keyword_address("http://a.org/?q=%s"), "http://a.org/?q=%s");
    assert_eq!(keyword_address("/relative?q=%s"), "/relative?q=%s");
}

impl Browser {
    /// What the settings say, put on what is already open.
    pub fn apply_settings(&self) {
        let s = self.settings.borrow();
        // The profile's session and each space's of its own.
        for network in self.every_network() {
            if let Some(cookies) = network.cookie_manager() {
                cookies.set_accept_policy(if s.third_party_cookies { webkit::CookieAcceptPolicy::Always } else { webkit::CookieAcceptPolicy::NoThirdParty });
            }
        }
        self.web_settings.set_enable_javascript(s.javascript);
        crate::framerate::set_mode(&s.fast_pages);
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

    /// A row that opens something of its own when clicked.
    fn open_row(self: &Rc<Self>, title: &str, subtitle: &str, run: impl Fn(&Rc<Browser>) + 'static) -> adw::ActionRow {
        let row = adw::ActionRow::builder().title(title).subtitle(subtitle).activatable(true).build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
        let b = self.clone();
        row.connect_activated(move |_| run(&b));
        row
    }

    /// Lines of text to edit, handed to `then` when saved.
    pub fn text_dialog(self: &Rc<Self>, heading: &str, body: &str, text: &str, then: impl Fn(&Rc<Browser>, String) + 'static) {
        let view = gtk::TextView::builder().monospace(true).wrap_mode(gtk::WrapMode::WordChar).top_margin(8).bottom_margin(8).left_margin(8).right_margin(8).build();
        view.buffer().set_text(text);
        let scroller = gtk::ScrolledWindow::builder().child(&view).min_content_height(220).min_content_width(420).css_classes(["card"]).build();
        let dialog = adw::AlertDialog::builder().heading(heading).body(body).extra_child(&scroller).focus_widget(&view).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("save"), move |_, _| {
            let buffer = view.buffer();
            then(&b, buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string());
        });
        dialog.present(Some(&self.window));
    }

    /// The Mac's custom engine: written once, then chosen as the engine.
    fn edit_custom_engine(self: &Rc<Self>) {
        let now = self.settings.borrow().custom_engine.clone();
        self.text_dialog("Custom Search Engine", "An address with %s where the words go, or {searchTerms} as other browsers write it:\nhttps://search.example.org/?q=%s", &now, |b, text| match address::custom_engine(&text) {
            Some(template) => {
                b.settings.borrow_mut().custom_engine = template;
                ActionGroupExt::activate_action(&b.window, "engine", Some(&"custom".to_variant()));
                b.toast("Searches now go to your engine");
            }
            None => b.toast("That address can't be searched: it needs a site, and %s where the words go"),
        });
    }

    fn edit_filter_lists(self: &Rc<Self>) {
        let lists = self.settings.borrow().filter_lists.join("\n");
        self.text_dialog("Filter Lists", "Addresses of AdBlock-style lists, one a line, such as EasyList. Fetched now and every few days.", &lists, |b, text| {
            b.settings.borrow_mut().filter_lists = text.lines().map(str::trim).filter(|l| l.starts_with("https://")).map(String::from).collect();
            b.save_settings();
            b.update_filter_lists(true);
        });
    }

    fn edit_my_filters(self: &Rc<Self>) {
        let path = crate::store::dir().join("my-filters.txt");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        self.text_dialog("My Filters", "Rules of your own, in AdBlock syntax: ||ads.example^ blocks a host, example.com##.banner hides on a site.", &text, move |b, text| {
            if let Err(trouble) = std::fs::write(&path, text) {
                return b.toast(&format!("Couldn't save your filters: {trouble}"));
            }
            b.prepare_shield();
        });
    }

    /// Your details for forms, as Contacts' "My Card" gives them on the Mac.
    fn edit_me_card(self: &Rc<Self>) {
        let card = self.settings.borrow().me_card.clone();
        self.card_dialog("Your Card", "Offered under a form's boxes, and put in only when you pick it. A second street line goes after a comma.", card, |b, card| {
            b.settings.borrow_mut().me_card = card;
            b.save_settings();
        });
    }

    /// Another address of yours, offered beside your card; an empty one isn't kept.
    pub fn add_address(self: &Rc<Self>) {
        self.card_dialog("Add an Address", "Offered under a form's address boxes beside your card.", crate::store::MeCard::default(), |b, card| {
            if !card.fields().is_empty() {
                b.settings.borrow_mut().addresses.push(card);
                b.save_settings();
            }
        });
    }

    /// The addresses kept: picked, one is edited; removed, it goes.
    pub fn show_addresses(self: &Rc<Self>) {
        let key = |a: &crate::store::MeCard| serde_json::to_string(a).unwrap_or_default();
        self.panel(
            "Saved Addresses",
            "No saved addresses. Settings › Privacy › Add an address… keeps one",
            move |b| b.settings.borrow().addresses.iter().map(|a| Item { title: a.one_line(), subtitle: [a.name.as_str(), a.organization.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "), key: key(a) }).collect(),
            move |b, picked| {
                let Some(at) = b.settings.borrow().addresses.iter().position(|a| key(a) == picked) else { return };
                let card = b.settings.borrow().addresses[at].clone();
                b.card_dialog("Edit Address", "", card, move |b, card| {
                    if let Some(old) = b.settings.borrow_mut().addresses.get_mut(at) {
                        *old = card;
                    }
                    b.save_settings();
                });
            },
            Some(Rc::new(move |b: &Rc<Browser>, gone: &str| {
                b.settings.borrow_mut().addresses.retain(|a| key(a) != gone);
                b.save_settings();
            })),
        );
    }

    /// Name, company, email, phone and address to edit, handed to `done` when saved.
    fn card_dialog(self: &Rc<Self>, heading: &str, body: &str, mut card: crate::store::MeCard, done: impl Fn(&Rc<Browser>, crate::store::MeCard) + 'static) {
        card.street = card.street.replace('\n', ", ");
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        let rows: Vec<adw::EntryRow> = [("Name", &card.name), ("Company", &card.organization), ("Email", &card.email), ("Phone", &card.tel), ("Street", &card.street), ("City", &card.city), ("State or region", &card.region), ("Postal code", &card.postal), ("Country", &card.country)]
            .into_iter()
            .map(|(title, value)| {
                let row = adw::EntryRow::builder().title(title).text(value.as_str()).build();
                list.append(&row);
                row
            })
            .collect();
        let dialog = adw::AlertDialog::builder().heading(heading).body(body).extra_child(&list).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let b = self.clone();
        dialog.connect_response(Some("save"), move |_, _| {
            let text: Vec<String> = rows.iter().map(|r| r.text().trim().to_string()).collect();
            // "1 Main St, Apt 2" is two lines of the street.
            let street = text[4].split(',').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
            done(&b, crate::store::MeCard { name: text[0].clone(), organization: text[1].clone(), email: text[2].clone(), tel: text[3].clone(), street, city: text[5].clone(), region: text[6].clone(), postal: text[7].clone(), country: text[8].clone() });
        });
        dialog.present(Some(&self.window));
    }

    fn edit_keywords(self: &Rc<Self>) {
        let text: String = self.settings.borrow().keywords.iter().map(|(k, t)| format!("{k} {t}\n")).collect();
        self.text_dialog("Keywords", "A word, a space, and an address with %s where the rest goes. \"yt cats\" then searches YouTube:\nyt https://www.youtube.com/results?search_query=%s", &text, |b, text| {
            b.settings.borrow_mut().keywords = text.lines().filter_map(|l| l.trim().split_once(' ')).map(|(k, t)| (k.to_string(), keyword_address(t))).filter(|(_, t)| t.starts_with("http") && t.contains("%s")).collect();
            b.save_settings();
        });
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
        let mut names: Vec<&str> = address::ENGINES.iter().map(|e| e.1).collect();
        names.push("Custom");
        let engine = adw::ComboRow::builder().title("Search engine").model(&gtk::StringList::new(&names)).build();
        let custom_at = address::ENGINES.len();
        engine.set_selected(address::ENGINES.iter().position(|e| e.0 == s.engine).unwrap_or(if s.engine == "custom" { custom_at } else { 0 }) as u32);
        let b = self.clone();
        engine.connect_selected_notify(move |row| {
            let id = address::ENGINES.get(row.selected() as usize).map_or("custom", |e| e.0);
            ActionGroupExt::activate_action(&b.window, "engine", Some(&id.to_variant()));
        });
        let custom = self.open_row("Custom engine…", "Any site's search: an address with %s where the words go", |b| b.edit_custom_engine());
        let restore = self.switch("Reopen last time's tabs", "When Search opens. Off, pinned, grouped and named tabs still come back, and no sign-ins kept for the session", s.restore, |b, on| {
            b.settings.borrow_mut().restore = on;
            crate::session_cookies::set_on(on);
        });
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
        let general = adw::PreferencesPage::builder().name("general").title("General").icon_name("preferences-system-symbolic").build();
        let keywords = self.open_row("Keywords…", "A word before what you type sends it to a site of your choice", |b| b.edit_keywords());
        let sleep = adw::SpinRow::builder().title("Sleep tabs not looked at for").subtitle("Minutes; 0 never. Tabs playing sound stay awake").adjustment(&gtk::Adjustment::new(f64::from(s.sleep_after), 0.0, 1440.0, 5.0, 30.0, 0.0)).build();
        let b = self.clone();
        sleep.connect_value_notify(move |row| {
            b.settings.borrow_mut().sleep_after = row.value() as u32;
            b.save_settings();
        });
        let bar = adw::SwitchRow::builder().title("Show the bookmarks bar").active(s.bookmarks_bar).build();
        let b = self.clone();
        bar.connect_active_notify(move |row| {
            if row.is_active() != b.settings.borrow().bookmarks_bar {
                ActionGroupExt::activate_action(&b.window, "bookmarks-bar", None);
            }
        });
        let names: Vec<&str> = crate::extras::WEBMAIL.iter().map(|w| w.1).collect();
        let mail = adw::ComboRow::builder().title("Email links open in").model(&gtk::StringList::new(&names)).build();
        mail.set_selected(crate::extras::WEBMAIL.iter().position(|w| w.0 == s.webmail).unwrap_or(0) as u32);
        let b = self.clone();
        mail.connect_selected_notify(move |row| {
            if let Some((id, _, _)) = crate::extras::WEBMAIL.get(row.selected() as usize) {
                b.settings.borrow_mut().webmail = id.to_string();
                b.save_settings();
            }
        });
        let suggest = self.switch("Search engine suggestions", "What you type goes to the engine as you type. Never in a private tab", s.suggest, |b, on| b.settings.borrow_mut().suggest = on);
        let commands = self.switch("Commands in the field", "Typing “settings” or “history” and Return opens it; the menus’ commands are offered as you type", s.commands, |b, on| b.settings.borrow_mut().commands = on);
        let autoscroll = self.switch("Scroll with the middle button", "A click of the wheel on a page scrolls towards the pointer, as on Windows", s.autoscroll, |b, on| {
            b.settings.borrow_mut().autoscroll = on;
            b.set_autoscroll(on);
        });
        let single_keys = self.switch("Single-key shortcuts", "On a page: J next tab, K previous, D close, V Split View, / or Space a new search", s.single_keys, |b, on| {
            b.settings.borrow_mut().single_keys = on;
            b.set_single_keys(on);
        });
        let dusk = self.switch("Dark pages", "While the desktop is dark, a page measured light is drawn dark in its own colours. View → Dark Pages on This Site turns a site off. Off, only the sites turned on there", s.dusk_all, |b, on| {
            b.settings.borrow_mut().dusk_all = on;
            b.restyle();
        });
        let peek_stays = self.switch("Peek stays with its tab", "A Shift-clicked link's peek hides behind another tab and is back with its own. Off, another tab puts it away", s.peek_stays, |b, on| b.settings.borrow_mut().peek_stays = on);
        let close_grouped = self.switch("Ctrl+W closes grouped tabs in one press", "Off: Ctrl+W puts the page away and keeps the tab in its group. Reopen a closed tab with Ctrl+Shift+T", s.close_grouped_tabs, |b, on| b.settings.borrow_mut().close_grouped_tabs = on);
        let pulls = self.switch("Show GitHub pull request status on tabs", "An icon beside the title for open, draft, merged or closed pull requests, read from the pull request's header on github.com", s.pull_request_status, |b, on| {
            b.settings.borrow_mut().pull_request_status = on;
            b.pull_requests_shown(on);
        });
        let floats = self.switch("Float videos when you leave their tab", "One you are watching goes on playing in the page's corner", s.floats_on_leave, |b, on| b.settings.borrow_mut().floats_on_leave = on);
        let one_window = self.switch("Profiles in one window", "Every profile's spaces in the space menu; another's brings its window up in this one's stead", crate::onewindow::on(), |b, on| {
            crate::onewindow::set(on);
            b.profile_spaces();
            if !on {
                b.tell_others("untuck");
            }
        });
        one_window.set_visible(!crate::store::profiles().is_empty());
        const CLOSING: [(u32, &str); 5] = [(0, "Never"), (12, "After 12 hours"), (24, "After a day"), (168, "After a week"), (720, "After 30 days")];
        let names: Vec<&str> = CLOSING.iter().map(|c| c.1).collect();
        let closing = adw::ComboRow::builder().title("Close tabs left alone").subtitle("Kept in History → Archived Tabs. Never pinned, renamed or private tabs").model(&gtk::StringList::new(&names)).build();
        closing.set_selected(CLOSING.iter().position(|c| c.0 == s.close_after).unwrap_or(0) as u32);
        let b = self.clone();
        closing.connect_selected_notify(move |row| {
            if let Some((hours, _)) = CLOSING.get(row.selected() as usize) {
                b.settings.borrow_mut().close_after = *hours;
                b.save_settings();
            }
        });
        let names: Vec<&str> = crate::home::THEMES.iter().map(|t| t.1).collect();
        let theme = adw::ComboRow::builder().title("New tab background").model(&gtk::StringList::new(&names)).build();
        theme.set_selected(crate::home::THEMES.iter().position(|t| t.0 == s.home_theme).unwrap_or(0) as u32);
        // The solid colour, the picture and the intensity under it, each shown when it counts.
        let colour = gtk::ColorDialogButton::builder().dialog(&gtk::ColorDialog::builder().with_alpha(false).build()).valign(gtk::Align::Center).build();
        if let Ok(rgba) = gtk::gdk::RGBA::parse(&s.home_solid) {
            colour.set_rgba(&rgba);
        }
        let b = self.clone();
        colour.connect_rgba_notify(move |button| {
            let c = button.rgba();
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            b.settings.borrow_mut().home_solid = format!("#{:02X}{:02X}{:02X}", byte(c.red()), byte(c.green()), byte(c.blue()));
            b.save_settings();
            b.restyle_home();
        });
        let solid = adw::ActionRow::builder().title("Colour").build();
        solid.add_suffix(&colour);
        let named = |path: &str| std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "None chosen".into());
        let picture = self.open_row("Picture…", &named(&s.home_picture), |_| {});
        let (b, p) = (self.clone(), picture.clone());
        picture.connect_activated(move |_| {
            let p = p.clone();
            b.choose_home_picture(move |path| p.set_subtitle(path.rsplit('/').next().unwrap_or(path)));
        });
        let intensity = adw::SpinRow::builder().title("Intensity").subtitle("Percent; less blends it into the plain page").adjustment(&gtk::Adjustment::new((s.home_intensity * 100.0).round(), 0.0, 100.0, 5.0, 10.0, 0.0)).build();
        let b = self.clone();
        intensity.connect_value_notify(move |row| {
            b.settings.borrow_mut().home_intensity = row.value() / 100.0;
            b.save_settings();
            b.restyle_home();
        });
        let shown = |id: &str, solid: &adw::ActionRow, picture: &adw::ActionRow, intensity: &adw::SpinRow| {
            solid.set_visible(id == "solid");
            picture.set_visible(id == "image");
            intensity.set_visible(!id.is_empty());
        };
        shown(&s.home_theme, &solid, &picture, &intensity);
        let b = self.clone();
        let (r1, r2, r3) = (solid.clone(), picture.clone(), intensity.clone());
        theme.connect_selected_notify(move |row| {
            if let Some((id, ..)) = crate::home::THEMES.get(row.selected() as usize) {
                b.settings.borrow_mut().home_theme = id.to_string();
                b.save_settings();
                shown(id, &r1, &r2, &r3);
                b.restyle_home();
            }
        });
        general.add(&group("Search", &[engine.upcast_ref(), custom.upcast_ref(), keywords.upcast_ref(), suggest.upcast_ref(), commands.upcast_ref()]));
        general.add(&group("Tabs", &[restore.upcast_ref(), next.upcast_ref(), sidebar.upcast_ref(), autoscroll.upcast_ref(), single_keys.upcast_ref(), dusk.upcast_ref(), peek_stays.upcast_ref(), close_grouped.upcast_ref(), pulls.upcast_ref(), floats.upcast_ref(), one_window.upcast_ref(), sleep.upcast_ref(), closing.upcast_ref(), bar.upcast_ref(), theme.upcast_ref(), solid.upcast_ref(), picture.upcast_ref(), intensity.upcast_ref()]));
        // The Mac's Arc-style toolbar.
        let site_only = self.switch("Show only the site in the address bar", "searchbrowser.app, with a link before it that copies the whole address, the bar in the page's own colour. A click on it still gives you the whole address to type in", s.site_only_address, |b, on| {
            b.settings.borrow_mut().site_only_address = on;
            b.show_address(true);
            b.split_again();
            if let Some(page) = b.current().filter(|_| on) {
                b.sample_top(&page);
            }
        });
        let pane_bars = self.switch("A toolbar on each page in Split View", "Back, forward, reload, the address and a button to close it over each page", s.pane_toolbars, |b, on| {
            b.settings.borrow_mut().pane_toolbars = on;
            b.split_again();
        });
        general.add(&group("Address Bar", &[site_only.upcast_ref(), pane_bars.upcast_ref()]));
        // Spaces & Pins (the Mac's SpaceSettings and its extras).
        let wrap = self.switch("Wrap spaces at the ends", "Past the last space comes the first, and before the first the last: a swipe, the wheel over the tabs and the mouse's back and forward buttons go round. New Space… still makes one", s.wrap_spaces, |b, on| b.settings.borrow_mut().wrap_spaces = on);
        general.add(&group("Spaces", &[wrap.upcast_ref()]));
        let order = adw::PreferencesGroup::builder().description("The order the space menu, Ctrl+Alt+1–9 and the swipe follow. Each space can be signed in where the others are or start afresh, changed later from its menu").build();
        self.space_list(&order, Rc::default());
        general.add(&order);
        let markdown = self.switch("Preview and edit Markdown files", "Open local .md and .markdown files in a document tab. Edits stay in the tab until you save", s.local_markdown, |b, on| b.settings.borrow_mut().local_markdown = on);
        general.add(&group("Downloads", &[folder.upcast_ref(), mail.upcast_ref(), markdown.upcast_ref()]));
        // Sync (syncing.rs): a folder each computer chooses, carried between them by something else.
        const SYNC_OFF: &str = "Off. Choose the same folder, in Dropbox, Nextcloud, Syncthing or on a shared disk, on each computer: bookmarks and settings follow you";
        let sync = adw::ActionRow::builder().title("Sync through a folder").subtitle(if s.sync_folder.is_empty() { SYNC_OFF } else { &s.sync_folder }).subtitle_lines(3).build();
        let choose = gtk::Button::builder().label("Choose…").valign(gtk::Align::Center).build();
        let stop = gtk::Button::builder().label("Stop").valign(gtk::Align::Center).visible(!s.sync_folder.is_empty()).build();
        let (b, row, st) = (self.clone(), sync.clone(), stop.clone());
        choose.connect_clicked(move |_| {
            let (b, row, st) = (b.clone(), row.clone(), st.clone());
            gtk::FileDialog::builder().title("Sync Through a Folder").modal(true).build().select_folder(Some(&b.window.clone()), NO_CANCEL, move |chosen| {
                if let Some(path) = chosen.ok().and_then(|c| c.path()) {
                    row.set_subtitle(&path.to_string_lossy());
                    st.set_visible(true);
                    b.set_sync_folder(path.to_string_lossy().into());
                }
            });
        });
        let (b, row) = (self.clone(), sync.clone());
        stop.connect_clicked(move |stop| {
            row.set_subtitle(SYNC_OFF);
            stop.set_visible(false);
            b.set_sync_folder(String::new());
        });
        sync.add_suffix(&stop);
        sync.add_suffix(&choose);
        general.add(&group("Sync", &[sync.upcast_ref()]));

        // Privacy.
        let shield = self.switch("Block ads and trackers", "Turn it off for one site from the View menu", s.shield, |b, on| {
            b.settings.borrow_mut().shield = on;
            b.wr_strips(None);
            for page in b.pages() {
                b.tune(&page, None);
            }
            b.sync();
        });
        let cookies = self.switch("Block third-party cookies", "Sites can't follow you from one to another", !s.third_party_cookies, |b, on| b.settings.borrow_mut().third_party_cookies = !on);
        let signal = self.switch("Tell sites not to sell or share your data", "Global Privacy Control, which some laws make a site honour. Pages see it from their next load", s.privacy_signal, |b, on| {
            b.settings.borrow_mut().privacy_signal = on;
            b.set_privacy_signal(on);
        });
        let offer = self.switch("Offer to save passwords", "Kept in your desktop's keyring", s.offer_passwords, |b, on| b.settings.borrow_mut().offer_passwords = on);
        let ask_fill = self.switch("Ask for your password before filling", "Before a saved password goes into a page, once a minute for each site. Nothing is filled until you pick it", s.ask_before_filling, |b, on| b.settings.borrow_mut().ask_before_filling = on);
        let portal = self.switch("Tell when Wi-Fi wants a sign-in", "From what NetworkManager finds", s.captive_portal, |b, on| {
            b.settings.borrow_mut().captive_portal = on;
            b.portal_banner.set_revealed(on && gio::NetworkMonitor::default().connectivity() == gio::NetworkConnectivity::Portal);
        });
        let privacy = adw::PreferencesPage::builder().name("privacy").title("Privacy").icon_name("security-high-symbolic").build();
        let lists = self.open_row("Filter lists…", "AdBlock-style lists added to the built-in one", |b| b.edit_filter_lists());
        let mine = self.open_row("My filters…", "Rules of your own", |b| b.edit_my_filters());
        privacy.add(&group("Blocking", &[shield.upcast_ref(), lists.upcast_ref(), mine.upcast_ref(), cookies.upcast_ref(), signal.upcast_ref(), portal.upcast_ref(), Self::button_row("Site permissions", "Camera, microphone, location and notifications, as you answered sites", "win.site-choices").upcast_ref()]));
        let card = self.open_row("Your card…", "Offered under a form's name, email, phone and address boxes", |b| b.edit_me_card());
        let address = self.open_row("Add an address…", "Another address of yours, offered beside your card", |b| b.add_address());
        let cards = self.switch("Save and fill payment cards", "In the keyring: the number, name and expiry, never the security code. Only on https pages", s.cards, |b, on| b.settings.borrow_mut().cards = on);
        privacy.add(&group("Passwords", &[offer.upcast_ref(), ask_fill.upcast_ref(), card.upcast_ref(), address.upcast_ref(), Self::button_row("Saved addresses", "", "win.addresses").upcast_ref(), cards.upcast_ref(), Self::button_row("Saved cards", "", "win.cards").upcast_ref(), Self::button_row("Saved passwords", "", "win.passwords").upcast_ref(), Self::button_row("Import passwords…", "From a CSV file Chrome, Firefox or a password manager exports", "win.import-passwords").upcast_ref()]));
        let agents = self.switch("Let coding agents use Search", "Each asks you first, then works only in tabs of its own. search-mcp connects them", s.agents, |b, on| {
            b.settings.borrow_mut().agents = on;
            b.agents_listen(on);
        });
        privacy.add(&group("Coding Agents", &[agents.upcast_ref()]));
        // Used only once Apply is pressed, as on the Mac, so a half-typed host never is.
        const MODES: [(&str, &str); 3] = [("", "Off, the desktop's own"), ("http", "HTTP"), ("socks5", "SOCKS5")];
        let names: Vec<&str> = MODES.iter().map(|m| m.1).collect();
        let mode = adw::ComboRow::builder().title("Send everything through a proxy").model(&gtk::StringList::new(&names)).build();
        mode.set_selected(MODES.iter().position(|m| m.0 == s.proxy.mode).unwrap_or(0) as u32);
        let host = adw::EntryRow::builder().title("Host, such as 127.0.0.1").text(s.proxy.host.as_str()).build();
        let port = adw::EntryRow::builder().title("Port, such as 7890").text(s.proxy.port.as_str()).input_purpose(gtk::InputPurpose::Digits).build();
        let user = adw::EntryRow::builder().title("User name, if the proxy asks for one").text(s.proxy.user.as_str()).build();
        let pass = adw::PasswordEntryRow::builder().title("Password, if the proxy asks for one").text(crate::proxy::password()).build();
        let fields: Vec<gtk::Widget> = vec![host.clone().upcast(), port.clone().upcast(), user.clone().upcast(), pass.clone().upcast()];
        let show = move |on: bool| fields.iter().for_each(|f| f.set_visible(on));
        show(mode.selected() != 0);
        mode.connect_selected_notify(move |m| show(m.selected() != 0));
        let apply = gtk::Button::builder().label("Apply").valign(gtk::Align::Center).css_classes(["suggested-action"]).build();
        let proxy = group("Proxy", &[mode.upcast_ref(), host.upcast_ref(), port.upcast_ref(), user.upcast_ref(), pass.upcast_ref()]);
        proxy.set_description(Some("Pages, suggestions, filter lists and extensions; not this computer, .local names or a video call's own traffic. One that can't be reached fails rather than going direct. A password reaches it unencrypted"));
        proxy.set_header_suffix(Some(&apply));
        privacy.add(&proxy);
        let (b, d) = (self.clone(), dialog.clone());
        apply.connect_clicked(move |_| {
            let p = crate::store::Proxy { mode: MODES[mode.selected() as usize % MODES.len()].0.into(), host: host.text().trim().into(), port: port.text().trim().into(), user: user.text().trim().into() };
            b.apply_proxy(p, pass.text().to_string(), &d);
        });
        privacy.add(&group("Browsing Data", &[Self::button_row("Export history…", "Every page, its title and when you last saw it, as Safari's history file (.json)", "win.export-history").upcast_ref(), Self::button_row("Clear history…", "As far back as you choose", "win.clear-history").upcast_ref(), Self::button_row("Clear browsing data…", "History, cookies, site data and the cache", "win.clear-data").upcast_ref()]));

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
        // The Mac's FastPages (framerate.rs).
        const FAST: [(&str, &str); 3] = [("never", "Never"), ("on-power", "On power"), ("always", "Always")];
        let names: Vec<&str> = FAST.iter().map(|f| f.1).collect();
        let fast = adw::ComboRow::builder().title("Pages at 120 Hz").subtitle("Smoother scrolling on screens that can. On power spares the battery").model(&gtk::StringList::new(&names)).build();
        fast.set_selected(FAST.iter().position(|f| f.0 == s.fast_pages).unwrap_or(0) as u32);
        let b = self.clone();
        fast.connect_selected_notify(move |row| {
            if let Some((id, _)) = FAST.get(row.selected() as usize) {
                b.settings.borrow_mut().fast_pages = id.to_string();
                b.save_settings();
                crate::framerate::set_mode(id);
            }
        });
        let pages = adw::PreferencesPage::builder().name("pages").title("Pages").icon_name("web-browser-symbolic").build();
        pages.add(&group("Content", &[javascript.upcast_ref(), autoplay.upcast_ref(), zoom.upcast_ref(), fast.upcast_ref()]));
        pages.add(&group("Bookmarks", &[Self::button_row("Import from another browser…", "Chrome, Chromium, Brave, Edge, Vivaldi, Opera, Firefox and the like on this computer", "win.import-browsers").upcast_ref(), Self::button_row("Import bookmarks…", "From an HTML file any browser exports", "win.import-bookmarks").upcast_ref(), Self::button_row("Export bookmarks…", "", "win.export-bookmarks").upcast_ref()]));
        pages.add(&group("Extensions", &[Self::button_row("Manage extensions…", "", "win.extensions").upcast_ref(), Self::button_row("Chrome Web Store", "", "win.web-store").upcast_ref()]));

        drop(s);
        dialog.add(&general);
        dialog.add(&privacy);
        dialog.add(&pages);
        dialog.add(&self.shortcuts_page());
        dialog.present(Some(&self.window));
    }
}
