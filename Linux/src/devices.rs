//! The device toolbar (the Mac's DevToolsShared/DeviceToolbar.swift): the tab's page at a phone's or
//! a tablet's size with its user agent, what the page's styles ask about the reader (light or dark,
//! reduced motion), how some readers see, and a location and orientation standing in for the
//! sensors. Each tab has its own; all of it holds only while the toolbar is up.
//!
//! The size is the page view's own, so innerWidth and media queries are the device's; the user
//! agent is a copy of the pages' settings with the device's, the page reloaded so the site sees it.
//! WebKitGTK answers prefers-color-scheme from the desktop for every view at once, so light or dark
//! is done as reduced motion is, by the page's media rules rewritten in Search's own world.
//! Throttling holds each request of the tab's page for a network's latency, or fails them all when
//! offline, in the page's web process (web_request.c), as the Mac's DevTools hold a page's requests;
//! the bandwidth isn't limited: WebKitGTK has no network emulation.
//! The device pixel ratio isn't emulated: WebKit has no way to; page zoom changes
//! window.devicePixelRatio alone, not srcset, image-set() or resolution media queries. The device
//! list is a few of Chrome DevTools' (EmulatedDevices.ts, Copyright The Chromium Authors, BSD-3-Clause).

use crate::{Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::subclass::prelude::ObjectSubclassIsExt;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use webkit::prelude::*;

const TOOLS: &str = "search-device";
const IPHONE: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const IPAD: &str = "Mozilla/5.0 (iPad; CPU OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

/// Title, width, height, pixel ratio (shown only), and an Android model or None for Apple's agent.
const DEVICES: [(&str, i32, i32, f64, Option<&str>); 8] = [
    ("iPhone SE", 375, 667, 2.0, None),
    ("iPhone 16", 393, 852, 3.0, None),
    ("iPhone 16 Pro Max", 440, 956, 3.0, None),
    ("Pixel 9", 412, 924, 2.625, Some("Pixel 9")),
    ("Samsung Galaxy A55", 360, 800, 2.25, Some("SM-A556B")),
    ("Moto G Power", 412, 823, 1.75, Some("moto g power (2022)")),
    ("iPad Mini", 768, 1024, 2.0, None),
    ("iPad Air", 820, 1180, 2.0, None),
];

const SCHEMES: [(&str, &str); 3] = [("none", "No emulation"), ("light", "prefers-color-scheme: light"), ("dark", "prefers-color-scheme: dark")];

/// Name, title, and the CSS filter; the three colour matrices are Machado, Oliveira and
/// Fernandes's (2009) at full severity.
const VISIONS: [(&str, &str, &str, &str); 6] = [
    ("none", "No emulation", "", ""),
    ("blurred", "Blurred vision", "blur(2px)", ""),
    ("protanopia", "Protanopia (no red)", "url(#search-developer-vision)", "0.152286 1.052583 -0.204868 0 0 0.114503 0.786281 0.099216 0 0 -0.003882 -0.048116 1.051998 0 0 0 0 0 1 0"),
    ("deuteranopia", "Deuteranopia (no green)", "url(#search-developer-vision)", "0.367322 0.860646 -0.227968 0 0 0.280085 0.672501 0.047413 0 0 -0.011820 0.042940 0.968881 0 0 0 0 0 1 0"),
    ("tritanopia", "Tritanopia (no blue)", "url(#search-developer-vision)", "1.255528 -0.076749 -0.178779 0 0 -0.078411 0.930809 0.147602 0 0 0.004733 0.691367 0.303900 0 0 0 0 0 1 0"),
    ("achromatopsia", "Achromatopsia (no colour)", "grayscale(1)", ""),
];

const LOCATIONS: [(&str, f64, f64); 7] = [
    ("Berlin", 52.520007, 13.404954),
    ("London", 51.507351, -0.127758),
    ("Mumbai", 19.075984, 72.877656),
    ("San Francisco", 37.774929, -122.419416),
    ("Shanghai", 31.230416, 121.473701),
    ("São Paulo", -23.55052, -46.633309),
    ("Tokyo", 35.689487, 139.691706),
];

/// As Chrome's Sensors names them: alpha, beta, gamma.
const ORIENTATIONS: [(&str, f64, f64, f64); 6] = [
    ("Portrait", 0.0, 90.0, 0.0),
    ("Portrait upside down", 180.0, -90.0, 0.0),
    ("Landscape left", 90.0, 0.0, -90.0),
    ("Landscape right", -90.0, 0.0, 90.0),
    ("Display up", 0.0, 0.0, 0.0),
    ("Display down", 0.0, 180.0, 0.0),
];

/// Chromium's presets, with the latency the Mac's DevTools hold each request for (ms), and whether
/// every request fails.
const NETWORKS: [(&str, u32, bool, &str); 4] = [
    ("Fast 4G", 165, false, "165 ms latency (8.1 Mbps down, 1.35 Mbps up on the device)"),
    ("Slow 4G", 563, false, "562.5 ms latency (1.44 Mbps down, 675 kbps up on the device)"),
    ("3G", 2000, false, "2,000 ms latency (400 kbps down, 400 kbps up on the device)"),
    ("Offline", 0, true, "Every request fails"),
];

const OFFLINE: &str = "<!doctype html><meta charset=utf-8><title>No internet</title><body style=\"font:15px system-ui,sans-serif;margin:15vh 24px;color:#555\"><h1 style=\"font-size:22px;color:#222\">No internet</h1><p>This tab is offline in the device toolbar.</p><p style=\"font-size:12px\">ERR_INTERNET_DISCONNECTED</p>";

const STRINGS: [&str; 6] = ["device", "device-scheme", "device-vision", "device-location", "device-orientation", "device-network"];
const TOGGLES: [&str; 3] = ["device-motion", "device-dark", "device-fonts"];

thread_local! {
    /// The last device and size chosen, for the next tab's toolbar.
    static LAST: RefCell<(String, i32, i32)> = const { RefCell::new((String::new(), 390, 844)) };
}

/// One tab's emulation, and what of it is on the page view now.
#[derive(Clone)]
pub struct Emu {
    /// A device's title, or empty for a size of your own.
    device: String,
    width: i32,
    height: i32,
    landscape: bool,
    scheme: String,
    motion: bool,
    dark: bool,
    fonts: bool,
    vision: String,
    /// A location's title, "unavailable" for none to be found, or empty.
    location: String,
    orientation: String,
    /// A network's title, or empty for no throttling.
    network: String,
    agent_set: Option<String>,
    scripts: Vec<webkit::UserScript>,
    rendered: bool,
    sensed: bool,
}

impl Emu {
    fn new() -> Emu {
        let (device, width, height) = LAST.with_borrow(Clone::clone);
        let none = String::from("none");
        Emu { device, width, height, landscape: false, scheme: none.clone(), motion: false, dark: false, fonts: false, vision: none, location: String::new(), orientation: String::new(), network: String::new(), agent_set: None, scripts: Vec::new(), rendered: false, sensed: false }
    }

    fn emulated(&self) -> Option<&'static (&'static str, i32, i32, f64, Option<&'static str>)> {
        DEVICES.iter().find(|d| d.0 == self.device)
    }

    /// The page's viewport, in CSS pixels.
    fn size(&self) -> (i32, i32) {
        let (w, h) = self.emulated().map_or((self.width, self.height), |d| (d.1, d.2));
        if self.landscape { (h, w) } else { (w, h) }
    }

    fn agent(&self) -> Option<String> {
        let d = self.emulated()?;
        Some(match d.4 {
            Some(model) => format!("Mozilla/5.0 (Linux; Android 14; {model}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Mobile Safari/537.36"),
            None if d.0.starts_with("iPad") => IPAD.into(),
            None => IPHONE.into(),
        })
    }

    fn renders(&self) -> bool {
        self.motion || self.dark || self.fonts || self.scheme != "none" || self.vision != "none"
    }

    /// The rendering script's values; with `on` false, the page's own back.
    fn rendering(&self, on: bool) -> String {
        let vision = VISIONS.iter().find(|v| v.0 == self.vision).unwrap_or(&VISIONS[0]);
        let scheme = if self.dark { "dark" } else { self.scheme.as_str() };
        let v = if on {
            serde_json::json!({"motion": self.motion, "scheme": if scheme == "none" { "" } else { scheme }, "filter": vision.2, "matrix": vision.3, "autoDark": self.dark, "noLocalFonts": self.fonts})
        } else {
            serde_json::json!({"motion": false, "scheme": "", "filter": "", "matrix": "", "autoDark": false, "noLocalFonts": false})
        };
        format!("({})({v});", include_str!("device.js"))
    }

    /// The latency each request is held (ms), and whether every request fails.
    fn throttling(&self) -> (u32, bool) {
        NETWORKS.iter().find(|n| n.0 == self.network).map_or((0, false), |n| (n.1, n.2))
    }

    fn sensing(&self) -> bool {
        !self.location.is_empty() || !self.orientation.is_empty()
    }

    /// The page-world script, with nothing in it but the values set here.
    fn sensors(&self) -> String {
        let position = LOCATIONS.iter().find(|l| l.0 == self.location).map(|l| serde_json::json!({"latitude": l.1, "longitude": l.2, "accuracy": 150}));
        let turn = ORIENTATIONS.iter().find(|o| o.0 == self.orientation).map(|o| serde_json::json!({"alpha": o.1, "beta": o.2, "gamma": o.3}));
        let v = serde_json::json!({"position": position, "unavailable": self.location == "unavailable", "orientation": turn});
        format!("({})({v});", include_str!("sensors.js"))
    }
}

