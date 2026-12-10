//! The address field from any app (the Mac's Launcher and HotKey): a key of your own brings
//! Search's window up with its address field ready, from whichever app is in front. On the Mac a
//! Carbon hot key raises a panel of its own over that app; here a key that reaches Search from
//! every app is the desktop's to give, through the GlobalShortcuts portal (CreateSession, then
//! BindShortcuts, then its Activated signal), and it brings Search's window up with the field, as
//! Ctrl+L there. A desktop whose portal doesn't offer one gives no key, and Settings says so.

use adw::prelude::*;
use gtk::{gio, glib};
use std::{cell::RefCell, rc::Rc};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const ID: &str = "address-field";
/// The Mac's suggestion, ⇧⌘Space, as the desktop's shortcuts are written: the desktop may choose another.
const TRIGGER: &str = "CTRL+SHIFT+space";

const OFF: &str = "A key the desktop gives Search brings its window up with the address field ready, from any app";
const MISSING: &str = "Your desktop doesn't give apps keys of their own (the GlobalShortcuts portal), so there is no key";

#[derive(Default)]
struct Held {
    /// The portal's session while the key is Search's.
    session: Option<String>,
    watch: Option<gio::SignalSubscription>,
    /// What Settings says under the switch, and the row while Settings is open.
    said: String,
    row: Option<glib::WeakRef<adw::SwitchRow>>,
    /// Bumped by each set, so an answer to an earlier one is dropped.
    turn: u32,
}

thread_local!(static HELD: RefCell<Held> = RefCell::default());

/// What Settings says under the switch now.
pub fn said() -> String {
    HELD.with_borrow(|h| if h.said.is_empty() { OFF.to_string() } else { h.said.clone() })
}

/// Settings' switch, told what happens.
pub fn show_in(row: &adw::SwitchRow) {
    row.set_subtitle(&said());
    HELD.with_borrow_mut(|h| h.row = Some(row.downgrade()));
}

fn say(text: &str) {
    let row = HELD.with_borrow_mut(|h| {
        h.said = text.to_string();
        h.row.as_ref().and_then(glib::WeakRef::upgrade)
    });
    if let Some(row) = row {
        row.set_subtitle(text);
    }
}

/// Asks the desktop for the key, or gives it back.
pub fn set(app: &adw::Application, on: bool) {
    let (session, turn) = HELD.with_borrow_mut(|h| {
        h.watch = None;
        h.turn += 1;
        (h.session.take(), h.turn)
    });
    let Some(bus) = app.dbus_connection() else { return say(MISSING) };
    if let Some(session) = session.and_then(|s| glib::variant::ObjectPath::try_from(s).ok()) {
        bus.call(Some(PORTAL), session.as_str(), "org.freedesktop.portal.Session", "Close", None, None, gio::DBusCallFlags::NONE, 3_000, None::<&gio::Cancellable>, |_| {});
    }
    if !on {
        return say(OFF);
    }
    say("Asking the desktop for a key…");
    let current = move || HELD.with_borrow(|h| h.turn) == turn;
    // Offered: the interface answers for its version.
    let (b, app) = (bus.clone(), app.clone());
    bus.call(Some(PORTAL), PATH, "org.freedesktop.DBus.Properties", "Get", Some(&(SHORTCUTS, "version").to_variant()), Some(glib::VariantTy::new("(v)").expect("a type")), gio::DBusCallFlags::NONE, 3_000, None::<&gio::Cancellable>, move |offered| {
        if !current() {
            return;
        }
        if offered.is_err() {
            return say(MISSING);
        }
        let options = glib::VariantDict::new(None);
        options.insert("handle_token", format!("search_session_{turn}"));
        options.insert("session_handle_token", format!("search_{turn}"));
        let bus = b.clone();
        request(&b, "CreateSession", glib::Variant::tuple_from_iter([options.end()]), &format!("search_session_{turn}"), move |made| {
            if !current() {
                return;
            }
            match made.and_then(|r| r.lookup_value("session_handle", None)).and_then(|v| v.str().map(String::from)) {
                Some(session) => bind(&bus, &app, session, turn),
                None => say("The desktop gave no key"),
            }
        });
    });
}

