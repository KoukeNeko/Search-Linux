//! Smaller things the Mac app does: Dusk (dark pages), site styles, tabs that
//! sleep on their own, DNS retries, webmail for mailto: links, and JSON shown
//! readably (Dusk.swift, SiteStyles.swift, Sleep.swift, DNSRetry.swift,
//! Webmail.swift, DataPages.swift).

use crate::{address, store, Browser, NO_CANCEL, WORLD};
use gtk::{gio, glib, prelude::*};
use std::{cell::Cell, rc::Rc};
use webkit::prelude::*;

const JSON_VIEW: &str = include_str!("json.js");

/// Dark for a page drawn light: everything turned over, pictures turned back.
const DUSK: &str = "html{filter:invert(.92) hue-rotate(180deg)!important;background:#fff!important}\
img,video,picture,canvas,iframe,embed,object,svg image,[style*=\"background-image\"]{filter:invert(1) hue-rotate(180deg)!important}";

/// (id, name, compose address with %s for the whole mailto: link).
pub const WEBMAIL: [(&str, &str, &str); 4] = [
    ("", "The desktop's mail program", ""),
    ("gmail", "Gmail", "https://mail.google.com/mail/?extsrc=mailto&url=%s"),
    ("outlook", "Outlook", "https://outlook.live.com/mail/0/deeplink/compose?mailtouri=%s"),
    ("fastmail", "Fastmail", "https://app.fastmail.com/action/compose/?mailto=%s"),
];

impl Browser {
    /// Dusk and your own styles for the sites they are on.
    pub fn extra_styles(&self, content: &webkit::UserContentManager) {
        let sheet = |site: &str, css: &str| {
            let allow = [format!("*://{site}/*"), format!("*://*.{site}/*")];
            webkit::UserStyleSheet::new(css, webkit::UserContentInjectedFrames::TopFrame, webkit::UserStyleLevel::User, &[&allow[0], &allow[1]], &[])
        };
        for site in &self.settings.borrow().dusk {
            content.add_style_sheet(&sheet(site, DUSK));
        }
        for (site, css) in self.site_styles.borrow().iter().filter(|(_, css)| !css.trim().is_empty()) {
            content.add_style_sheet(&sheet(site, css));
        }
    }

    /// Every open page's styles again, after one changed.
    pub fn restyle(&self) {
        let views: Vec<_> = self.state.borrow().values().filter_map(|t| t.view.clone()).collect();
        for view in views {
            if let Some(content) = view.user_content_manager() {
                self.style(&content);
            }
        }
    }

    pub fn toggle_dusk(&self) {
        let Some(site) = address::site(&self.current_url()) else { return };
        let on = {
            let mut s = self.settings.borrow_mut();
            match s.dusk.iter().position(|d| d == &site) {
                Some(i) => {
                    s.dusk.remove(i);
                    false
                }
                None => {
                    s.dusk.push(site);
                    true
                }
            }
        };
        self.save_settings();
        self.state_of("dusk", on);
        self.restyle();
    }

    /// CSS of your own for the site in front.
    pub fn edit_site_style(self: &Rc<Self>) {
        let Some(site) = address::site(&self.current_url()) else { return self.toast("This page has no site to style") };
        let css = self.site_styles.borrow().get(&site).cloned().unwrap_or_default();
        let heading = format!("Style for {site}");
        self.text_dialog(&heading, "CSS, put on this site's pages before they draw.", &css, move |b: &Rc<Browser>, css: String| {
            {
                let mut styles = b.site_styles.borrow_mut();
                if css.trim().is_empty() {
                    styles.remove(&site);
                } else {
                    styles.insert(site.clone(), css);
                }
                store::write("styles.json", &*styles);
            }
            b.restyle();
        });
    }

    /// Every minute: a tab not looked at for long enough gives its page back.
    pub fn watch_sleep(self: &Rc<Self>) {
        let b = Rc::downgrade(self);
        glib::timeout_add_seconds_local(60, move || {
            let Some(b) = b.upgrade() else { return glib::ControlFlow::Break };
            let minutes = b.settings.borrow().sleep_after;
            let now = store::now();
            // The tabs being looked at are seen now.
            let front: Vec<adw::TabPage> = b.current().into_iter().chain(b.pair.borrow().clone().into_iter().flat_map(|(l, r)| [l, r])).collect();
            for page in &front {
                b.tab(page, |t| t.seen = now);
            }
            if minutes > 0 {
                let idle: Vec<adw::TabPage> = b
                    .state
                    .borrow()
                    .iter()
                    .filter(|(_, t)| t.view.as_ref().is_some_and(|v| !v.is_playing_audio()) && now.saturating_sub(t.seen) > u64::from(minutes) * 60)
                    .map(|(p, _)| p.clone())
                    .collect();
                for page in idle.iter().filter(|p| !front.contains(p)) {
                    b.sleep_tab(page);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    /// A page whose site's name didn't resolve is tried again twice, as the network may just be waking.
    pub fn retry_dns(&self, view: &webkit::WebView) {
        let tries = Rc::new(Cell::new(0u32));
        let t = tries.clone();
        view.connect_load_changed(move |_, event| {
            if event == webkit::LoadEvent::Finished {
                t.set(0);
            }
        });
        view.connect_load_failed(move |view, _, uri, error| {
            let unresolved = error.kind::<gio::ResolverError>().is_some() || error.message().contains("resolving");
            if unresolved && tries.get() < 2 && !error.matches(webkit::NetworkError::Cancelled) {
                tries.set(tries.get() + 1);
                let (view, uri) = (view.downgrade(), uri.to_string());
                glib::timeout_add_seconds_local_once(2 * tries.get(), move || {
                    if let Some(view) = view.upgrade() {
                        view.load_uri(&uri);
                    }
                });
                return true;
            }
            false
        });
    }

    /// A mailto: link, in the webmail chosen in Settings. False when it is the desktop's to open.
    pub fn mail_link(self: &Rc<Self>, uri: &str) -> bool {
        let chosen = self.settings.borrow().webmail.clone();
        let Some((_, _, template)) = WEBMAIL.iter().find(|w| w.0 == chosen && !w.2.is_empty()) else { return false };
        self.new_tab(&template.replace("%s", &address::escape(uri)), false);
        true
    }

    /// JSON shown as a tree to fold, rather than one long line.
    pub fn data_page(&self, view: &webkit::WebView) {
        let mime = view.main_resource().and_then(|r| r.response()).and_then(|r| r.mime_type()).unwrap_or_default();
        if mime == "application/json" || mime.ends_with("+json") {
            view.evaluate_javascript(JSON_VIEW, Some(WORLD), None, NO_CANCEL, |_| {});
        }
    }
}
