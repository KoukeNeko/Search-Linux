//! Spaces: named sets of tabs, one shown at a time, as the Mac app's Spaces.swift.

use crate::{store, Browser};
use adw::prelude::*;
use gtk::gio;
use std::rc::Rc;

/// The Mac's space colours, picked to read on a light ground and a dark one; the first is none.
pub const COLOURS: [(&str, (u8, u8, u8)); 6] = [("None", (0, 0, 0)), ("Blue", (66, 133, 245)), ("Green", (51, 168, 115)), ("Orange", (245, 158, 51)), ("Red", (230, 84, 102)), ("Violet", (158, 102, 230))];

thread_local!(static WASH: std::cell::OnceCell<gtk::CssProvider> = const { std::cell::OnceCell::new() });

/// A space's colour washes the tab column and the bars above the page, never the page: faint, as
/// on the Mac (7%, 11% on a dark ground, which swallows more of it), to tell at the edge of the
/// eye which space this is.
fn wash_css() -> String {
    let mut css = String::new();
    for (i, (_, (r, g, b))) in COLOURS.iter().enumerate().skip(1) {
        for (suffix, a) in [("", 0.07), ("-dark", 0.11)] {
            css += &format!("window.space-{i}{suffix} .space-side, window.space-{i}{suffix} .space-bars > .top-bar {{ background-image: image(rgba({r},{g},{b},{a})); }}\n");
        }
    }
    css
}