/// The key asked for in the session, and listened for.
fn bind(bus: &gio::DBusConnection, app: &adw::Application, session: String, turn: u32) {
    let Ok(path) = glib::variant::ObjectPath::try_from(session.clone()) else { return say("The desktop gave no key") };
    HELD.with_borrow_mut(|h| h.session = Some(session.clone()));
    let app = app.downgrade();
    let s = session.clone();
    let watch = bus.subscribe_to_signal(Some(PORTAL), Some(SHORTCUTS), Some("Activated"), Some(PATH), None, gio::DBusSignalFlags::NONE, move |signal| {
        let p = signal.parameters;
        if p.n_children() < 4 || p.child_value(0).str() != Some(s.as_str()) || p.child_value(1).str() != Some(ID) {
            return;
        }
        let Some(app) = app.upgrade() else { return };
        let Some(window) = app.active_window().or_else(|| app.windows().into_iter().next()) else { return };
        // The desktop's token lets the window come to the front from another app's.
        if let Some(token) = glib::VariantDict::new(Some(&p.child_value(3))).lookup::<String>("activation_token").ok().flatten() {
            window.set_startup_id(&token);
        }
        window.present();
        let _ = window.activate_action("win.address", None);
    });
    HELD.with_borrow_mut(|h| h.watch = Some(watch));
    let info = glib::VariantDict::new(None);
    info.insert("description", "Open the address field");
    info.insert("preferred_trigger", TRIGGER);
    let shortcuts = glib::Variant::array_from_iter_with_type(glib::VariantTy::new("(sa{sv})").expect("a type"), [glib::Variant::tuple_from_iter([ID.to_variant(), info.end()])]);
    let options = glib::VariantDict::new(None);
    let token = format!("search_bind_{turn}");
    options.insert("handle_token", &token);
    let args = glib::Variant::tuple_from_iter([path.to_variant(), shortcuts, "".to_variant(), options.end()]);
    request(bus, "BindShortcuts", args, &token, move |bound| {
        if HELD.with_borrow(|h| h.turn) != turn {
            return;
        }
        let trigger = bound.and_then(|r| r.lookup_value("shortcuts", None)).and_then(|list| list.iter().find(|s| s.child_value(0).str() == Some(ID))).and_then(|s| glib::VariantDict::new(Some(&s.child_value(1))).lookup::<String>("trigger_description").ok().flatten());
        match trigger {
            Some(t) if !t.is_empty() => say(&format!("{t}, given by the desktop: Search's window comes up with the address field ready")),
            Some(_) => say("Given by the desktop, with no key yet: choose one in the desktop's keyboard settings"),
            None => say("The desktop gave no key"),
        }
    });
}

/// A portal request: its answer comes as the Response signal of a request object named after `token`.
fn request(bus: &gio::DBusConnection, method: &str, args: glib::Variant, token: &str, done: impl FnOnce(Option<glib::VariantDict>) + 'static) {
    let sender = bus.unique_name().map(|n| n.trim_start_matches(':').replace('.', "_")).unwrap_or_default();
    let at = format!("{PATH}/request/{sender}/{token}");
    type Once = Rc<RefCell<Option<Box<dyn FnOnce(Option<glib::VariantDict>)>>>>;
    let done: Once = Rc::new(RefCell::new(Some(Box::new(done))));
    let held: Rc<RefCell<Option<gio::SignalSubscription>>> = Rc::default();
    let (d, h) = (done.clone(), held.clone());
    let watch = bus.subscribe_to_signal(Some(PORTAL), Some("org.freedesktop.portal.Request"), Some("Response"), Some(&at), None, gio::DBusSignalFlags::NONE, move |signal| {
        let ok = signal.parameters.child_value(0).get::<u32>() == Some(0);
        let results = glib::VariantDict::new(Some(&signal.parameters.child_value(1)));
        // Not dropped inside its own callback.
        let h = h.clone();
        glib::idle_add_local_once(move || drop(h.borrow_mut().take()));
        if let Some(done) = d.borrow_mut().take() {
            done(ok.then_some(results));
        }
    });
    held.replace(Some(watch));
    bus.call(Some(PORTAL), PATH, SHORTCUTS, method, Some(&args), Some(glib::VariantTy::new("(o)").expect("a type")), gio::DBusCallFlags::NONE, 10_000, None::<&gio::Cancellable>, move |sent| {
        if sent.is_err() {
            held.borrow_mut().take();
            if let Some(done) = done.borrow_mut().take() {
                done(None);
            }
        }
    });
}
