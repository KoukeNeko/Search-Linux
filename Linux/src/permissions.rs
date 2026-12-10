//! A site's questions (the Mac's PageQuestions and CaptureChoices): a page asking for the camera,
//! the microphone, the screen, your location or to send notifications asks you first, naming the
//! site, where WebKitGTK alone says no to all of them. The answer can be kept for that site, a
//! screen never; Settings › Privacy › Site permissions forgets one. Pointer lock, which WebKit
//! gives only on a click and Escape ends, is let be. While a page has the camera or the
//! microphone, its tab's row says so, and a click on either pauses it or brings it back (the
//! Mac's CaptureSign). A page sharing the screen also says so at the window's foot, with Stop,
//! as the Mac's RecordingIndicator does for a site.

use crate::{Browser, Item};
use adw::prelude::*;
use gtk::glib;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use webkit::prelude::*;
use webkit::MediaCaptureState as Capture;

thread_local! {
    /// Each tab row's place for its camera and microphone marks.
    static MARKS: RefCell<HashMap<adw::TabPage, glib::WeakRef<gtk::Box>>> = RefCell::default();
    /// The tabs asking now whether to open another app: one question each at a time.
    static HANDING: RefCell<std::collections::HashSet<adw::TabPage>> = RefCell::default();
}

/// A page's origin, scheme://host[:port], which its answers are kept by.
fn origin(uri: &str) -> Option<String> {
    let parsed = glib::Uri::parse(uri, glib::UriFlags::NONE).ok()?;
    let host = parsed.host()?;
    Some(match parsed.port() {
        -1 => format!("{}://{host}", parsed.scheme()),
        port => format!("{}://{host}:{port}", parsed.scheme()),
    })
}

/// What a request wants, in the question's words; None for one WebKit may answer itself.
fn wants(request: &webkit::PermissionRequest) -> Option<&'static str> {
    if let Some(media) = request.downcast_ref::<webkit::UserMediaPermissionRequest>() {
        // A screen is asked for as a video device too.
        if webkit::functions::user_media_permission_is_for_display_device(media) {
            return Some("screen");
        }
        return Some(match (media.is_for_video_device(), media.is_for_audio_device()) {
            (true, true) => "camera and microphone",
            (true, false) => "camera",
            (false, true) => "microphone",
            (false, false) => "screen",
        });
    }
    if request.is::<webkit::GeolocationPermissionRequest>() {
        Some("location")
    } else if request.is::<webkit::NotificationPermissionRequest>() {
        Some("notifications")
    } else {
        None
    }
}

/// The question, as the Mac puts it.
fn question(host: &str, want: &str) -> String {
    match want {
        "location" => format!("{host} wants to know your location"),
        "notifications" => format!("{host} wants to send you notifications"),
        "screen" => format!("{host} wants to share your screen"),
        _ => format!("{host} wants to use your {want}"),
    }
}

/// The Mac's Dialogs.isLoopback: this computer, whose certificate is never asked about. 127.x
/// written as an address only: 127.0.0.1.example.com is a website like any other.
fn loopback(host: &str) -> bool {
    if matches!(host, "localhost" | "::1" | "[::1]") {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok()) && parts[0] == "127"
}

/// https, or this computer (the Mac's AppSites.secure): the pages Always allow is offered on.
fn secure(uri: &str) -> bool {
    let Ok(parsed) = glib::Uri::parse(uri, glib::UriFlags::NONE) else { return false };
    match parsed.scheme().to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => parsed.host().is_some_and(|h| loopback(&h.to_lowercase())),
        _ => false,
    }
}

/// What an Always allow to open an app is kept as, after the site: this and the app's desktop id.
const APP: &str = "app:";

#[test]
fn loopback_hosts() {
    assert!(loopback("localhost") && loopback("127.0.0.1") && loopback("127.1.2.3") && loopback("::1"));
    assert!(!loopback("127.0.0.1.example.com") && !loopback("128.0.0.1") && !loopback("example.localhost.com") && !loopback("127.0.0.256"));
}

