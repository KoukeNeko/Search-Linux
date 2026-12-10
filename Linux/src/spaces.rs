//! Spaces: named sets of tabs, one shown at a time, as the Mac app's Spaces.swift.

use crate::{store, Browser};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The Mac's space colours, picked to read on a light ground and a dark one; the first is none.
pub const COLOURS: [(&str, (u8, u8, u8)); 6] = [("None", (0, 0, 0)), ("Blue", (66, 133, 245)), ("Green", (51, 168, 115)), ("Orange", (245, 158, 51)), ("Red", (230, 84, 102)), ("Violet", (158, 102, 230))];

thread_local! {
    static WASH: std::cell::OnceCell<gtk::CssProvider> = const { std::cell::OnceCell::new() };
    /// The gradient of the space in front, made again as it changes.
    static GRADIENT: std::cell::OnceCell<gtk::CssProvider> = const { std::cell::OnceCell::new() };
    /// Where each washed part sits in the window, for the gradient to run across it as one.
    static PLACING: std::cell::OnceCell<(gtk::CssProvider, std::cell::RefCell<String>)> = const { std::cell::OnceCell::new() };
    /// The sessions of spaces with sign-ins of their own, by the space's id, made as their tabs
    /// first need one (the Mac's Spaces.stores); kept, emptied, when a space is signed back in.
    static OWN: RefCell<HashMap<String, webkit::NetworkSession>> = RefCell::default();
}

/// Whether a space keeps sign-ins of its own: signed out of the others, with an id fit to name
/// its folder (one from another computer's sync file is never a path).
fn owns(space: &store::Space) -> bool {
    space.own_sign_ins && !space.id.is_empty() && space.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Where a space with sign-ins of its own keeps its cookies and site data, and its cache: under
/// spaces/ beside the profile's own.
fn own_dirs(data: &Path, cache: &Path, id: &str) -> (PathBuf, PathBuf) {
    (data.join("spaces").join(id), cache.join("spaces").join(id))
}

fn own_history(id: &str) -> String {
    format!("history-space-{id}.json")
}

/// The file a space's visits are kept in: its own when it is signed out of the others, so what is
/// visited there never comes up in another space (the Mac's #758); else the profile's.
pub fn history_file(space: &store::Space) -> String {
    if owns(space) { own_history(&space.id) } else { "history.json".into() }
}

/// Which of a folder's entries no space with sign-ins of its own keeps any more: `spaces/` folders
/// named by id, or with `histories` the history-space-ID.json files.
fn leftovers(names: &[String], own: &[&str], histories: bool) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            let id = if histories { name.strip_prefix("history-space-").and_then(|n| n.strip_suffix(".json")) } else { Some(name.as_str()) };
            id.is_some_and(|id| !own.contains(&id))
        })
        .cloned()
        .collect()
}