/// The toolbar over the page, showing the tab in front's.
pub struct Bar {
    pub bar: gtk::Box,
    device: gtk::MenuButton,
    width: gtk::SpinButton,
    height: gtk::SpinButton,
    times: gtk::Label,
    size: gtk::Label,
    network: gtk::MenuButton,
}

fn item(menu: &gio::Menu, label: &str, action: &str, target: &str) {
    let item = gio::MenuItem::new(Some(label), None);
    item.set_action_and_target_value(Some(action), Some(&target.to_variant()));
    menu.append_item(&item);
}

impl Bar {
    pub fn new() -> Bar {
        let devices = gio::Menu::new();
        let responsive = gio::Menu::new();
        item(&responsive, "Responsive", "win.device", "");
        devices.append_section(None, &responsive);
        let named = gio::Menu::new();
        for d in DEVICES {
            item(&named, d.0, "win.device", d.0);
        }
        devices.append_section(None, &named);
        let device = gtk::MenuButton::builder().label("Responsive").menu_model(&devices).css_classes(["flat"]).build();
        let field = || gtk::SpinButton::builder().adjustment(&gtk::Adjustment::new(390.0, 50.0, 4096.0, 1.0, 10.0, 0.0)).numeric(true).width_chars(4).valign(gtk::Align::Center).build();
        let (width, height) = (field(), field());
        let times = gtk::Label::builder().label("×").css_classes(["dim-label"]).build();
        let size = gtk::Label::builder().css_classes(["dim-label", "numeric"]).build();
        let rotate = gtk::Button::builder().icon_name("object-rotate-right-symbolic").tooltip_text("Rotate").action_name("win.device-rotate").css_classes(["flat"]).build();

        let rendering = gio::Menu::new();
        let schemes = gio::Menu::new();
        for (name, title) in SCHEMES {
            item(&schemes, title, "win.device-scheme", name);
        }
        rendering.append_section(Some("Color scheme"), &schemes);
        let toggles = gio::Menu::new();
        toggles.append(Some("prefers-reduced-motion: reduce"), Some("win.device-motion"));
        toggles.append(Some("Enable automatic dark mode"), Some("win.device-dark"));
        toggles.append(Some("Disable local fonts"), Some("win.device-fonts"));
        rendering.append_section(None, &toggles);
        let visions = gio::Menu::new();
        for v in VISIONS {
            item(&visions, v.1, "win.device-vision", v.0);
        }
        rendering.append_section(Some("Vision"), &visions);

        let sensors = gio::Menu::new();
        let places = gio::Menu::new();
        item(&places, "No override", "win.device-location", "");
        for l in LOCATIONS {
            item(&places, l.0, "win.device-location", l.0);
        }
        item(&places, "Location unavailable", "win.device-location", "unavailable");
        sensors.append_section(Some("Location"), &places);
        let turns = gio::Menu::new();
        item(&turns, "No override", "win.device-orientation", "");
        for o in ORIENTATIONS {
            item(&turns, o.0, "win.device-orientation", o.0);
        }
        sensors.append_section(Some("Orientation"), &turns);

        let networks = gio::Menu::new();
        item(&networks, "No throttling", "win.device-network", "");
        let presets = gio::Menu::new();
        for n in NETWORKS {
            item(&presets, n.0, "win.device-network", n.0);
        }
        networks.append_section(None, &presets);
        let network = gtk::MenuButton::builder().label("No throttling").menu_model(&networks).css_classes(["flat"]).build();

        let bar = gtk::Box::builder().spacing(6).margin_start(6).margin_end(6).visible(false).css_classes(["toolbar"]).build();
        bar.append(&device);
        bar.append(&width);
        bar.append(&times);
        bar.append(&height);
        bar.append(&size);
        bar.append(&rotate);
        bar.append(&gtk::Box::builder().hexpand(true).build());
        bar.append(&network);
        bar.append(&gtk::MenuButton::builder().label("Rendering").menu_model(&rendering).css_classes(["flat"]).build());
        bar.append(&gtk::MenuButton::builder().label("Sensors").menu_model(&sensors).css_classes(["flat"]).build());
        bar.append(&gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close the Device Toolbar").action_name("win.device-toolbar").css_classes(["flat"]).build());
        Bar { bar, device, width, height, times, size, network }
    }
}

impl Browser {
    pub fn device_actions(self: &Rc<Self>, app: &adw::Application) {
        let toolbar = gio::SimpleAction::new_stateful("device-toolbar", None, &false.to_variant());
        let b = self.clone();
        toolbar.connect_activate(move |_, _| b.device_toggle());
        self.window.add_action(&toolbar);
        app.set_accels_for_action("win.device-toolbar", &["<Ctrl><Alt><Shift>m"]);
        let rotate = gio::SimpleAction::new("device-rotate", None);
        let b = self.clone();
        rotate.connect_activate(move |_, _| b.device_change(|e| e.landscape = !e.landscape));
        self.window.add_action(&rotate);
        for name in STRINGS {
            let action = gio::SimpleAction::new_stateful(name, Some(glib::VariantTy::STRING), &"".to_variant());
            let b = self.clone();
            action.connect_activate(move |_, v| {
                let Some(v) = v.and_then(|v| v.get::<String>()) else { return };
                b.device_change(|e| match name {
                    "device" if v.is_empty() || DEVICES.iter().any(|d| d.0 == v) => e.device = v,
                    "device-scheme" if SCHEMES.iter().any(|s| s.0 == v) => e.scheme = v,
                    "device-vision" if VISIONS.iter().any(|s| s.0 == v) => e.vision = v,
                    "device-location" if v.is_empty() || v == "unavailable" || LOCATIONS.iter().any(|l| l.0 == v) => e.location = v,
                    "device-orientation" if v.is_empty() || ORIENTATIONS.iter().any(|o| o.0 == v) => e.orientation = v,
                    "device-network" if v.is_empty() || NETWORKS.iter().any(|n| n.0 == v) => e.network = v,
                    _ => {}
                });
            });
            self.window.add_action(&action);
        }
        for name in TOGGLES {
            let action = gio::SimpleAction::new_stateful(name, None, &false.to_variant());
            let b = self.clone();
            action.connect_activate(move |_, _| {
                b.device_change(|e| match name {
                    "device-motion" => e.motion = !e.motion,
                    "device-dark" => e.dark = !e.dark,
                    _ => e.fonts = !e.fonts,
                })
            });
            self.window.add_action(&action);
        }
        let b = self.clone();
        self.device_bar.width.connect_value_changed(move |s| {
            let w = s.value_as_int();
            b.device_change(|e| e.width = w);
        });
        let b = self.clone();
        self.device_bar.height.connect_value_changed(move |s| {
            let h = s.value_as_int();
            b.device_change(|e| e.height = h);
        });
        self.device_sync();
    }

