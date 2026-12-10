//! Profiles in one window (the Mac's OneWindow.swift), off unless turned on in Settings and only
//! with more than one profile. Each profile is a Search of its own here, as each is a window of
//! its own on the Mac, so its pages never end up under another's sign-ins. Every profile's spaces
//! are in the space menu, profile by profile; choosing one of another profile's brings that
//! profile's Search up at it and puts this one away, kept as it is; a swipe past the first or last
//! space goes on to the profile before or after.
//! shortcut: the window coming up is placed by the desktop, not in this one's frame as the Mac's,
//! since Wayland lets no program place a window; upgrade with a Nekoland protocol if it jars.

use crate::{store, Browser};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;

/// Shared by every profile, as the Mac's preference is: a file beside the profiles.
fn marker() -> std::path::PathBuf {
    store::profile_dir("").join("profiles-in-one-window")
}

pub fn on() -> bool {
    marker().exists() && !store::profiles().is_empty()
}

pub fn set(on: bool) {
    let _ = if on { std::fs::write(marker(), "") } else { std::fs::remove_file(marker()) };
}

/// Another profile's spaces, as it last wrote them.
fn spaces_of(profile: &str) -> store::Spaces {
    std::fs::read(store::profile_dir(profile).join("spaces.json")).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}

fn shown(profile: &str) -> &str {
    if profile.is_empty() { "Personal" } else { profile }
}

/// The profile before (-1) or after (1) this one, in the menu's order; None at either end.
fn beyond(step: i32) -> Option<String> {
    let all = store::all_profiles();
    let at = all.iter().position(|p| p == store::profile())? as i32 + step;
    all.get(usize::try_from(at).ok()?).cloned()
}

impl Browser {
    /// Every other profile's spaces under this one's in the space menu, each profile a section.
    pub fn profile_spaces(&self) {
        self.profiles_menu.remove_all();
        if !on() {
            return;
        }
        for profile in store::all_profiles().iter().filter(|p| *p != store::profile()) {
            let section = gio::Menu::new();
            let spaces = spaces_of(profile);
            // A profile not run yet has one space, its first.
            let names: Vec<String> = if spaces.list.is_empty() { vec![shown(profile).to_string()] } else { spaces.list.iter().map(|s| s.name.clone()).collect() };
            for (i, name) in names.iter().enumerate() {
                let item = gio::MenuItem::new(Some(name), None);
                item.set_action_and_target_value(Some("win.profile-space"), Some(&(profile.as_str(), i as i32).to_variant()));
                section.append_item(&item);
            }
            self.profiles_menu.append_section(Some(shown(profile)), &section);
        }
    }

    /// Other profiles' spaces read again as the window comes up: they change in their own Search.
    pub fn watch_profiles(self: &Rc<Self>) {
        let b = self.clone();
        self.window.connect_is_active_notify(move |w| {
            if w.is_active() {
                b.profile_spaces();
            }
        });
    }

    /// That profile's Search up at that space, and this window put away once it is: hidden, its
    /// pages kept loaded, as the Mac orders its window out. Running, it is asked over the session
    /// bus (its app action "space"); else it starts and is asked once its name is on the bus, its
    /// own files saying which tabs are whose. Shown again, a window comes in front as a new one.
    pub fn go_profile_space(&self, profile: &str, space: i32) {
        let id = store::app_id_for(&base(self), profile);
        let window = self.window.clone();
        let ask = move |bus: &gio::DBusConnection, id: &str| {
            action_group(bus, id).activate_action("space", Some(&space.to_variant()));
            window.set_visible(false);
        };
        if let Some(bus) = running(&id) {
            return ask(&bus, &id);
        }
        let watch: Rc<std::cell::Cell<Option<gio::WatcherId>>> = Rc::default();
        let w = watch.clone();
        watch.set(Some(gio::bus_watch_name(gio::BusType::Session, &id, gio::BusNameWatcherFlags::NONE, move |bus, name, _| {
            ask(&bus, name);
            if let Some(id) = w.take() {
                gio::bus_unwatch_name(id);
            }
        }, |_, _| {})));
        glib::timeout_add_seconds_local_once(60, move || {
            if let Some(id) = watch.take() {
                gio::bus_unwatch_name(id);
            }
        });
        self.open_profile(profile);
    }

    /// The window on screen closing: the other profiles' put away go with it, as the Mac's do.
    pub fn close_tucked(&self) {
        if on() && self.window.is_visible() {
            self.tell_others("tucked-close");
        }
    }

    /// One of the app actions `listen` adds, in every other profile's Search that is running.
    pub fn tell_others(&self, action: &str) {
        for profile in store::all_profiles().iter().filter(|p| *p != store::profile()) {
            let id = store::app_id_for(&base(self), profile);
            if let Some(bus) = running(&id) {
                action_group(&bus, &id).activate_action(action, None);
            }
        }
    }

    /// A swipe past the first space or the last, with profiles in one window: the profile before's
    /// last space or the next one's first. False when there is none, for the swipe to do its own.
    /// Whether another profile's spaces come before (-1) or after (1) this one's (the Mac's
    /// profileBeyond): the spaces don't go round past them.
    pub fn profile_beyond(&self, by: i32) -> bool {
        self.first && on() && beyond(by).is_some()
    }

    pub fn swipe_beyond(&self, by: i32) -> bool {
        let Some(profile) = (self.first && on()).then(|| beyond(by)).flatten() else { return false };
        let last = spaces_of(&profile).list.len().max(1) as i32 - 1;
        self.go_profile_space(&profile, if by > 0 { 0 } else { last });
        true
    }
}

/// The app id without its profile, as it runs (a trial's own id too).
fn base(b: &Browser) -> String {
    b.window.application().and_then(|a| a.application_id()).map(|id| id.split(".Profile_").next().unwrap_or_default().to_string()).unwrap_or_else(|| crate::APP_ID.to_string())
}

/// The session bus, when a Search of that app id is on it.
fn running(id: &str) -> Option<gio::DBusConnection> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let reply = bus.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", Some(&(id,).to_variant()), Some(glib::VariantTy::new("(b)").unwrap()), gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE);
    reply.ok()?.get::<(bool,)>().filter(|r| r.0).map(|_| bus)
}

/// Another Search's app actions, at the path GApplication puts them.
fn action_group(bus: &gio::DBusConnection, id: &str) -> gio::DBusActionGroup {
    gio::DBusActionGroup::get(bus, Some(id), &format!("/{}", id.replace('.', "/").replace('-', "_")))
}

/// The app's actions for other profiles' windows: "space", come up at a space; "tucked-close",
/// close if put away, as the window on screen closes; "untuck", out again if put away, the
/// setting turned off.
pub fn listen(app: &adw::Application, browser: Rc<std::cell::RefCell<Option<Rc<Browser>>>>) {
    let go = gio::SimpleAction::new("space", Some(glib::VariantTy::INT32));
    let b = browser.clone();
    go.connect_activate(move |_, v| {
        let Some(b) = b.borrow().clone() else { return };
        if let Some(i) = v.and_then(|v| v.get::<i32>()) {
            b.switch_space(i.max(0) as usize);
        }
        b.window.present();
    });
    app.add_action(&go);
    for (name, close) in [("tucked-close", true), ("untuck", false)] {
        let action = gio::SimpleAction::new(name, None);
        let b = browser.clone();
        action.connect_activate(move |_, _| {
            let Some(b) = b.borrow().clone().filter(|b| !b.window.is_visible()) else { return };
            if close { b.window.close() } else { b.window.present() }
        });
        app.add_action(&action);
    }
}