#[test]
fn site_questions() {
    assert_eq!(origin("https://meet.example.org/abc?x=1").as_deref(), Some("https://meet.example.org"));
    assert_eq!(origin("http://127.0.0.1:8771/perm.html").as_deref(), Some("http://127.0.0.1:8771"));
    assert_eq!(origin("about:blank"), None);
    assert_eq!(question("meet.example.org", "camera and microphone"), "meet.example.org wants to use your camera and microphone");
    // Always allow to open an app: on https and this computer only.
    assert!(secure("https://zoom.us/j/1") && secure("http://127.0.0.1:8897/a") && secure("http://localhost/"));
    assert!(!secure("http://zoom.us/j/1") && !secure("file:///tmp/a.html") && !secure("about:blank"));
}

/// Forgets a closed tab's row.
pub fn forget(page: &adw::TabPage) {
    MARKS.with_borrow_mut(|marks| marks.remove(page));
}

impl Browser {
    /// WebKit's permission-request: answered from what was kept for the site, or asked.
    pub fn permission(self: &Rc<Self>, view: &webkit::WebView, request: &webkit::PermissionRequest, page: &adw::TabPage, private: bool) -> bool {
        if request.is::<webkit::PointerLockPermissionRequest>() {
            request.allow();
            return true;
        }
        let Some(want) = wants(request) else { return false };
        let Some(site) = view.uri().and_then(|u| origin(&u)) else {
            request.deny();
            return true;
        };
        let kinds: Vec<&'static str> = want.split(" and ").collect();
        let kept: Vec<Option<bool>> = kinds.iter().map(|k| self.site_choice(&site, k)).collect();
        if want != "screen" {
            if kept.contains(&Some(false)) {
                request.deny();
                return true;
            }
            if kept.iter().all(|k| *k == Some(true)) {
                request.allow();
                return true;
            }
        }
        let host = site.split_once("://").map_or(site.as_str(), |(_, h)| h).to_string();
        let dialog = adw::AlertDialog::builder().heading(question(&host, want)).build();
        if want == "screen" {
            dialog.set_body("You pick the screen or the window next.");
        }
        // A private tab's answers go with it.
        let keep = gtk::CheckButton::builder().label("Remember for this site").active(true).build();
        if want != "screen" && !private {
            dialog.set_extra_child(Some(&keep));
        }
        dialog.add_responses(&[("deny", "Don't Allow"), ("allow", "Allow")]);
        dialog.set_response_appearance("allow", adw::ResponseAppearance::Suggested);
        dialog.set_close_response("deny");
        let (b, request) = (self.clone(), request.clone());
        dialog.connect_response(None, move |_, answer| {
            let yes = answer == "allow";
            if yes {
                request.allow();
            } else {
                request.deny();
            }
            if keep.is_active() && keep.parent().is_some() {
                for kind in &kinds {
                    b.set_site_choice(&site, kind, Some(yes));
                }
                b.save_settings();
            }
        });
        self.ask_over(page, dialog);
        true
    }