    fn device_toggle(self: &Rc<Self>) {
        let Some(page) = self.current() else { return };
        if self.tab(&page, |t| t.device.is_some()) == Some(true) {
            return self.device_off(&page);
        }
        if self.view(&page).is_none() {
            return;
        }
        self.tab(&page, |t| t.device = Some(Emu::new()));
        self.device_apply(&page);
    }

    /// A change to the tab in front's emulation, when its toolbar is up.
    fn device_change(self: &Rc<Self>, change: impl FnOnce(&mut Emu)) {
        let Some(page) = self.current() else { return };
        let changed = self.tab(&page, |t| {
            let e = t.device.as_mut()?;
            change(e);
            Some(())
        });
        if changed.flatten().is_some() {
            self.device_apply(&page);
        }
    }

    /// A recording's viewport (recorder.rs): a size of your own, when the toolbar is up.
    pub fn device_size(self: &Rc<Self>, w: i32, h: i32) {
        self.device_change(|e| {
            e.device.clear();
            e.landscape = false;
            (e.width, e.height) = (w.clamp(50, 4096), h.clamp(50, 4096));
        });
    }

    /// Lighthouse's phone for a Mobile run (lighthouse.rs), Moto G Power upright, when the toolbar
    /// isn't up already; whether it was put up.
    pub fn device_lend(&self) -> bool {
        let Some(page) = self.current() else { return false };
        if self.tab(&page, |t| t.device.is_some()) != Some(false) || self.view(&page).is_none() {
            return false;
        }
        let mut e = Emu::new();
        e.device = "Moto G Power".into();
        self.tab(&page, |t| t.device = Some(e));
        self.device_apply(&page);
        true
    }