impl Browser {
    /// The space's colour on the window, as it is now and in the desktop's light or dark.
    pub fn wash(&self) {
        WASH.with(|wash| {
            wash.get_or_init(|| {
                let provider = gtk::CssProvider::new();
                provider.load_from_string(&wash_css());
                gtk::style_context_add_provider_for_display(&gtk::prelude::WidgetExt::display(&self.window),&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
                provider
            });
        });
        for i in 1..COLOURS.len() {
            self.window.remove_css_class(&format!("space-{i}"));
            self.window.remove_css_class(&format!("space-{i}-dark"));
        }
        let colour = self.spaces.borrow().list.get(self.spaces.borrow().current).map_or(0, |s| s.colour);
        if (1..COLOURS.len()).contains(&colour) {
            let dark = if adw::StyleManager::default().is_dark() { "-dark" } else { "" };
            self.window.add_css_class(&format!("space-{colour}{dark}"));
        }
    }

    /// The space's colour as picked from the Spaces menu.
    pub fn colour_space(&self, colour: usize) {
        {
            let mut spaces = self.spaces.borrow_mut();
            let current = spaces.current;
            if let Some(space) = spaces.list.get_mut(current) {
                space.colour = colour.min(COLOURS.len() - 1);
            }
        }
        self.spaces_changed();
    }

    /// The menu of spaces, and the name on the sidebar's button, as they are now.
    pub fn spaces_changed(&self) {
        let spaces = self.spaces.borrow();
        self.spaces_menu.remove_all();
        for (i, space) in spaces.list.iter().enumerate() {
            let item = gio::MenuItem::new(Some(&space.name), None);
            item.set_action_and_target_value(Some("win.space"), Some(&(i as i32).to_variant()));
            if i < 9 {
                item.set_attribute_value("accel", Some(&format!("<Ctrl><Alt>{}", i + 1).to_variant()));
            }
            self.spaces_menu.append_item(&item);
        }
        let name = spaces.list.get(spaces.current).map_or("Search", |s| s.name.as_str()).to_string();
        self.space_button.set_label(&name);
        self.space_button.set_visible(spaces.list.len() > 1);
        let title = if spaces.list.len() > 1 { name.as_str() } else { "Search" };
        // Which profile a window is, as Chrome's title says.
        match store::profile() {
            "" => self.window.set_title(Some(title)),
            profile => self.window.set_title(Some(&format!("{title} — {profile}"))),
        }
        if let Some(action) = self.window.lookup_action("space").and_downcast::<gio::SimpleAction>() {
            action.set_state(&(spaces.current as i32).to_variant());
        }
        if let Some(action) = self.window.lookup_action("space-colour").and_downcast::<gio::SimpleAction>() {
            action.set_state(&(spaces.list.get(spaces.current).map_or(0, |s| s.colour) as i32).to_variant());
        }
        self.enable("delete-space", spaces.list.len() > 1);
        store::write("spaces.json", &*spaces);
        drop(spaces);
        self.wash();
    }

    /// The tabs of another space; this one's are kept for coming back.
    pub fn switch_space(self: &Rc<Self>, to: usize) {
        if to == self.spaces.borrow().current || to >= self.spaces.borrow().list.len() {
            return;
        }
        self.unsplit();
        let now = self.session();
        {
            let mut spaces = self.spaces.borrow_mut();
            let current = spaces.current;
            if let Some(space) = spaces.list.get_mut(current) {
                (space.tabs, space.active) = (now.tabs, now.active);
            }
            spaces.current = to;
        }
        let next = {
            let spaces = self.spaces.borrow();
            let space = &spaces.list[to];
            store::Session { tabs: space.tabs.clone(), active: space.active }
        };
        // Taken away, not closed: they are not in Reopen Closed Tab.
        self.restoring.set(true);
        for page in self.pages() {
            self.tabs.set_page_pinned(&page, false);
            self.tabs.close_page(&page);
        }
        self.restoring.set(false);
        self.open_session(&next);
        if next.tabs.is_empty() || next.active < 0 {
            self.new_tab("", false);
        } else {
            self.selected();
        }
        self.spaces_changed();
        self.save();
    }

    fn name_space(self: &Rc<Self>, heading: &str, name: &str, done: impl Fn(&Rc<Browser>, String) + 'static) {
        let entry = gtk::Entry::builder().text(name).activates_default(true).build();
        let dialog = adw::AlertDialog::builder().heading(heading).extra_child(&entry).focus_widget(&entry).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", "OK")]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("ok"), move |_, _| {
            let name = entry.text().trim().to_string();
            if !name.is_empty() {
                done(&b, name);
            }
        });
        dialog.present(Some(&self.window));
    }

    pub fn new_space(self: &Rc<Self>) {
        let name = format!("Space {}", self.spaces.borrow().list.len() + 1);
        self.name_space("New Space", &name, |b, name| {
            let at = {
                let mut spaces = b.spaces.borrow_mut();
                spaces.list.push(store::Space { name, ..store::Space::default() });
                spaces.list.len() - 1
            };
            b.switch_space(at);
        });
    }

    pub fn rename_space(self: &Rc<Self>) {
        let name = {
            let spaces = self.spaces.borrow();
            spaces.list[spaces.current].name.clone()
        };
        self.name_space("Rename Space", &name, |b, name| {
            {
                let mut spaces = b.spaces.borrow_mut();
                let current = spaces.current;
                spaces.list[current].name = name;
            }
            b.spaces_changed();
        });
    }

    /// A profile's window: its own Search, started if it isn't running; if it is, the desktop
    /// brings it forward. Personal is the one with no --profile.
    pub fn open_profile(&self, name: &str) {
        let name = store::profile_name(name);
        if name == store::profile() {
            return self.window.present();
        }
        let Ok(me) = std::env::current_exe() else { return };
        let mut argv = vec![me.into_os_string()];
        if !name.is_empty() {
            argv.extend(["--profile".into(), name.into()]);
        }
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|a| a.as_os_str()).collect();
        if let Err(trouble) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
            self.toast(&format!("Couldn't open the profile: {trouble}"));
        }
    }

    pub fn new_profile(self: &Rc<Self>) {
        self.name_space("New Profile", "", |b, name| {
            let name = store::profile_name(&name);
            if name.is_empty() || store::profiles().contains(&name) {
                return b.toast("There is a profile of that name");
            }
            store::make_profile(&name);
            b.remake_menubar();
            b.open_profile(&name);
        });
    }

    /// Its tabs close with it; the space before it comes up.
    pub fn delete_space(self: &Rc<Self>) {
        let (name, count) = {
            let spaces = self.spaces.borrow();
            (spaces.list[spaces.current].name.clone(), spaces.list.len())
        };
        if count < 2 {
            return;
        }
        let dialog = adw::AlertDialog::builder().heading(format!("Delete “{name}”?")).body("Its tabs are closed.").build();
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("delete"), move |_, _| {
            let gone = b.spaces.borrow().current;
            let to = if gone == 0 { 1 } else { gone - 1 };
            b.switch_space(to);
            {
                let mut spaces = b.spaces.borrow_mut();
                spaces.list.remove(gone);
                if spaces.current > gone {
                    spaces.current -= 1;
                }
            }
            b.spaces_changed();
        });
        dialog.present(Some(&self.window));
    }
}