    /// A page whose certificate nothing here vouches for: the Mac's question, "can't prove who it
    /// is". WebKitGTK raises it for the tab's own page alone (a picture, a script or a font from
    /// such a site is simply not loaded, as on the Mac), and once per load, so a page's
    /// connections never ask one after another (the Mac's TrustAnswers), and a tab only ever
    /// waits on its own question. Continue Anyway lets that certificate in for that site until
    /// Search quits and loads the page; Go Back leaves the tab as it was.
    pub fn untrusted(self: &Rc<Self>, view: &webkit::WebView, uri: &str, certificate: &gtk::gio::TlsCertificate, page: &adw::TabPage) -> bool {
        let Some(host) = glib::Uri::parse(uri, glib::UriFlags::NONE).ok().and_then(|u| u.host()).map(|h| h.to_lowercase()) else { return false };
        let (v, certificate, h, uri) = (view.clone(), certificate.clone(), host.clone(), uri.to_string());
        let go_on = move || {
            if let Some(session) = v.network_session() {
                session.allow_tls_certificate_for_host(&certificate, &h);
            }
            v.load_uri(&uri);
        };
        if loopback(&host) {
            go_on();
            return true;
        }
        // Wi-Fi that wants a sign-in answers every https name with a certificate of its own, and
        // "can't prove who it is" over google.com is the wrong thing to say: with Wi-Fi sign-in on,
        // WebKit's own failure page, while the portal banner says what to do (extras.rs).
        // shortcut: the sign-in's own name isn't told apart, as the Mac's mayBeIntercepted does; when one needs it.
        if self.settings.borrow().captive_portal && gtk::gio::NetworkMonitor::default().connectivity() == gtk::gio::NetworkConnectivity::Portal {
            return false;
        }
        // Always the same words, whatever the network: a name a network in the middle chooses
        // never softens them.
        let dialog = adw::AlertDialog::builder()
            .heading(format!("{host} can’t prove who it is"))
            .body("Its certificate isn’t trusted by this computer. Someone could be reading what you send. Continue only if you know why it looks like this.")
            .close_response("back")
            .default_response("back")
            .build();
        dialog.add_responses(&[("back", "Go Back"), ("continue", "Continue Anyway")]);
        dialog.set_response_appearance("continue", adw::ResponseAppearance::Destructive);
        dialog.connect_response(None, move |_, answer| {
            if answer == "continue" {
                go_on();
            }
        });
        self.ask_over(page, dialog);
        true
    }

    /// An address for another app — a meeting, a call, an app's own link (the Mac's handOff): the
    /// desktop's app for it opens once you have said so, a mail or phone link just clicked at once,
    /// as it is exactly what it says. No app for it, nothing happens, as on the Mac.
    /// Always allow (the Mac's AppSites): kept for the page's site and the app, never from a
    /// private tab, and Settings › Privacy › Site permissions forgets it.
    /// shortcut: WebKitGTK names no asking frame, so a frame of another site asking without a click is asked about too, one question a tab at a time, and rides the page's Always allow; when it names one.
    pub fn hand_off(self: &Rc<Self>, page: &adw::TabPage, view: &webkit::WebView, uri: &str, clicked: bool, private: bool) {
        let Some(scheme) = glib::Uri::peek_scheme(uri) else { return };
        let Some(app) = gtk::gio::AppInfo::default_for_uri_scheme(&scheme) else {
            eprintln!("search: no app for {scheme}: links");
            return;
        };
        // The app named in the question, not the portal's choice, which would ask a second time.
        let open = {
            let (uri, app, context) = (uri.to_string(), app.clone(), WidgetExt::display(&self.window).app_launch_context());
            move || {
                if let Err(e) = app.launch_uris(&[&uri], Some(&context)) {
                    eprintln!("search: {} didn't open: {e}", app.display_name());
                }
            }
        };
        // The pair Always allow keeps: the page's site, on https or this computer, and the app's id.
        let site = view.uri().filter(|u| !private && secure(u)).and_then(|u| crate::site_data::site(&u));
        let kept = site.clone().zip(app.id()).map(|(site, id)| (site, format!("{APP}{id}")));
        if kept.as_ref().is_some_and(|(site, kind)| self.site_choice(site, kind) == Some(true)) {
            return open();
        }
        if clicked && (scheme == "mailto" || scheme == "tel") {
            return open();
        }
        if !HANDING.with_borrow_mut(|h| h.insert(page.clone())) {
            return;
        }
        let name = app.display_name();
        let host = view.uri().and_then(|u| glib::Uri::parse(&u, glib::UriFlags::NONE).ok()).and_then(|u| u.host()).map_or("This page".to_string(), |h| h.to_string());
        let dialog = adw::AlertDialog::builder().heading(format!("Open “{name}”?")).body(format!("{host} wants to open {name}.")).close_response("cancel").default_response("open").build();
        dialog.add_responses(&[("cancel", "Cancel"), ("open", "Open")]);
        dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        // Unticked each time, as the Mac's: a yes for this link is not a yes for every one after.
        let always = kept.as_ref().map(|(site, _)| gtk::CheckButton::with_label(&format!("Always allow {site} to open {name}")));
        if let Some(always) = &always {
            dialog.set_extra_child(Some(always));
        }
        let (b, p) = (self.clone(), page.clone());
        dialog.connect_response(None, move |_, answer| {
            HANDING.with_borrow_mut(|h| h.remove(&p));
            if answer == "open" {
                if let (Some((site, kind)), true) = (&kept, always.as_ref().is_some_and(|a| a.is_active())) {
                    b.set_site_choice(site, kind, Some(true));
                    b.save_settings();
                }
                open();
            }
        });
        self.ask_over(page, dialog);
    }