    fn device_apply(&self, page: &adw::TabPage) {
        let (Some(view), Some(Some(mut e))) = (self.view(page), self.tab(page, |t| t.device.take())) else { return };
        LAST.with_borrow_mut(|last| *last = (e.device.clone(), e.width, e.height));
        let (w, h) = e.size();
        if let Some(holder) = self.tab(page, |t| t.holder.clone()) {
            holder.set_layout_manager(Some(device_layout(w, h)));
        }
        let agent = e.agent();
        let mut reload = false;
        if agent != e.agent_set {
            match &agent {
                Some(agent) => view.set_settings(&self.settings_with(agent)),
                None => view.set_settings(&self.web_settings),
            }
            e.agent_set = agent;
            reload = true;
        }
        reload |= device_scripts(&view, &mut e, true);
        throttle(&view, e.throttling());
        if reload && view.uri().is_some() {
            view.reload();
        }
        self.tab(page, |t| t.device = Some(e));
        self.device_sync();
    }

    pub fn device_off(&self, page: &adw::TabPage) {
        let Some((Some(mut e), holder)) = self.tab(page, |t| (t.device.take(), t.holder.clone())) else { return };
        holder.set_layout_manager(Some(gtk::BinLayout::new()));
        if let Some(view) = self.view(page) {
            let mut reload = e.agent_set.is_some();
            if reload {
                view.set_settings(&self.web_settings);
            }
            reload |= device_scripts(&view, &mut e, false);
            throttle(&view, (0, false));
            if reload && view.uri().is_some() {
                view.reload();
            }
        }
        self.device_sync();
    }