/// At launch, before any session holds them: what spaces signed back in with the others, or
/// deleted, left behind, their folders and histories (the Mac's sweep of stores to erase).
pub fn sweep(spaces: &[store::Space]) {
    let own: Vec<&str> = spaces.iter().filter(|s| owns(s)).map(|s| s.id.as_str()).collect();
    let names = |dir: &Path| -> Vec<String> { std::fs::read_dir(dir).map(|all| all.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default() };
    for root in [store::dir().join("spaces"), store::cache_dir().join("spaces")] {
        for gone in leftovers(&names(&root), &own, false) {
            let _ = std::fs::remove_dir_all(root.join(gone));
        }
    }
    for gone in leftovers(&names(&store::dir()), &own, true) {
        let _ = std::fs::remove_file(store::dir().join(gone));
    }
}

/// The gradient of each washed part, the column and the bars above the page, drawn the size of the
/// whole window and moved by where the part is in it: one gradient across the window, as the
/// Mac's. A grain's tile, the first layer, keeps its own size.
fn placing_css(window: (f32, f32), parts: [(&str, (f32, f32)); 2], grain: bool) -> String {
    let size = format!("{:.0}px {:.0}px", window.0, window.1);
    parts
        .iter()
        .map(|(part, (x, y))| {
            let at = format!("{:.0}px {:.0}px", -x, -y);
            let (size, at) = if grain { (format!("auto, {size}"), format!("0 0, {at}")) } else { (size.clone(), at) };
            format!("window.space-gradient {part} {{ background-size: {size}; background-position: {at}; }}\n")
        })
        .collect()
}

/// A space's gradient as CSS, at the plain wash's strength in light and dark, at `angle` and with
/// the grain tile at `grain` over it; nothing unless two or three of its colours are real ones.
/// Mixed in OKLab as the Mac's, each stop as coloured as its ends, so blue to orange doesn't go
/// grey in the middle; twelve stops, close enough that GTK's blending between them doesn't show.
fn gradient_css(gradient: &[(u8, u8, u8)], angle: u16, grain: Option<&str>) -> String {
    let colours: Vec<[f64; 3]> = gradient.iter().take(3).map(|&c| oklab(c)).collect();
    if colours.len() < 2 {
        return String::new();
    }
    const STOPS: usize = 12;
    let grain = grain.map(|path| format!("url(\"file://{path}\"), ")).unwrap_or_default();
    [("", 0.07), (".space-gradient-dark", 0.11)]
        .iter()
        .map(|(dark, a)| {
            let stops: Vec<String> = (0..STOPS)
                .map(|step| {
                    let t = step as f64 / (STOPS - 1) as f64;
                    let (r, g, b) = srgb(along(&colours, t));
                    format!("rgba({r},{g},{b},{a}) {:.1}%", t * 100.0)
                })
                .collect();
            format!("window.space-gradient{dark} .space-side, window.space-gradient{dark} .space-bars > .top-bar {{ background-image: {grain}linear-gradient({angle}deg, {}); }}\n", stops.join(", "))
        })
        .collect()
}

fn linear(c: f64) -> f64 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn gamma(c: f64) -> f64 {
    if c <= 0.003_130_8 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// "#rrggbb" as its three channels.
fn hex(colour: &str) -> Option<(u8, u8, u8)> {
    let digits = colour.strip_prefix('#').filter(|d| d.len() == 6 && d.is_ascii())?;
    let channel = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    Some((channel(0)?, channel(2)?, channel(4)?))
}

/// A space's gradient stops: its own colours where it has two or more, else those of the five it names.
fn stops(space: &store::Space) -> Vec<(u8, u8, u8)> {
    let own: Vec<(u8, u8, u8)> = space.gradient_colours.iter().filter_map(|c| hex(c)).collect();
    if own.len() >= 2 {
        return own;
    }
    space.gradient.iter().filter(|&&i| (1..COLOURS.len()).contains(&i)).map(|&i| COLOURS[i].1).collect()
}

/// sRGB to OKLab (Björn Ottosson's).
fn oklab((r, g, b): (u8, u8, u8)) -> [f64; 3] {
    let [r, g, b] = [r, g, b].map(|c| linear(f64::from(c) / 255.0));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s, 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s, 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s]
}

fn srgb([lightness, a, b]: [f64; 3]) -> (u8, u8, u8) {
    let l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s = (lightness - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
    let channel = |c: f64| (gamma(c.clamp(0.0, 1.0)) * 255.0).round() as u8;
    (channel(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s), channel(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s), channel(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s))
}

/// The colour `t` of the way along, 0 to 1: mixed in OKLab between its two neighbours, its
/// chroma that of the neighbours mixed, so the middle keeps their colour.
fn along(colours: &[[f64; 3]], t: f64) -> [f64; 3] {
    let spans = (colours.len() - 1) as f64;
    let at = (t * spans).min(spans - 1e-9).max(0.0);
    let (from, to, k) = (colours[at as usize], colours[at as usize + 1], at.fract());
    let mix = |x: f64, y: f64| x + (y - x) * k;
    let (a, b) = (mix(from[1], to[1]), mix(from[2], to[2]));
    let chroma = mix(from[1].hypot(from[2]), to[1].hypot(to[2]));
    let scale = if a.hypot(b) > 1e-6 { chroma / a.hypot(b) } else { 1.0 };
    [mix(from[0], to[0]), a * scale, b * scale]
}

/// A small tile of still noise, made once, for a gradient with a grain.
fn grain_tile() -> Option<String> {
    let path = store::dir().join("grain.png");
    if !path.exists() {
        const SIDE: usize = 96;
        let mut seed: u32 = 0x9e37_79b9;
        let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
        for _ in 0..SIDE * SIDE {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            // Black or white specks, a few percent at most.
            let shade = if seed & 1 == 0 { 0 } else { 255 };
            pixels.extend_from_slice(&[shade, shade, shade, (seed >> 8) as u8 % 14]);
        }
        let texture = gtk::gdk::MemoryTexture::new(SIDE as i32, SIDE as i32, gtk::gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from(&pixels), SIDE * 4);
        texture.save_to_png(&path).ok()?;
    }
    path.to_str().map(String::from)
}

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

/// What was typed as a site a space keeps (the Mac's SpaceRoutes): "https://www.Notion.so/x",
/// "notion.so" and "*.notion.so" are all notion.so; None for anything that isn't a host.
pub fn site(typed: &str) -> Option<String> {
    let text = typed.trim().to_lowercase();
    let text = text.strip_prefix("*.").unwrap_or(&text);
    if text.is_empty() {
        return None;
    }
    let text = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    clean(&gtk::glib::Uri::parse(&text, gtk::glib::UriFlags::NONE).ok()?.host()?)
}

fn clean(host: &str) -> Option<String> {
    let host = host.to_lowercase();
    let host = host.trim_matches(['[', ']']).trim_end_matches('.');
    let host = host.strip_prefix("www.").filter(|h| h.contains('.')).unwrap_or(host);
    if host.is_empty() || host.len() > 253 || !host.chars().all(|c| c.is_alphanumeric() || "-.:".contains(c)) {
        return None;
    }
    // An IPv6 address as it is; a name has no empty label, and one with no dot is only localhost.
    (host.contains(':') || (host.split('.').all(|l| !l.is_empty()) && (host.contains('.') || host == "localhost"))).then(|| host.to_string())
}

/// The space an http(s) address goes to: the one whose site is its host or a domain of it,
/// the longest such site when more than one is.
pub fn space_for(url: &str, spaces: &[store::Space]) -> Option<usize> {
    let uri = gtk::glib::Uri::parse(url, gtk::glib::UriFlags::NONE).ok()?;
    if !matches!(uri.scheme().as_str(), "http" | "https") {
        return None;
    }
    let host = clean(&uri.host()?)?;
    let sites = spaces.iter().enumerate().flat_map(|(i, s)| s.sites.iter().map(move |site| (i, site)));
    sites.filter(|(_, site)| host == **site || (!host.contains(':') && host.ends_with(&format!(".{site}")))).max_by_key(|(_, site)| site.len()).map(|(i, _)| i)
}

/// A trackpad stroke over the tabs (the Mac's SpaceSwipe): the rows follow the fingers sideways,
/// clearly more sideways than up or down, and the space beside comes in when they lift this far
/// along; short of it the rows go back. A stroke that turns up or down starts again, so scrolling
/// the tabs stays.
#[derive(Default)]
struct Stroke {
    sideways: f64,
}

impl Stroke {
    const FAR: f64 = 60.0;

    /// Whether the stroke is going sideways, its rows to be moved.
    fn moved(&mut self, dx: f64, dy: f64) -> bool {
        if dx == 0.0 && dy == 0.0 {
            return self.sideways != 0.0;
        }
        if dy.abs() * 2.0 >= dx.abs() {
            self.sideways = 0.0;
            return false;
        }
        self.sideways += dx;
        true
    }

    /// The space to go to as the fingers lift: one on, one back, or none.
    fn lifted(&self) -> Option<i32> {
        (self.sideways.abs() >= Self::FAR).then_some(if self.sideways > 0.0 { 1 } else { -1 })
    }
}

/// The column's rows moved sideways by this much and faded with it, as they follow a stroke.
fn rows_moved(by: f64, width: f64) {
    thread_local!(static ROWS: gtk::CssProvider = {
        let p = gtk::CssProvider::new();
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        p
    });
    let fade = 1.0 - 0.6 * (by.abs() / width.max(1.0)).min(1.0);
    ROWS.with(|p| p.load_from_string(&format!(".space-rows {{ transform: translateX({by:.1}px); opacity: {fade:.3}; }}")));
}

/// The space a step from `at` among `count` going round the ends, the Mac's spaceIndex with
/// spacesWrap on: only with more than one.
fn round(at: i32, by: i32, count: i32) -> Option<i32> {
    (count > 1).then(|| (at + by).rem_euclid(count))
}

/// Where the space in front is once the one at `from` is moved to `to` (the Mac's moveSpace).
fn front_after_move(front: usize, from: usize, to: usize) -> usize {
    if front == from {
        to
    } else if from < front && to >= front {
        front - 1
    } else if from > front && to <= front {
        front + 1
    } else {
        front
    }
}

impl Browser {
    /// The space before or after this one. Past the last, a new one is made in place, as on the
    /// Mac, unless the last is still empty: a wheel spun on doesn't make a row of empty spaces.
    /// With Wrap spaces at the ends, past the last is the first and before the first the last,
    /// as long as no other profile's spaces come next (the Mac's spacesWrap).
    fn step_space(self: &Rc<Self>, by: i32) {
        let (now, count) = (self.spaces.borrow().current as i32, self.spaces.borrow().list.len() as i32);
        let wraps = self.settings.borrow().wrap_spaces && !self.profile_beyond(-1) && !self.profile_beyond(1);
        if (0..count).contains(&(now + by)) {
            self.switch_space((now + by) as usize);
        } else if let Some(to) = round(now, by, count).filter(|_| wraps) {
            self.switch_space(to as usize);
        } else if self.swipe_beyond(by) {
            // On to the profile before or after, with profiles in one window (onewindow.rs).
        } else if now + by == count && self.state.borrow().values().any(|t| !t.url.is_empty()) {
            let at = {
                let mut spaces = self.spaces.borrow_mut();
                let name = format!("Space {}", spaces.list.len() + 1);
                spaces.list.push(store::Space { name, ..store::Space::default() });
                spaces.list.len() - 1
            };
            self.switch_space(at);
        }
    }

    /// Paging through spaces over the tab column: two fingers sideways, a mouse wheel tilted
    /// sideways a notch a space, and the mouse's back and forward buttons.
    pub fn swipe_spaces(self: &Rc<Self>, side: &impl IsA<gtk::Widget>) {
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        // Only the first window switches spaces; its rows alone follow (the class is the window's).
        if self.first {
            self.list.add_css_class("space-rows");
        }
        let stroke = Rc::new(std::cell::RefCell::new(Stroke::default()));
        let settle: Rc<std::cell::RefCell<Option<adw::TimedAnimation>>> = Rc::default();
        let (s, a) = (stroke.clone(), settle.clone());
        scroll.connect_scroll_begin(move |_| {
            *s.borrow_mut() = Stroke::default();
            if let Some(a) = a.borrow_mut().take() {
                a.skip();
            }
        });
        let (s, b, a) = (stroke.clone(), self.clone(), settle.clone());
        scroll.connect_scroll_end(move |_| {
            let (pulled, step) = { let s = s.borrow(); (s.sideways, s.lifted()) };
            *s.borrow_mut() = Stroke::default();
            if pulled == 0.0 || !b.first {
                return;
            }
            let width = b.list.width() as f64;
            let was = b.spaces.borrow().current;
            if let Some(by) = step {
                b.step_space(by);
            }
            // The new space's rows come in from the side the fingers came from; else they go back.
            let from = if b.spaces.borrow().current != was { width * 0.4 * pulled.signum() } else { -pulled.clamp(-width, width) };
            let target = adw::CallbackAnimationTarget::new(move |x| rows_moved(x, width));
            let anim = adw::TimedAnimation::builder().widget(&b.list).value_from(from).value_to(0.0).duration(220).easing(adw::Easing::EaseOutCubic).target(&target).build();
            anim.play();
            *a.borrow_mut() = Some(anim);
        });
        let b = self.clone();
        scroll.connect_scroll(move |c, dx, dy| {
            if c.unit() == gtk::gdk::ScrollUnit::Wheel {
                // Shift turns a wheel sideways, as everywhere on Linux.
                let (dx, dy) = if c.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK) { (dy, 0.0) } else { (dx, dy) };
                if dx.abs() > dy.abs() {
                    b.step_space(if dx > 0.0 { 1 } else { -1 });
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            let before = stroke.borrow().sideways;
            let sideways = stroke.borrow_mut().moved(dx, dy);
            // Scrolling the tabs up and down leaves the rows' style alone.
            if b.first && (sideways || before != 0.0) {
                let width = b.list.width() as f64;
                rows_moved(-stroke.borrow().sideways.clamp(-width, width), width);
            }
            if sideways { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        side.add_controller(scroll);
        let buttons = gtk::GestureClick::builder().button(0).build();
        let b = self.clone();
        buttons.connect_pressed(move |g, _, _, _| match g.current_button() {
            8 => b.step_space(-1),
            9 => b.step_space(1),
            _ => {}
        });
        side.add_controller(buttons);
    }

    /// The session this window's tabs are made in: the space in front's own, for one signed out
    /// of the others, else the profile's. Only the first window's tabs are a space's.
    pub fn space_network(self: &Rc<Self>) -> webkit::NetworkSession {
        let own = self.first.then(|| self.spaces.borrow().list.get(self.spaces.borrow().current).filter(|s| owns(s)).map(|s| s.id.clone())).flatten();
        own.map_or_else(|| self.network.clone(), |id| self.own_network(&id))
    }

    fn own_network(self: &Rc<Self>, id: &str) -> webkit::NetworkSession {
        if let Some(made) = OWN.with_borrow(|own| own.get(id).cloned()) {
            return made;
        }
        let (data, cache) = own_dirs(&store::dir(), &store::cache_dir(), id);
        let made = crate::network_at(&data, &cache);
        self.watch_downloads(&made, false);
        OWN.with_borrow_mut(|own| own.insert(id.to_string(), made.clone()));
        // Settings' cookie policy, as the profile's has it.
        self.apply_settings();
        made
    }

    /// The profile's session and each space's own made so far.
    pub fn every_network(&self) -> Vec<webkit::NetworkSession> {
        std::iter::once(self.network.clone()).chain(OWN.with_borrow(|own| own.values().cloned().collect::<Vec<_>>())).collect()
    }

    /// The file the history in use is kept in: the space in front's.
    pub fn history_file(&self) -> String {
        let spaces = self.spaces.borrow();
        spaces.list.get(spaces.current).map_or_else(|| "history.json".into(), history_file)
    }

    /// The profile's spaces' other histories that are there.
    pub fn other_history_files(&self) -> Vec<String> {
        let here = self.history_file();
        let mut files: Vec<String> = self.spaces.borrow().list.iter().map(history_file).filter(|f| *f != here && store::dir().join(f).exists()).collect();
        files.sort();
        files.dedup();
        files
    }

    /// The history in use follows the space in front: what it held written to `was`, the new one's read.
    fn history_follows(&self, was: &str) {
        let now = self.history_file();
        if now != was {
            store::write(was, &*self.history.borrow());
            self.history.replace(store::read(&now));
            self.history_changed.set(false);
        }
    }

    /// Spaces › Sign-ins, after saying what follows (the Mac's askSpaceSignIns): its tabs reopen,
    /// and what it kept alone goes when it joins the others. The first space stays signed in, with
    /// the sign-ins Search had before spaces.
    pub fn ask_space_sign_ins(self: &Rc<Self>, shared: bool) {
        if !self.first {
            return self.toast("Spaces are switched in the first window");
        }
        let (at, name, own) = {
            let spaces = self.spaces.borrow();
            let space = &spaces.list[spaces.current];
            (spaces.current, space.name.clone(), owns(space))
        };
        if own != shared {
            return;
        }
        if at == 0 && !shared {
            let dialog = adw::AlertDialog::builder().heading(format!("“{name}” Stays Signed In")).body("It is the first space, where Search keeps the sign-ins it had before spaces. Make a space of its own to start signed out, with its own cookies.").build();
            dialog.add_response("ok", "OK");
            return dialog.present(Some(&self.window));
        }
        let (heading, body, go) = if shared {
            (format!("Sign “{name}” In?"), "Its tabs reopen signed in where your other spaces are. The cookies, sign-ins and history it kept alone are erased from this computer, and pages with text typed and not sent may lose it.", "Sign In")
        } else {
            (format!("Sign “{name}” Out?"), "Its tabs reopen signed out, with no cookies or sign-ins of their own and a history of its own. Your other spaces keep their sign-ins, and pages with text typed and not sent may lose it.", "Sign Out")
        };
        let dialog = adw::AlertDialog::builder().heading(heading).body(body).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("go", go)]);
        dialog.set_response_appearance("go", if shared { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
        // Return cancels where something would be erased, as the Mac's.
        dialog.set_default_response(Some(if shared { "cancel" } else { "go" }));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("go"), move |_, _| b.set_space_sign_ins(at, shared));
        dialog.present(Some(&self.window));
    }

    /// The space at `at` signed in with the others or signed out with its own sign-ins (the Mac's
    /// setSpaceSignIns). Signed back in, what it kept alone is erased.
    fn set_space_sign_ins(self: &Rc<Self>, at: usize, shared: bool) {
        let was = self.history_file();
        let id = {
            let mut spaces = self.spaces.borrow_mut();
            let Some(space) = spaces.list.get_mut(at).filter(|s| owns(s) == shared) else { return };
            if !shared && space.id.is_empty() {
                space.id = glib::uuid_string_random().to_string();
            }
            space.own_sign_ins = !shared;
            space.id.clone()
        };
        self.spaces_changed();
        if at == self.spaces.borrow().current {
            self.history_follows(&was);
            self.rehome_tabs();
        }
        if shared {
            self.wipe_own(&id);
        }
    }

    /// The tabs of the space in front made again in its other session, each opening the same page
    /// there: WebKit binds a page's session as its view is made (the Mac's rehome). The one on
    /// screen and an agent's come back at once, the others when looked at; a private tab keeps its own.
    fn rehome_tabs(self: &Rc<Self>) {
        self.unsplit();
        if self.floating().is_some() {
            self.land();
        }
        let pages: Vec<adw::TabPage> = self.pages().into_iter().filter(|p| self.tab(p, |t| !t.private && t.view.is_some()) == Some(true)).collect();
        for page in &pages {
            self.drop_view(page);
        }
        for page in pages.iter().filter(|p| crate::agent::is_agents(p)) {
            self.ensure_view(page);
        }
        self.selected();
    }

    /// What a space kept alone erased: its cookies, site data and cache, and its history. A session
    /// made this run is emptied and kept for a later sign-out, as the Mac's store is; the folders
    /// of one never made go now, and what is left goes at the next launch (`sweep`).
    fn wipe_own(&self, id: &str) {
        let _ = std::fs::remove_file(store::dir().join(own_history(id)));
        match OWN.with_borrow(|own| own.get(id).cloned()) {
            Some(made) => crate::site_data::clear_all(&made),
            None => {
                let (data, cache) = own_dirs(&store::dir(), &store::cache_dir(), id);
                let _ = std::fs::remove_dir_all(data);
                let _ = std::fs::remove_dir_all(cache);
            }
        }
    }

    /// Clear Browsing Data: every space's own sign-ins and history too.
    pub fn wipe_own_spaces(&self) {
        let ids: Vec<String> = self.spaces.borrow().list.iter().filter(|s| owns(s)).map(|s| s.id.clone()).collect();
        for id in ids {
            self.wipe_own(&id);
        }
    }

    /// Another space whose sites name this link, which it should open in; None to stay.
    pub fn routed(&self, url: &str) -> Option<usize> {
        let spaces = self.spaces.borrow();
        space_for(url, &spaces.list).filter(|&to| to != spaces.current)
    }

    /// A link opened in its space, the window switched to it (the Mac's SpaceRoutes); here if no
    /// space names it. Called after a page's own callbacks, since switching closes this space's tabs.
    pub fn open_routed(self: &Rc<Self>, url: &str) {
        if let Some(to) = self.routed(url).or_else(|| self.everything_else(url)) {
            self.switch_space(to);
        }
        self.open(url);
    }

    /// The space a web link from another program that no site names goes to, the one whose sites
    /// have "*" (the Mac's "Everything else"); None to stay. A page's own links never go there.
    fn everything_else(&self, url: &str) -> Option<usize> {
        let spaces = self.spaces.borrow();
        let web = url.starts_with("http://") || url.starts_with("https://");
        spaces.list.iter().position(|s| s.sites.iter().any(|x| x == "*")).filter(|&to| web && to != spaces.current)
    }

    /// The sites whose links come to this space.
    pub fn edit_space_sites(self: &Rc<Self>) {
        let text = self.spaces.borrow().list.get(self.spaces.borrow().current).map(|s| s.sites.join("\n")).unwrap_or_default();
        self.text_dialog("Sites for This Space", "Links to these sites and their subdomains open in this space: from other programs, and the links a page opens in a new tab. One a line, such as notion.so; a line of * brings every other link from other programs here.", &text, |b, text| {
            let mut sites: Vec<String> = text.lines().filter_map(|l| if l.trim() == "*" { Some("*".to_string()) } else { site(l) }).collect();
            sites.dedup();
            {
                let mut spaces = b.spaces.borrow_mut();
                let current = spaces.current;
                // A site goes to one space: taken from any other that had it.
                for (i, space) in spaces.list.iter_mut().enumerate() {
                    if i == current {
                        space.sites = sites.clone();
                    } else {
                        space.sites.retain(|s| !sites.contains(s));
                    }
                }
            }
            b.spaces_changed();
        });
    }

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
        self.window.remove_css_class("space-gradient");
        self.window.remove_css_class("space-gradient-dark");
        let dark = adw::StyleManager::default().is_dark();
        let (colour, gradient, angle, grain) = self.spaces.borrow().list.get(self.spaces.borrow().current).map_or((0, vec![], None, false), |s| (s.colour, stops(s), s.gradient_angle, s.grain));
        let tile = grain.then(grain_tile).flatten();
        let css = gradient_css(&gradient, angle.unwrap_or(135), tile.as_deref());
        GRADIENT.with(|g| {
            g.get_or_init(|| {
                let provider = gtk::CssProvider::new();
                gtk::style_context_add_provider_for_display(&gtk::prelude::WidgetExt::display(&self.window), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
                provider
            })
            .load_from_string(&css)
        });
        // The gradient takes the colour's place.
        if !css.is_empty() {
            self.window.add_css_class("space-gradient");
            if dark {
                self.window.add_css_class("space-gradient-dark");
            }
            self.place_gradient();
        } else if (1..COLOURS.len()).contains(&colour) {
            let dark = if dark { "-dark" } else { "" };
            self.window.add_css_class(&format!("space-{colour}{dark}"));
        }
    }

    /// The gradient's parts placed again, frame by frame while the window lays itself out (the
    /// column slides in and out), until three frames go by without a change.
    pub fn place_gradient(&self) {
        if !self.window.has_css_class("space-gradient") {
            return;
        }
        let grain = self.spaces.borrow().list.get(self.spaces.borrow().current).is_some_and(|s| s.grain);
        let (side, bars) = (self.split.sidebar(), self.bars.clone().upcast::<gtk::Widget>());
        let frames = std::cell::Cell::new(3);
        self.window.add_tick_callback(move |window, _| {
            let at = |part: Option<&gtk::Widget>| part.and_then(|p| p.compute_point(window, &gtk::graphene::Point::zero())).map_or((0.0, 0.0), |p| (p.x(), p.y()));
            let css = placing_css((window.width() as f32, window.height() as f32), [(".space-side", at(side.as_ref())), (".space-bars > .top-bar", at(Some(&bars)))], grain);
            PLACING.with(|placing| {
                let (provider, loaded) = placing.get_or_init(|| {
                    let provider = gtk::CssProvider::new();
                    gtk::style_context_add_provider_for_display(&WidgetExt::display(window), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
                    (provider, std::cell::RefCell::default())
                });
                if *loaded.borrow() != css {
                    provider.load_from_string(&css);
                    loaded.replace(css);
                    frames.set(3);
                }
            });
            frames.set(frames.get() - 1);
            if frames.get() == 0 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }

    /// Places the gradient again whenever the window or its column changes size.
    pub fn follow_gradient(self: &Rc<Self>) {
        for property in ["default-width", "default-height", "maximized", "fullscreened"] {
            let b = Rc::downgrade(self);
            self.window.connect_notify_local(Some(property), move |_, _| {
                if let Some(b) = b.upgrade() {
                    b.place_gradient();
                }
            });
        }
        for property in ["show-sidebar", "collapsed", "sidebar-width-fraction"] {
            let b = Rc::downgrade(self);
            self.split.connect_notify_local(Some(property), move |_, _| {
                if let Some(b) = b.upgrade() {
                    b.place_gradient();
                }
            });
        }
    }

    /// Spaces › Colour › Gradient…: two or three colours washing the space in its colour's place.
    /// Removing it gives the space back its colour.
    pub fn edit_space_gradient(self: &Rc<Self>) {
        let (now, angle, grain) = self.spaces.borrow().list.get(self.spaces.borrow().current).map(|s| (stops(s), s.gradient_angle, s.grain)).unwrap_or_default();
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        // Any colours, as the Mac's editor offers: the first two, and a third when ticked.
        let picker = gtk::ColorDialog::builder().with_alpha(false).title("Gradient Colour").build();
        let rows: Vec<(gtk::ColorDialogButton, Option<gtk::CheckButton>)> = ["From", "To", "Then"]
            .iter()
            .enumerate()
            .map(|(n, title)| {
                let (r, g, b) = now.get(n).copied().unwrap_or(COLOURS[[1, 3, 5][n]].1);
                let button = gtk::ColorDialogButton::builder().dialog(&picker).valign(gtk::Align::Center).build();
                button.set_rgba(&gtk::gdk::RGBA::new(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, 1.0));
                let row = adw::ActionRow::builder().title(*title).build();
                let third = (n == 2).then(|| gtk::CheckButton::builder().active(now.len() > 2).valign(gtk::Align::Center).build());
                if let Some(third) = &third {
                    row.add_prefix(third);
                    third.bind_property("active", &button, "sensitive").sync_create().build();
                }
                row.add_suffix(&button);
                list.append(&row);
                (button, third)
            })
            .collect();
        let turn = adw::SpinRow::with_range(0.0, 345.0, 15.0);
        turn.set_title("Angle");
        turn.set_subtitle("0 runs up, 90 right, 180 down");
        turn.set_value(f64::from(angle.unwrap_or(135)));
        list.append(&turn);
        let speckled = adw::SwitchRow::builder().title("Grain").active(grain).build();
        list.append(&speckled);
        let dialog = adw::AlertDialog::builder().heading("Gradient").body("Two or three colours across the space, in its colour's place.").extra_child(&list).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove"), ("apply", "Apply")]);
        dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("remove", !now.is_empty());
        dialog.set_default_response(Some("apply"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(None, move |_, response| {
            let colours: Vec<String> = match response {
                "apply" => rows
                    .iter()
                    .filter(|(_, third)| third.as_ref().is_none_or(gtk::CheckButton::is_active))
                    .map(|(button, _)| {
                        let c = button.rgba();
                        let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                        format!("#{:02x}{:02x}{:02x}", channel(c.red()), channel(c.green()), channel(c.blue()))
                    })
                    .collect(),
                "remove" => vec![],
                _ => return,
            };
            {
                let mut spaces = b.spaces.borrow_mut();
                let current = spaces.current;
                if let Some(space) = spaces.list.get_mut(current) {
                    space.gradient = vec![];
                    space.gradient_colours = colours;
                    space.gradient_angle = Some(turn.value() as u16).filter(|a| *a != 135);
                    space.grain = speckled.is_active();
                }
            }
            b.spaces_changed();
        });
        dialog.present(Some(&self.window));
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
        if let Some(action) = self.window.lookup_action("space-sign-ins").and_downcast::<gio::SimpleAction>() {
            action.set_state(&(!spaces.list.get(spaces.current).is_some_and(owns)).to_variant());
        }
        self.enable("delete-space", spaces.list.len() > 1);
        store::write("spaces.json", &*spaces);
        drop(spaces);
        self.wash();
        self.profile_spaces();
    }

    /// The tabs of another space; this one's are kept for coming back.
    pub fn switch_space(self: &Rc<Self>, to: usize) {
        if to == self.spaces.borrow().current || to >= self.spaces.borrow().list.len() {
            return;
        }
        // The spaces' tabs are the first window's; another window keeps its own row.
        if !self.first {
            return self.toast("Spaces are switched in the first window");
        }
        self.unsplit();
        let now = self.session();
        let was = self.history_file();
        {
            let mut spaces = self.spaces.borrow_mut();
            let current = spaces.current;
            if let Some(space) = spaces.list.get_mut(current) {
                (space.tabs, space.active, space.groups) = (now.tabs, now.active, now.groups);
            }
            spaces.current = to;
        }
        self.history_follows(&was);
        let next = {
            let spaces = self.spaces.borrow();
            let space = &spaces.list[to];
            store::Session { tabs: space.tabs.clone(), active: space.active, groups: space.groups.clone() }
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

    /// A name asked for; with `fresh`, a new space's, and whether it starts signed out (the Mac's Ask.newSpace).
    fn name_space(self: &Rc<Self>, heading: &str, name: &str, fresh: bool, done: impl Fn(&Rc<Browser>, String, bool) + 'static) {
        let entry = gtk::Entry::builder().text(name).activates_default(true).build();
        let check = gtk::CheckButton::with_label("Start signed out, with its own cookies");
        let dialog = adw::AlertDialog::builder().heading(heading).focus_widget(&entry).build();
        if fresh {
            let both = gtk::Box::new(gtk::Orientation::Vertical, 12);
            both.append(&entry);
            both.append(&check);
            dialog.set_body("Its own tabs. Signed in where your other spaces are, unless it starts afresh.");
            dialog.set_extra_child(Some(&both));
        } else {
            dialog.set_extra_child(Some(&entry));
        }
        dialog.add_responses(&[("cancel", "Cancel"), ("ok", if fresh { "Create" } else { "OK" })]);
        dialog.set_response_appearance("ok", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("ok"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(Some("ok"), move |_, _| {
            let name = entry.text().trim().to_string();
            if !name.is_empty() {
                done(&b, name, check.is_active());
            }
        });
        dialog.present(Some(&self.window));
    }

    pub fn new_space(self: &Rc<Self>) {
        let name = format!("Space {}", self.spaces.borrow().list.len() + 1);
        self.name_space("New Space", &name, true, |b, name, fresh| {
            let at = {
                let mut spaces = b.spaces.borrow_mut();
                let id = if fresh { glib::uuid_string_random().to_string() } else { String::new() };
                spaces.list.push(store::Space { name, id, own_sign_ins: fresh, ..store::Space::default() });
                spaces.list.len() - 1
            };
            b.switch_space(at);
        });
    }

    /// A space put at `to` in the order the menu, Ctrl+Alt+1–9 and the swipe follow (the Mac's
    /// moveSpace, from Settings' SpaceList); the one in front stays in front.
    pub fn move_space(&self, from: usize, to: usize) {
        {
            let mut spaces = self.spaces.borrow_mut();
            if from >= spaces.list.len() || to >= spaces.list.len() || from == to {
                return;
            }
            let space = spaces.list.remove(from);
            spaces.list.insert(to, space);
            spaces.current = front_after_move(spaces.current, from, to);
        }
        self.spaces_changed();
    }

    /// Settings' list of spaces (the Mac's SpaceSettings): each with arrows that move it up or
    /// down, shown with more than one space. Filled again after each move.
    pub fn space_list(self: &Rc<Self>, group: &adw::PreferencesGroup, rows: Rc<std::cell::RefCell<Vec<adw::ActionRow>>>) {
        for row in rows.borrow_mut().drain(..) {
            group.remove(&row);
        }
        let names: Vec<(String, bool)> = self.spaces.borrow().list.iter().map(|s| (s.name.clone(), owns(s))).collect();
        group.set_visible(names.len() > 1);
        for (at, (name, own)) in names.iter().enumerate() {
            let row = adw::ActionRow::builder().title(name.as_str()).subtitle(if *own { "Signed out, with its own cookies" } else { "Signed in with your other spaces" }).build();
            for (icon, way, by) in [("go-up-symbolic", "up", -1i32), ("go-down-symbolic", "down", 1)] {
                let to = at as i32 + by;
                let button = gtk::Button::builder().icon_name(icon).tooltip_text(format!("Move {name} {way}")).valign(gtk::Align::Center).css_classes(["flat"]).sensitive((0..names.len() as i32).contains(&to)).build();
                let (b, g, r) = (self.clone(), group.downgrade(), rows.clone());
                button.connect_clicked(move |_| {
                    b.move_space(at, to as usize);
                    if let Some(g) = g.upgrade() {
                        b.space_list(&g, r.clone());
                    }
                });
                row.add_suffix(&button);
            }
            group.add(&row);
            rows.borrow_mut().push(row);
        }
    }

    pub fn rename_space(self: &Rc<Self>) {
        let name = {
            let spaces = self.spaces.borrow();
            spaces.list[spaces.current].name.clone()
        };
        self.name_space("Rename Space", &name, false, |b, name, _| {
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
        self.name_space("New Profile", "", false, |b, name, _| {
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
        let (name, count, own) = {
            let spaces = self.spaces.borrow();
            let space = &spaces.list[spaces.current];
            (space.name.clone(), spaces.list.len(), owns(space).then(|| space.id.clone()))
        };
        if count < 2 {
            return;
        }
        // Signed in with the others, it has no cookies of its own to erase (the Mac's words).
        let body = if own.is_some() { "Its tabs close, and its cookies and sign-ins are erased from this computer. History and bookmarks stay." } else { "Its tabs and pins close. Your sign-ins, history and bookmarks stay." };
        let dialog = adw::AlertDialog::builder().heading(format!("Delete “{name}”?")).body(body).build();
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
            if let Some(id) = &own {
                b.wipe_own(id);
            }
        });
        dialog.present(Some(&self.window));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradients() {
        let [blue, green, orange, red] = [1, 2, 3, 4].map(|i| COLOURS[i].1);
        assert_eq!(gradient_css(&[], 135, None), "");
        assert_eq!(gradient_css(&[blue], 135, None), "", "one colour is no gradient");
        let css = gradient_css(&[blue, orange], 90, None);
        assert!(css.contains("linear-gradient(90deg, rgba(66,133,245,0.07) 0.0%, "), "{css}");
        assert!(css.contains("rgba(245,158,51,0.07) 100.0%)"), "{css}");
        assert!(css.contains("window.space-gradient.space-gradient-dark .space-side"));
        assert_eq!(gradient_css(&[blue, green, orange, red], 135, None).matches("rgba").count(), 24, "twelve stops, light and dark");
        assert!(gradient_css(&[blue, orange], 135, Some("/g.png")).contains("background-image: url(\"file:///g.png\"), linear-gradient(135deg"));
    }

    #[test]
    fn one_gradient_across() {
        let css = placing_css((1200.0, 800.0), [(".space-side", (0.0, 0.0)), (".space-bars > .top-bar", (280.0, 0.0))], false);
        assert!(css.contains("window.space-gradient .space-side { background-size: 1200px 800px; background-position: -0px -0px; }") || css.contains("background-position: 0px 0px"), "{css}");
        assert!(css.contains(".space-bars > .top-bar { background-size: 1200px 800px; background-position: -280px -0px; }"), "{css}");
        // The grain's tile keeps its size, and the gradient under it is placed.
        assert!(placing_css((1200.0, 800.0), [(".a", (10.0, 20.0)), (".b", (0.0, 0.0))], true).contains(".a { background-size: auto, 1200px 800px; background-position: 0 0, -10px -20px; }"));
    }

    #[test]
    fn any_colours() {
        assert_eq!(hex("#1a2B3c"), Some((0x1a, 0x2b, 0x3c)));
        assert_eq!(hex("1a2b3c"), None);
        assert_eq!(hex("#1a2b"), None);
        assert_eq!(hex("#ééé"), None);
        // Its own colours where it has two, else the five's it names; an old file names only those.
        let named = store::Space { gradient: vec![1, 0, 3], ..store::Space::default() };
        assert_eq!(stops(&named), vec![COLOURS[1].1, COLOURS[3].1]);
        let own = store::Space { gradient: vec![1, 3], gradient_colours: vec!["#102030".into(), "#ffffff".into()], ..store::Space::default() };
        assert_eq!(stops(&own), vec![(16, 32, 48), (255, 255, 255)]);
        let old: store::Space = serde_json::from_str(r#"{"name":"Work","gradient":[2,5]}"#).unwrap();
        assert_eq!(stops(&old), vec![COLOURS[2].1, COLOURS[5].1]);
    }

    #[test]
    fn oklab_mixing() {
        for c in [(66, 133, 245), (245, 158, 51), (0, 0, 0), (255, 255, 255)] {
            assert_eq!(srgb(oklab(c)), c, "there and back");
        }
        // Blue to orange: the middle keeps their colour rather than going grey, as sRGB's would.
        let (blue, orange) = (oklab((66, 133, 245)), oklab((245, 158, 51)));
        let middle = along(&[blue, orange], 0.5);
        let chroma = |c: [f64; 3]| c[1].hypot(c[2]);
        assert!(chroma(middle) > 0.9 * chroma(blue).min(chroma(orange)), "{middle:?}");
        assert_eq!(srgb(along(&[blue, orange], 1.0)), (245, 158, 51));
    }

    #[test]
    fn strokes() {
        let mut s = Stroke::default();
        assert!(!s.moved(0.0, 30.0));
        assert!(s.moved(30.0, 2.0));
        assert!(!s.moved(25.0, 20.0), "mostly down: counting starts again");
        assert_eq!(s.lifted(), None);
        assert!(s.moved(-40.0, 1.0));
        assert!(s.moved(0.0, 0.0), "a still moment keeps it sideways");
        assert_eq!(s.lifted(), None, "short of the line: back");
        assert!(s.moved(-30.0, 0.0));
        assert_eq!(s.lifted(), Some(-1));
        assert!(s.moved(-90.0, 0.0));
        assert_eq!(s.lifted(), Some(-1), "one space a stroke, however far");
    }

    #[test]
    fn going_round() {
        assert_eq!(round(2, 1, 3), Some(0), "past the last, the first");
        assert_eq!(round(0, -1, 3), Some(2), "before the first, the last");
        assert_eq!(round(0, 1, 1), None, "one space doesn't go round");
    }

    #[test]
    fn moving_keeps_the_front() {
        // [a b c d], c in front.
        assert_eq!(front_after_move(2, 2, 0), 0, "the one in front moved");
        assert_eq!(front_after_move(2, 0, 3), 1, "one from before it to after: it moves up");
        assert_eq!(front_after_move(2, 3, 1), 3, "one from after it to before: it moves down");
        assert_eq!(front_after_move(2, 0, 1), 2, "both before it");
        assert_eq!(front_after_move(1, 0, 1), 0, "swapped with the one before it");
    }

    #[test]
    fn sign_ins_of_its_own() {
        // A file from before has none of its own; one signed out says so, and reads back.
        let old: store::Space = serde_json::from_str(r#"{"id":"a1","name":"Work"}"#).unwrap();
        assert!(!old.own_sign_ins && !serde_json::to_string(&old).unwrap().contains("own_sign_ins"));
        let own = store::Space { id: "0f8e-42".into(), own_sign_ins: true, ..old.clone() };
        let read: store::Space = serde_json::from_str(&serde_json::to_string(&own).unwrap()).unwrap();
        assert!(read.own_sign_ins && owns(&read));
        assert_eq!(history_file(&old), "history.json");
        assert_eq!(history_file(&own), "history-space-0f8e-42.json");
        // No id, or one that would be a path, is never a folder of its own.
        for id in ["", "../x", "a/b", "."] {
            let space = store::Space { id: id.into(), ..own.clone() };
            assert!(!owns(&space) && history_file(&space) == "history.json", "{id}");
        }
        let (data, cache) = own_dirs(Path::new("/d/search"), Path::new("/c/search"), "0f8e-42");
        assert_eq!((data.to_str(), cache.to_str()), (Some("/d/search/spaces/0f8e-42"), Some("/c/search/spaces/0f8e-42")));
        // What is swept at launch: only what no space signed out keeps.
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(leftovers(&names(&["a", "b"]), &["a"], false), ["b"]);
        assert_eq!(leftovers(&names(&["history.json", "history-space-a.json", "history-space-b.json", "history-space-b.json.part", "spaces.json"]), &["a"], true), ["history-space-b.json"]);
    }

    #[test]
    fn routes() {
        assert_eq!(site("https://www.Notion.so/x").as_deref(), Some("notion.so"));
        assert_eq!(site("*.notion.so").as_deref(), Some("notion.so"));
        assert_eq!(site("localhost:8765").as_deref(), Some("localhost"));
        assert_eq!(site("intranet"), None);
        assert_eq!(site("a b"), None);
        let space = |sites: &[&str]| store::Space { sites: sites.iter().map(|s| s.to_string()).collect(), ..store::Space::default() };
        // "*" is everything else from other programs, which no address names itself.
        let list = [space(&["*"]), space(&["github.com"]), space(&["gist.github.com"])];
        assert_eq!(space_for("https://github.com/rust-lang", &list), Some(1));
        assert_eq!(space_for("https://api.github.com/", &list), Some(1));
        assert_eq!(space_for("https://gist.github.com/x", &list), Some(2));
        assert_eq!(space_for("https://notgithub.com/", &list), None);
        assert_eq!(space_for("file:///github.com", &list), None);
    }
}