    /// Asked on the tab that asks, as the Mac's question sits on its tab: one behind waits.
    fn ask_over(&self, page: &adw::TabPage, dialog: adw::AlertDialog) {
        if self.tabs.selected_page().as_ref() == Some(page) || self.in_pair(page) {
            dialog.present(Some(&self.window));
            return;
        }
        let waiting = Rc::new(std::cell::Cell::new(None));
        let (window, page, w) = (self.window.clone(), page.downgrade(), waiting.clone());
        waiting.set(Some(self.tabs.connect_selected_page_notify(move |tabs| {
            let Some(page) = page.upgrade() else { return };
            if tabs.selected_page().as_ref() == Some(&page) {
                if let Some(id) = w.take() {
                    tabs.disconnect(id);
                }
                dialog.present(Some(&window));
            }
        })));
    }

    fn site_choice(&self, site: &str, kind: &str) -> Option<bool> {
        let key = format!("{site} {kind}");
        self.settings.borrow().site_choices.iter().find(|(k, _)| *k == key).map(|(_, allowed)| *allowed)
    }

    fn set_site_choice(&self, site: &str, kind: &str, allowed: Option<bool>) {
        let key = format!("{site} {kind}");
        let mut settings = self.settings.borrow_mut();
        settings.site_choices.retain(|(k, _)| *k != key);
        if let Some(allowed) = allowed {
            settings.site_choices.push((key, allowed));
        }
    }

    /// Settings › Privacy › Site permissions: the answers kept, each forgotten with its button.
    pub fn show_site_choices(self: &Rc<Self>) {
        self.panel(
            "Site Permissions",
            "No answers kept. Remember for this site, ticked when a site asks, keeps one",
            |b| {
                b.settings.borrow().site_choices.iter().map(|(key, allowed)| {
                    let (site, kind) = key.split_once(' ').unwrap_or((key, ""));
                    let subtitle = match kind.strip_prefix(APP) {
                        // The app's name as the desktop shows it; its id when it isn't here any more.
                        Some(id) => format!("Opens {} without asking", gtk::gio::AppInfo::all().iter().find(|a| a.id().as_deref() == Some(id)).map_or_else(|| id.to_string(), |a| a.display_name().to_string())),
                        None => format!("{}: {}", kind, if *allowed { "allowed" } else { "not allowed" }),
                    };
                    Item { title: site.to_string(), subtitle, key: key.clone() }
                }).collect()
            },
            |_, _| {},
            Some(Rc::new(|b: &Rc<Browser>, gone: &str| {
                b.settings.borrow_mut().site_choices.retain(|(k, _)| k != gone);
                b.save_settings();
            })),
        );
    }

    /// A tab row's camera and microphone marks, drawn now and again as its page's capture changes.
    pub fn capture_marks(&self, page: &adw::TabPage, marks: &gtk::Box) {
        MARKS.with_borrow_mut(|all| all.insert(page.clone(), marks.downgrade()));
        self.draw_capture(page);
    }