    /// An offline tab's page is shown as Chrome shows it, at its address: web_request.c cancels
    /// its request, and WebKit, failing nothing, shows about:blank in its place.
    pub fn device_offline_page(self: &Rc<Self>, view: &webkit::WebView) {
        let (b, target) = (Rc::downgrade(self), RefCell::new(String::new()));
        view.connect_load_changed(move |view, event| {
            let offline = b.upgrade().is_some_and(|b| b.state.borrow().values().any(|t| t.view.as_ref() == Some(view) && t.device.as_ref().is_some_and(|e| e.throttling().1)));
            let uri = view.uri().unwrap_or_default();
            match event {
                webkit::LoadEvent::Started => *target.borrow_mut() = uri.to_string(),
                webkit::LoadEvent::Committed if offline && uri == "about:blank" && !matches!(target.borrow().as_str(), "" | "about:blank") => {
                    let (view, to) = (view.clone(), target.take());
                    glib::idle_add_local_once(move || view.load_alternate_html(OFFLINE, &to, None));
                }
                _ => {}
            }
        });
    }
    /// A tab is about to load `url`: its throttling goes ahead of it, since its next site can be
    /// in a new web process, which hasn't heard (web_request.c).
    pub fn device_navigating(&self, view: &webkit::WebView, url: &str) {
        let throttling = self.state.borrow().values().find(|t| t.view.as_ref() == Some(view)).and_then(|t| t.device.as_ref().map(Emu::throttling));
        self.wr_navigating(view, url, throttling.unwrap_or((0, false)));
    }

