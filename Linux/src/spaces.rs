//! Spaces: named sets of tabs, one shown at a time, as the Mac app's Spaces.swift.

use crate::{store, Browser};
use adw::prelude::*;
use gtk::{gio, glib};
use std::rc::Rc;

/// The Mac's space colours, picked to read on a light ground and a dark one; the first is none.
pub const COLOURS: [(&str, (u8, u8, u8)); 6] = [("None", (0, 0, 0)), ("Blue", (66, 133, 245)), ("Green", (51, 168, 115)), ("Orange", (245, 158, 51)), ("Red", (230, 84, 102)), ("Violet", (158, 102, 230))];

thread_local! {
    static WASH: std::cell::OnceCell<gtk::CssProvider> = const { std::cell::OnceCell::new() };
    /// The gradient of the space in front, made again as it changes.
    static GRADIENT: std::cell::OnceCell<gtk::CssProvider> = const { std::cell::OnceCell::new() };
}

/// A space's gradient as CSS, at the plain wash's strength in light and dark, at `angle` and with
/// the grain tile at `grain` over it; nothing unless two or three of its colours are real ones.
/// Mixed in OKLab as the Mac's, each stop as coloured as its ends, so blue to orange doesn't go
/// grey in the middle; twelve stops, close enough that GTK's blending between them doesn't show.
// shortcut: drawn over the column and the bars each, where the Mac runs one across the window; the five colours, where the Mac's editor offers any.
fn gradient_css(gradient: &[usize], angle: u16, grain: Option<&str>) -> String {
    let colours: Vec<[f64; 3]> = gradient.iter().filter(|&&i| (1..COLOURS.len()).contains(&i)).take(3).map(|&i| oklab(COLOURS[i].1)).collect();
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

/// A trackpad stroke over the tabs (the Mac's SpaceSwipe): one step to the space beside once it
/// has gone this far sideways, clearly more sideways than up or down, and none more until the
/// fingers lift; a stroke that turns up or down starts counting again, so scrolling the tabs stays.
#[derive(Default)]
struct Stroke {
    sideways: f64,
    taken: bool,
}

impl Stroke {
    const FAR: f64 = 60.0;

    fn moved(&mut self, dx: f64, dy: f64) -> Option<i32> {
        if self.taken {
            return None;
        }
        if dy.abs() * 2.0 >= dx.abs() {
            self.sideways = 0.0;
            return None;
        }
        self.sideways += dx;
        (self.sideways.abs() >= Self::FAR).then(|| {
            self.taken = true;
            if self.sideways > 0.0 { 1 } else { -1 }
        })
    }
}

impl Browser {
    /// The space before or after this one. Past the last, a new one is made in place, as on the
    /// Mac, unless the last is still empty: a wheel spun on doesn't make a row of empty spaces.
    fn step_space(self: &Rc<Self>, by: i32) {
        let (now, count) = (self.spaces.borrow().current as i32, self.spaces.borrow().list.len() as i32);
        if (0..count).contains(&(now + by)) {
            self.switch_space((now + by) as usize);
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
        let stroke = Rc::new(std::cell::RefCell::new(Stroke::default()));
        let s = stroke.clone();
        scroll.connect_scroll_begin(move |_| *s.borrow_mut() = Stroke::default());
        let s = stroke.clone();
        scroll.connect_scroll_end(move |_| *s.borrow_mut() = Stroke::default());
        let b = self.clone();
        scroll.connect_scroll(move |c, dx, dy| {
            let step = if c.unit() == gtk::gdk::ScrollUnit::Wheel {
                // Shift turns a wheel sideways, as everywhere on Linux.
                let (dx, dy) = if c.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK) { (dy, 0.0) } else { (dx, dy) };
                (dx.abs() > dy.abs()).then_some(if dx > 0.0 { 1 } else { -1 })
            } else {
                stroke.borrow_mut().moved(dx, dy)
            };
            match step {
                Some(by) => {
                    b.step_space(by);
                    glib::Propagation::Stop
                }
                // The rest of a stroke that brought a space goes nowhere else either.
                None if stroke.borrow().taken => glib::Propagation::Stop,
                None => glib::Propagation::Proceed,
            }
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
        let (colour, gradient, angle, grain) = self.spaces.borrow().list.get(self.spaces.borrow().current).map_or((0, vec![], None, false), |s| (s.colour, s.gradient.clone(), s.gradient_angle, s.grain));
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
        } else if (1..COLOURS.len()).contains(&colour) {
            let dark = if dark { "-dark" } else { "" };
            self.window.add_css_class(&format!("space-{colour}{dark}"));
        }
    }

    /// Spaces › Colour › Gradient…: two or three colours washing the space in its colour's place.
    /// Removing it gives the space back its colour.
    pub fn edit_space_gradient(self: &Rc<Self>) {
        let (now, angle, grain) = self.spaces.borrow().list.get(self.spaces.borrow().current).map(|s| (s.gradient.clone(), s.gradient_angle, s.grain)).unwrap_or_default();
        let names: Vec<&str> = COLOURS.iter().map(|c| c.0).collect();
        let list = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        // First and second from the colours; the third may be none.
        let rows: Vec<adw::ComboRow> = ["From", "Through", "To"]
            .iter()
            .enumerate()
            .map(|(n, title)| {
                let row = adw::ComboRow::builder().title(*title).model(&gtk::StringList::new(&names)).build();
                row.set_selected(now.get(n).copied().unwrap_or(if n < 2 { n + 1 } else { 0 }) as u32);
                list.append(&row);
                row
            })
            .collect();
        let turn = adw::SpinRow::with_range(0.0, 345.0, 15.0);
        turn.set_title("Angle");
        turn.set_subtitle("0 runs up, 90 right, 180 down");
        turn.set_value(f64::from(angle.unwrap_or(135)));
        list.append(&turn);
        let speckled = adw::SwitchRow::builder().title("Grain").active(grain).build();
        list.append(&speckled);
        let dialog = adw::AlertDialog::builder().heading("Gradient").body("Two or three colours across the space, in its colour's place. None for the last makes it two.").extra_child(&list).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove"), ("apply", "Apply")]);
        dialog.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("remove", !now.is_empty());
        dialog.set_default_response(Some("apply"));
        dialog.set_close_response("cancel");
        let b = self.clone();
        dialog.connect_response(None, move |_, response| {
            let gradient: Vec<usize> = match response {
                "apply" => rows.iter().map(|r| r.selected() as usize).filter(|&i| i > 0).collect(),
                "remove" => vec![],
                _ => return,
            };
            if response == "apply" && gradient.len() < 2 {
                return b.toast("A gradient needs two colours at least");
            }
            {
                let mut spaces = b.spaces.borrow_mut();
                let current = spaces.current;
                if let Some(space) = spaces.list.get_mut(current) {
                    space.gradient = gradient;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradients() {
        assert_eq!(gradient_css(&[], 135, None), "");
        assert_eq!(gradient_css(&[1, 0, 9], 135, None), "", "one real colour is no gradient");
        let css = gradient_css(&[1, 3], 90, None);
        assert!(css.contains("linear-gradient(90deg, rgba(66,133,245,0.07) 0.0%, "), "{css}");
        assert!(css.contains("rgba(245,158,51,0.07) 100.0%)"), "{css}");
        assert!(css.contains("window.space-gradient.space-gradient-dark .space-side"));
        assert_eq!(gradient_css(&[1, 2, 3, 4], 135, None).matches("rgba").count(), 24, "twelve stops, light and dark");
        assert!(gradient_css(&[1, 3], 135, Some("/g.png")).contains("background-image: url(\"file:///g.png\"), linear-gradient(135deg"));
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
        assert_eq!(s.moved(0.0, 30.0), None);
        assert_eq!(s.moved(30.0, 2.0), None);
        assert_eq!(s.moved(25.0, 20.0), None, "mostly down: counting starts again");
        assert_eq!(s.moved(-40.0, 1.0), None);
        assert_eq!(s.moved(-30.0, 0.0), Some(-1));
        assert_eq!(s.moved(-90.0, 0.0), None, "one space a stroke");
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
