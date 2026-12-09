//! Spaces: named sets of tabs, one shown at a time, as the Mac app's Spaces.swift.

use crate::{store, Browser};
use adw::prelude::*;
use gtk::gio;
use std::rc::Rc;

impl Browser {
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
        self.enable("delete-space", spaces.list.len() > 1);
        store::write("spaces.json", &*spaces);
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