    /// The pages' settings with another user agent, for one view.
    fn settings_with(&self, agent: &str) -> webkit::Settings {
        let settings = webkit::Settings::new();
        for p in self.web_settings.list_properties().iter() {
            let flags = p.flags();
            if flags.contains(glib::ParamFlags::READWRITE) && !flags.contains(glib::ParamFlags::CONSTRUCT_ONLY) {
                settings.set_property_from_value(p.name(), &self.web_settings.property_value(p.name()));
            }
        }
        settings.set_user_agent(Some(agent));
        crate::framerate::watch(&settings);
        settings
    }

    /// The toolbar and the menus' marks, the tab in front's.
    pub fn device_sync(&self) {
        let e = self.current().and_then(|p| self.tab(&p, |t| t.device.clone()).flatten());
        let bar = &self.device_bar;
        bar.bar.set_visible(e.is_some());
        self.state_of("device-toolbar", e.is_some());
        for name in STRINGS.iter().chain(&TOGGLES).chain(&["device-rotate"]) {
            self.enable(name, e.is_some());
        }
        // A device bigger than the window scrolls rather than growing it.
        if let Some(scroll) = self.tabs.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() {
            let policy = if e.is_some() { gtk::PolicyType::Automatic } else { gtk::PolicyType::Never };
            scroll.set_policy(policy, policy);
        }
        let Some(e) = e else { return };
        for (name, value) in STRINGS.iter().zip([&e.device, &e.scheme, &e.vision, &e.location, &e.orientation, &e.network]) {
            if let Some(action) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_state(&value.to_variant());
            }
        }
        for (name, on) in TOGGLES.iter().zip([e.motion, e.dark, e.fonts]) {
            self.state_of(name, on);
        }
        let device = e.emulated();
        bar.device.set_label(device.map_or("Responsive", |d| d.0));
        for w in [bar.width.upcast_ref::<gtk::Widget>(), bar.times.upcast_ref(), bar.height.upcast_ref()] {
            w.set_visible(device.is_none());
        }
        bar.size.set_visible(device.is_some());
        let (w, h) = e.size();
        bar.size.set_label(&format!("{w} × {h}"));
        bar.size.set_tooltip_text(device.map(|d| format!("Pixel ratio {} on the device; the page keeps this screen's", d.3)).as_deref());
        let network = NETWORKS.iter().find(|n| n.0 == e.network);
        bar.network.set_label(network.map_or("No throttling", |n| n.0));
        bar.network.set_tooltip_text(Some(&format!("{}. This tab's requests are held; the bandwidth isn't limited", network.map_or("No throttling", |n| n.3))));
        bar.width.set_value(e.width as f64);
        bar.height.set_value(e.height as f64);
    }
}