    /// Watches a page's camera, microphone and screen for its row and the window's foot.
    pub fn watch_capture(self: &Rc<Self>, view: &webkit::WebView, page: &adw::TabPage) {
        for device in ["camera-capture-state", "microphone-capture-state", "display-capture-state"] {
            let (b, p) = (Rc::downgrade(self), page.downgrade());
            view.connect_notify_local(Some(device), move |_, _| {
                if let (Some(b), Some(p)) = (b.upgrade(), p.upgrade()) {
                    b.draw_capture(&p);
                    b.show_sharing();
                }
            });
        }
    }

    /// The pages sharing the screen now, with their hosts; an extension's own (its popup,
    /// background or offscreen document, the Mac's ExtensionCapture) with its name.
    fn sharing(&self) -> Vec<(webkit::WebView, String)> {
        let mut all: Vec<(webkit::WebView, String)> = self
            .pages()
            .iter()
            .filter_map(|page| self.view(page))
            .filter(|view| view.display_capture_state() != Capture::None)
            .map(|view| {
                let host = view.uri().and_then(|u| glib::Uri::parse(&u, glib::UriFlags::NONE).ok()).and_then(|u| u.host()).map_or_else(|| "A page".into(), |h| h.to_string());
                (view, host)
            })
            .collect();
        for e in self.exts.borrow().iter() {
            let own = e.background.iter().chain(e.offscreen.iter()).cloned().chain(e.pages.iter().filter_map(|w| w.upgrade()));
            // The offscreen document is among its pages too: once each.
            for v in own {
                if v.display_capture_state() != Capture::None && !all.iter().any(|(s, _)| *s == v) {
                    all.push((v, e.name.clone()));
                }
            }
        }
        all
    }

    /// The Mac's RecordingIndicator, for sites: while any tab shares the screen, the window's foot
    /// says which, wherever you are, with Stop.
    pub fn show_sharing(&self) {
        let sharing = self.sharing();
        self.share_banner.set_title(&match sharing.as_slice() {
            [(_, host)] => format!("{host} is sharing your screen"),
            many => format!("{} pages are sharing your screen", many.len()),
        });
        self.share_banner.set_revealed(!sharing.is_empty());
    }

    pub fn stop_sharing_button(self: &Rc<Self>) {
        let b = Rc::downgrade(self);
        self.share_banner.connect_button_clicked(move |_| {
            let Some(b) = b.upgrade() else { return };
            for (view, _) in b.sharing() {
                view.set_display_capture_state(Capture::None);
            }
            b.show_sharing();
        });
    }

    fn draw_capture(&self, page: &adw::TabPage) {
        let Some(marks) = MARKS.with_borrow(|all| all.get(page).and_then(glib::WeakRef::upgrade)) else { return };
        while let Some(child) = marks.first_child() {
            marks.remove(&child);
        }
        let Some(view) = self.view(page) else { return };
        // Live, each in the colour of the Mac's own dot for it: green the camera, orange the
        // microphone, the accent the screen.
        for device in 0..3 {
            let (state, on, off, name, colour) = match device {
                0 => (view.camera_capture_state(), "camera-web-symbolic", "camera-disabled-symbolic", "Camera", "success"),
                1 => (view.microphone_capture_state(), "audio-input-microphone-symbolic", "microphone-disabled-symbolic", "Microphone", "warning"),
                _ => (view.display_capture_state(), "video-display-symbolic", "video-display-symbolic", "Screen Sharing", "accent"),
            };
            if state == Capture::None {
                continue;
            }
            let live = state == Capture::Active;
            let mark = gtk::Button::builder()
                .icon_name(if live { on } else { off })
                .tooltip_text(if live { format!("Pause {name}") } else { format!("Resume {name}") })
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular", if live { colour } else { "dim-label" }])
                .build();
            let view = view.clone();
            mark.connect_clicked(move |_| {
                let to = if live { Capture::Muted } else { Capture::Active };
                match device {
                    0 => view.set_camera_capture_state(to),
                    1 => view.set_microphone_capture_state(to),
                    _ => view.set_display_capture_state(to),
                }
            });
            marks.append(&mark);
        }
    }
}
