//! Pages at 120 Hz (the Mac's FrameRate.swift). WebKit holds a page's animations, and the
//! scrolling it draws itself, to about 60 frames a second even on a faster screen: one of its
//! feature flags, PreferPageRenderingUpdatesNear60FPS, on by default in WebKitGTK as in Safari.
//! Settings › Pages › Pages at 120 Hz lifts that hold never (the flag left as WebKit has it), only
//! while no battery is being run on (UPower's OnBattery; none to ask counts as on power, as the
//! Mac's), or always. Every page's settings are handed here as they are made.

use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};

/// Its identifier in WebKitGTK; Safari's list, which the Mac's looks in, has "…Enabled" after it.
const FLAG: &str = "PreferPageRenderingUpdatesNear60FPS";

thread_local! {
    /// WebKit's switch, looked up once; None in a WebKit without it.
    static NEAR60: Option<webkit::Feature> = webkit::Settings::all_features().and_then(|all| (0..all.length()).filter_map(|i| all.get(i)).find(|f| f.identifier().as_deref() == Some(FLAG)));
    static ALL: RefCell<Vec<glib::WeakRef<webkit::Settings>>> = RefCell::default();
    static MODE: RefCell<String> = RefCell::new("never".into());
    static ON_BATTERY: Cell<bool> = const { Cell::new(false) };
    static LISTENING: Cell<bool> = const { Cell::new(false) };
    /// UPower, kept while it is listened to.
    static POWER: RefCell<Option<gio::DBusProxy>> = RefCell::default();
}

/// Whether pages go past 60 now.
fn fast() -> bool {
    MODE.with_borrow(|m| m == "always" || (m == "on-power" && !ON_BATTERY.get()))
}

fn apply(settings: &webkit::Settings) {
    NEAR60.with(|flag| {
        if let Some(flag) = flag {
            // Off past 60; WebKit's own otherwise.
            settings.set_feature_enabled(flag, !fast() && flag.is_default_value());
        }
    });
}

/// A page's settings, before its view is made, and from now on.
pub fn watch(settings: &webkit::Settings) {
    ALL.with_borrow_mut(|all| {
        all.retain(|s| s.upgrade().is_some());
        all.push(settings.downgrade());
    });
    apply(settings);
}

/// What Settings says, for every page.
pub fn set_mode(mode: &str) {
    MODE.replace(mode.to_string());
    if mode == "on-power" {
        listen_power();
    }
    reapply();
}

fn reapply() {
    ALL.with_borrow(|all| all.iter().filter_map(|s| s.upgrade()).for_each(|s| apply(&s)));
}

/// Told when the battery starts or stops being run on, from the first time it matters.
fn listen_power() {
    if LISTENING.replace(true) {
        return;
    }
    gio::DBusProxy::for_bus(gio::BusType::System, gio::DBusProxyFlags::DO_NOT_AUTO_START, None, "org.freedesktop.UPower", "/org/freedesktop/UPower", "org.freedesktop.UPower", None::<&gio::Cancellable>, |proxy| {
        let Ok(proxy) = proxy else { return };
        let read = |p: &gio::DBusProxy| {
            ON_BATTERY.set(p.cached_property("OnBattery").and_then(|v| v.get::<bool>()).unwrap_or(false));
            reapply();
        };
        read(&proxy);
        proxy.connect_local("g-properties-changed", false, move |args| {
            if let Some(p) = args.first().and_then(|a| a.get::<gio::DBusProxy>().ok()) {
                read(&p);
            }
            None
        });
        POWER.replace(Some(proxy));
    });
}