/// The tab's page at exactly the device's size, across the middle at the top: a size request
/// alone leaves WebKit as wide as there is room.
fn device_layout(w: i32, h: i32) -> DeviceLayout {
    let layout: DeviceLayout = glib::Object::new();
    layout.imp().size.set((w, h));
    layout
}

glib::wrapper! {
    pub struct DeviceLayout(ObjectSubclass<imp::DeviceLayout>) @extends gtk::LayoutManager;
}

mod imp {
    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct DeviceLayout {
        pub size: Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DeviceLayout {
        const NAME: &'static str = "SearchDeviceLayout";
        type Type = super::DeviceLayout;
        type ParentType = gtk::LayoutManager;
    }

    impl ObjectImpl for DeviceLayout {}

    impl LayoutManagerImpl for DeviceLayout {
        fn measure(&self, _: &gtk::Widget, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let (w, h) = self.size.get();
            let size = if orientation == gtk::Orientation::Horizontal { w } else { h };
            (size, size, -1, -1)
        }

        fn allocate(&self, holder: &gtk::Widget, width: i32, _: i32, _: i32) {
            let (w, h) = self.size.get();
            if let Some(child) = holder.first_child() {
                let x = ((width - w) / 2).max(0) as f32;
                child.allocate(w, h, -1, Some(gtk::gsk::Transform::new().translate(&gtk::graphene::Point::new(x, 0.0))));
            }
        }
    }
}

/// The page's throttling told to its web process: the latency each request is held, and offline.
fn throttle(view: &webkit::WebView, throttling: (u32, bool)) {
    view.send_message_to_page(&webkit::UserMessage::new("search-throttle", Some(&throttling.to_variant())), NO_CANCEL, |_| {});
}

/// The rendering and sensor scripts put on the view, for its next pages and this one; with `on`
/// false, taken off. Whether the page must load again: what the page's world was given can't be
/// taken back from it.
fn device_scripts(view: &webkit::WebView, e: &mut Emu, on: bool) -> bool {
    let Some(content) = view.user_content_manager() else { return false };
    for script in e.scripts.drain(..) {
        content.remove_script(&script);
    }
    let rendering = e.rendering(on);
    if on && e.renders() {
        let script = webkit::UserScript::for_world(&rendering, webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::End, TOOLS, &[], &[]);
        content.add_script(&script);
        e.scripts.push(script);
    }
    if on || e.rendered {
        view.evaluate_javascript(&rendering, Some(TOOLS), None, NO_CANCEL, |_| {});
    }
    e.rendered = on && e.renders();
    let sensing = on && e.sensing();
    if sensing {
        let sensors = e.sensors();
        let script = webkit::UserScript::new(&sensors, webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, &[], &[]);
        content.add_script(&script);
        e.scripts.push(script);
        view.evaluate_javascript(&sensors, None, None, NO_CANCEL, |_| {});
    }
    let cleared = e.sensed && !sensing;
    e.sensed = sensing;
    cleared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_agents() {
        let mut e = Emu::new();
        e.device = "Pixel 9".into();
        e.landscape = true;
        assert_eq!(e.size(), (924, 412));
        assert!(e.agent().unwrap().contains("Android 14; Pixel 9"));
        e.device = "iPad Air".into();
        assert!(e.agent().unwrap().starts_with("Mozilla/5.0 (iPad"));
        e.device.clear();
        e.landscape = false;
        (e.width, e.height) = (500, 700);
        assert_eq!((e.size(), e.agent()), ((500, 700), None));
        assert!(!e.renders() && !e.sensing());
        assert_eq!(e.throttling(), (0, false));
        e.network = "3G".into();
        assert_eq!(e.throttling(), (2000, false));
        e.network = "Offline".into();
        assert_eq!(e.throttling(), (0, true));
        e.location = "unavailable".into();
        assert!(e.sensors().contains("\"unavailable\":true"));
    }
}
