//! Smaller things the Mac app does: Dusk (dark pages), site styles, tabs that
//! sleep on their own, DNS retries, webmail for mailto: links, and JSON shown
//! readably (Dusk.swift, SiteStyles.swift, Sleep.swift, DNSRetry.swift,
//! Webmail.swift, DataPages.swift).

use crate::{address, store, Browser, NO_CANCEL, WORLD};
use adw::prelude::AdwDialogExt;
use gtk::{gio, glib, prelude::*};
use std::{cell::Cell, rc::Rc};
use webkit::prelude::*;

const JSON_VIEW: &str = include_str!("json.js");

/// Dark pages in their own colours: the Mac app's Dusk page script and colour engine as they are
/// there. It measures the page itself and leaves one already dark alone; the filter shows only
/// until the colours are ready, or where the browser can't do them.
/// What each site measured this session goes in with it (Search's own world, which the page
/// can't read), so a light site's next page is dark from its first frame rather than just after.
fn dusk_source(on: bool) -> String {
    let whole = include_str!("dusk.js").replace("/*COLOURS*/", include_str!("dusk-colours.js"));
    let seen = SEEN.with_borrow(|s| serde_json::to_string(s).unwrap_or_else(|_| "{}".into()));
    format!(r#"(function (host) {{ ({whole})({{"on":{on},"mode":"colours","filter":true,"choice":null,"known":({seen})[host],"host":host}}); }})(location.hostname.toLowerCase().replace(/^www\./,""));"#)
}

/// A frame inside a darkened page darkens itself if it measures light, as on the Mac: it asks,
/// and the page answers whenever it is darkened or let go (see dusk_relay). WebKitGTK can't run
/// a script in one frame, so the answer goes to every frame as a message from the top window.
fn dusk_frames() -> String {
    let run = dusk_source(true);
    format!(
        r#"(function () {{
  if (window.top === window) return;
  var go = function (on) {{
    if (window.__officeDusk) return window.__officeDusk.top(on);
    if (!on) return;
    {run}
    if (window.__officeDusk) window.__officeDusk.top(true);
  }};
  addEventListener('message', function (e) {{
    if (e.source === window.top && e.data && typeof e.data.searchDusk === 'boolean') go(e.data.searchDusk);
  }});
  try {{ webkit.messageHandlers.officeDusk.postMessage({{ frame: true }}); }} catch (e) {{}}
}})();"#
    )
}

/// Whether the page is darkened now, told to every frame in it however deep.
const DUSK_TELL: &str = "window.__officeDusk && (function t(w,on){for(var i=0;i<w.length;i++){try{w[i].postMessage({searchDusk:on},'*');t(w[i],on);}catch(e){}}})(window,window.__officeDusk.state().shown);";

/// Sites Dark pages leaves as made unless darkened by hand (the Mac's Dusk.leftAlone): Google's
/// editors, whose sheet and page are a canvas the darkening can't reach, and Sheets darkened took no
/// edits. With every page darkened, one is darkened only once listed in `dusk` by the View menu.
const LEFT_ALONE: [&str; 1] = ["docs.google.com"];

fn left_alone(site: &str) -> bool {
    LEFT_ALONE.contains(&site)
}

fn dusk_patterns(sites: &[String]) -> Vec<String> {
    sites.iter().flat_map(|s| [format!("*://{s}/*"), format!("*://*.{s}/*")]).collect()
}

/// YouTube's Shorts menu shows the watch page's Ambient mode choice, but the Shorts player reads
/// flags of its own in PREF and can default to on (the Mac's YouTubeAmbient). The page says what
/// PREF holds, on load and on each navigation; Search seeds Shorts' flags from a choice made on a
/// watch page until Shorts has one of its own, in the cookie store, where PREF keeps its expiry.
const AMBIENT: &str = r#"(function () {
  function sync() {
    var prefs = [...document.cookie.matchAll(/(?:^|;\s*)PREF=([^;]*)/g)].map(function (m) { return m[1]; });
    if (prefs.length) try { webkit.messageHandlers.searchYouTubeAmbient.postMessage(JSON.stringify(prefs)); } catch (e) {}
  }
  sync();
  document.addEventListener('yt-navigate-start', sync, true);
})();"#;

/// PREF with the Shorts flags seeded from the watch page's choice, or None when there is no such
/// choice or Shorts has one already.
fn with_shorts_choice(pref: &str) -> Option<String> {
    let mut keys: Vec<String> = pref.split('&').map(String::from).collect();
    let at = keys.iter().position(|k| k.starts_with("f7="))?;
    let flags = u32::from_str_radix(&keys[at][3..], 16).ok()?;
    let (watch_on, watch_chosen, shorts_on, shorts_chosen) = (0x10, 0x40, 0x8000, 0x10000);
    if flags & watch_chosen == 0 || flags & shorts_chosen != 0 {
        return None;
    }
    let updated = (flags & !shorts_on) | shorts_chosen | if flags & watch_on != 0 { shorts_on } else { 0 };
    keys[at] = format!("f7={updated:x}");
    Some(keys.join("&"))
}

pub fn youtube_ambient(view: &webkit::WebView, content: &webkit::UserContentManager) {
    const HOSTS: [&str; 4] = ["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com"];
    let allow = HOSTS.map(|h| format!("*://{h}/*"));
    let allow: Vec<&str> = allow.iter().map(String::as_str).collect();
    content.add_script(&webkit::UserScript::for_world(AMBIENT, webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, WORLD, &allow, &[]));
    content.register_script_message_handler("searchYouTubeAmbient", Some(WORLD));
    let view = view.downgrade();
    content.connect_script_message_received(Some("searchYouTubeAmbient"), move |_, value| {
        let prefs: Vec<String> = serde_json::from_str(&value.to_str()).unwrap_or_default();
        let Some(view) = view.upgrade().filter(|_| prefs.iter().any(|p| with_shorts_choice(p).is_some())) else { return };
        let Some(host) = view.uri().and_then(|u| glib::Uri::parse(&u, glib::UriFlags::NONE).ok()).and_then(|u| u.host()).map(String::from) else { return };
        if !HOSTS.contains(&host.as_str()) {
            return;
        }
        let Some(jar) = view.network_session().and_then(|n| n.cookie_manager()) else { return };
        jar.clone().cookies(&format!("https://{host}/"), NO_CANCEL, move |found| {
            let Ok(found) = found else { return };
            let mut prefs: Vec<_> = found.into_iter().filter_map(|mut c| (c.name().as_deref() == Some("PREF")).then(|| (!c.domain().is_some_and(|d| d.starts_with('.')), c))).collect();
            // The domain cookie over a host-only one, with only f7 changed and the rest kept.
            prefs.sort_by_key(|(host_only, _)| *host_only);
            let Some((_, mut pref)) = prefs.into_iter().next() else { return };
            let Some(value) = pref.value().and_then(|v| with_shorts_choice(&v)) else { return };
            pref.set_value(&value);
            jar.add_cookie(&pref, NO_CANCEL, |_| {});
        });
    });
}

/// The site a page is on as Dusk keys it: no www.
fn dusk_host(uri: &str) -> Option<String> {
    let host = glib::Uri::parse(uri, glib::UriFlags::NONE).ok()?.host()?.to_lowercase();
    Some(host.strip_prefix("www.").map(String::from).unwrap_or(host))
}

const IMAGE_BACKDROP: &str = r#"(() => {
  try {
    if (!/^image\//i.test(document.contentType || "")) return;
    const sheet = new CSSStyleSheet();
    sheet.replaceSync("html, body { background: #1c1c1e !important; }");
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  } catch (_) {}
})();"#;

/// How far a pinch spreads before a peek becomes the tab.
const PINCH_LINE: f64 = 1.3;

/// A peek's size as a pinch spreads it: from its own at the pinch's start to the whole window at
/// the line, never smaller than its own.
fn pinched(base: (i32, i32), full: (i32, i32), scale: f64) -> (i32, i32) {
    let k = ((scale - 1.0) / (PINCH_LINE - 1.0)).clamp(0.0, 1.0);
    let grow = |from: i32, to: i32| from + (f64::from(to.max(from) - from) * k).round() as i32;
    (grow(base.0, full.0), grow(base.1, full.1))
}

thread_local! {
    /// One script shared by every page, so turning it off can take it out of each.
    static AUTOSCROLL: webkit::UserScript = webkit::UserScript::for_world(include_str!("autoscroll.js"), webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::End, WORLD, &[], &[]);
    static KEYS: webkit::UserScript = webkit::UserScript::for_world(include_str!("keys.js"), webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::End, WORLD, &[], &[]);
    /// Global Privacy Control as a page reads it (the Mac's PrivacySignal). In the page's own world, so its scripts see it;
    /// the Sec-GPC header is added by the web process extension (extensions/web_request.rs).
    static GPC: webkit::UserScript = webkit::UserScript::new("Object.defineProperty(Navigator.prototype,'globalPrivacyControl',{get:()=>true,configurable:true});", webkit::UserContentInjectedFrames::AllFrames, webkit::UserScriptInjectionTime::Start, &[], &[]);
    static SELECTION: webkit::UserScript =webkit::UserScript::for_world(include_str!("selection.js"), webkit::UserContentInjectedFrames::AllFrames, webkit::UserScriptInjectionTime::Start, WORLD, &[], &[]);
    /// Form entries typed and not sent, asked before a page is opened again elsewhere (groups.rs).
    static DRAFTS: webkit::UserScript = webkit::UserScript::for_world(include_str!("drafts.js"), webkit::UserContentInjectedFrames::AllFrames, webkit::UserScriptInjectionTime::Start, WORLD, &[], &[]);
    /// A page that changes its icon after loading says to what (the Mac's IconRelay): WebKit asks
    /// for a page's icon once, so Search fetches the new one (live_icon). Changes close together are
    /// one, at most every two seconds; the top page only.
    pub static LIVE_ICON: webkit::UserScript = webkit::UserScript::for_world(r#"(function () {
  if (!document.head) return;
  var timer = null, last = 0;
  var icon = function (n) { return n && n.nodeType === 1 && n.tagName === 'LINK' && /(^|\s)icon(\s|$)/i.test(n.getAttribute('rel') || ''); };
  var now = function () { var href = ''; document.querySelectorAll('link[rel]').forEach(function (l) { if (icon(l) && l.href) href = l.href; }); return href; };
  var told = now();
  var touched = function (r) {
    if (icon(r.target)) return true;
    for (var i = 0; i < r.addedNodes.length; i++) if (icon(r.addedNodes[i])) return true;
    for (var j = 0; j < r.removedNodes.length; j++) if (icon(r.removedNodes[j])) return true;
    return false;
  };
  new MutationObserver(function (records) {
    if (!records.some(touched)) return;
    clearTimeout(timer);
    timer = setTimeout(function () {
      last = Date.now();
      var href = now();
      if (!href || href === told || href.length > 400000) return;
      told = href;
      window.webkit.messageHandlers.search.postMessage(JSON.stringify({ icon: href }));
    }, Math.max(500, 2000 - (Date.now() - last)));
  }).observe(document.head, { childList: true, subtree: true, attributes: true, attributeFilter: ['href', 'rel'] });
})();"#, webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::End, WORLD, &[], &[]);
    /// What selection.js said on the last right-click; the menu takes it.
    static SELECTED: std::cell::RefCell<String> = std::cell::RefCell::default();
    /// Every Dusk script made, by the sites it was for, the one for now last: each page's is
    /// swapped for it when the list changes.
    static DUSK: std::cell::RefCell<Vec<(String, [webkit::UserScript; 2])>> = const { std::cell::RefCell::new(Vec::new()) };
    /// What each site measured this session, true for dark by itself (the Mac's Dusk.seen). Never
    /// written down: kept, it would be a list of every site visited, outside History.
    static SEEN: std::cell::RefCell<std::collections::BTreeMap<String, bool>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    /// The peek open now, and whether it is on screen (see follow_peek).
    static PEEK: std::cell::RefCell<Option<Peek>> = const { std::cell::RefCell::new(None) };
}

struct Peek {
    /// The tab it was opened from.
    from: adw::TabPage,
    dialog: adw::Dialog,
    view: webkit::WebView,
    shown: bool,
}

/// (id, name, compose address with %s for the whole mailto: link).
pub const WEBMAIL: [(&str, &str, &str); 4] = [
    ("", "The desktop's mail program", ""),
    ("gmail", "Gmail", "https://mail.google.com/mail/?extsrc=mailto&url=%s"),
    ("outlook", "Outlook", "https://outlook.live.com/mail/0/deeplink/compose?mailtouri=%s"),
    ("fastmail", "Fastmail", "https://app.fastmail.com/action/compose/?mailto=%s"),
];

/// A file on this computer that reads as text, whatever its name says (the Mac's LocalText): only a
/// `file:` address, a regular file of 5 MB at most, UTF-8 with no NUL in it. Anything else is still downloaded.
pub fn local_text(uri: &str) -> Option<Vec<u8>> {
    let path = uri.starts_with("file:").then(|| gio::File::for_uri(uri).path())??;
    let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() <= 5 << 20)?;
    let data = std::fs::read(&path).ok().filter(|d| d.len() as u64 == meta.len())?;
    (!data.contains(&0) && std::str::from_utf8(&data).is_ok()).then(|| {
        // WebKitGTK reads a plain-text file: page as Latin-1 whatever encoding load_bytes names; a BOM it obeys.
        if data.starts_with(b"\xEF\xBB\xBF") { data } else { [b"\xEF\xBB\xBF".as_slice(), &data].concat() }
    })
}

/// A page's address without its fragment: the page an icon it drew belongs to.
pub fn page_of(uri: &str) -> &str {
    uri.split('#').next().unwrap_or(uri)
}

/// The largest icon fetched, in bytes. Icons are a few kilobytes.
const ICON_MOST: usize = 256 * 1024;

/// The bytes of a `data:` address (a count drawn into the icon by the page is one), base64 or
/// %-escaped; None for anything else.
fn data_uri(uri: &str) -> Option<Vec<u8>> {
    let (meta, body) = uri.strip_prefix("data:")?.split_once(',')?;
    let body = glib::Uri::unescape_bytes(body, None).ok()?;
    let bytes = if meta.to_ascii_lowercase().ends_with(";base64") {
        let text: String = String::from_utf8_lossy(&body).chars().filter(|c| !c.is_whitespace()).collect();
        glib::base64_decode(&text)
    } else {
        body.to_vec()
    };
    (!bytes.is_empty() && bytes.len() <= ICON_MOST).then_some(bytes)
}

impl Browser {
    /// An icon `page`'s page changed to after loading (LIVE_ICON), fetched here as WebKit asks once,
    /// and worn by that tab alone until it goes to another page (the Mac's Tab.liveIcon).
    pub fn live_icon(self: &Rc<Self>, page: &adw::TabPage, href: &str) {
        let Some(at) = self.tab(page, |t| (!t.private).then(|| page_of(&t.url).to_string())).flatten() else { return };
        let (b, p) = (Rc::downgrade(self), page.downgrade());
        let wear = move |bytes: glib::Bytes| {
            let (Some(b), Some(p)) = (b.upgrade(), p.upgrade()) else { return };
            // Gone to another page meanwhile: not that page's icon.
            if page_of(&b.url(&p)) != at {
                return;
            }
            match gtk::gdk::Texture::from_bytes(&bytes) {
                Ok(texture) => {
                    b.tab(&p, |t| t.live_icon = at);
                    p.set_icon(Some(&texture));
                }
                Err(trouble) => eprintln!("search: a page's new icon didn't read: {trouble}"),
            }
        };
        if let Some(bytes) = data_uri(href) {
            return wear(glib::Bytes::from_owned(bytes));
        }
        if !href.starts_with("http://") && !href.starts_with("https://") {
            return;
        }
        use soup::prelude::*;
        // No cookies, as the Mac's Favicons.download fetches an IconRelay change in an ephemeral
        // URLSession: an icon behind a sign-in stays the one WebKit gave, there as here.
        let session = crate::proxy::session();
        session.set_timeout(15);
        let Ok(message) = soup::Message::new("GET", href) else { return };
        let m = message.clone();
        session.send_and_read_async(&message, glib::Priority::LOW, NO_CANCEL, move |got| {
            if let Some(bytes) = got.ok().filter(|b| m.status() == soup::Status::Ok && b.len() <= ICON_MOST) {
                wear(bytes);
            }
        });
    }

    /// The page script says when the page is darkened or let go, and what it measured, and a frame
    /// asks; either way the frames hear from the page. A site measured anew (not in a private tab)
    /// is in every page's script from then on.
    pub fn dusk_relay(self: &Rc<Self>, view: &webkit::WebView, content: &webkit::UserContentManager) {
        content.register_script_message_handler("officeDusk", Some(WORLD));
        let (b, view) = (Rc::downgrade(self), view.downgrade());
        content.connect_script_message_received(Some("officeDusk"), move |_, value| {
            let Some(view) = view.upgrade() else { return };
            view.evaluate_javascript(DUSK_TELL, Some(WORLD), None, NO_CANCEL, |_| {});
            let said: serde_json::Value = value.to_json(0).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
            if said["known"] != true || said.get("frame").is_some() || view.network_session().is_none_or(|n| n.is_ephemeral()) {
                return;
            }
            let (Some(host), Some(dark)) = (view.uri().and_then(|u| dusk_host(&u)), said["dark"].as_bool()) else { return };
            if SEEN.with_borrow_mut(|s| s.insert(host, dark) != Some(dark)) {
                if let Some(b) = b.upgrade() {
                    b.restyle();
                }
            }
        });
    }

    /// Dusk and your own styles for the sites they are on.
    pub fn extra_styles(&self, content: &webkit::UserContentManager) {
        let sheet = |site: &str, css: &str| {
            let allow = [format!("*://{site}/*"), format!("*://*.{site}/*")];
            webkit::UserStyleSheet::new(css, webkit::UserContentInjectedFrames::TopFrame, webkit::UserStyleLevel::User, &[&allow[0], &allow[1]], &[])
        };
        // As on the Mac, only while the desktop is dark: a light page in a light desktop is as meant.
        // Every light page but the sites switched off, or only the sites switched on.
        let (all, on, off) = {
            let s = self.settings.borrow();
            (s.dusk_all, s.dusk.clone(), s.dusk_off.clone())
        };
        let dark = adw::StyleManager::default().is_dark();
        DUSK.with(|made| {
            let mut made = made.borrow_mut();
            for old in made.iter().flat_map(|(_, s)| s) {
                content.remove_script(old);
            }
            if !dark || !all && on.is_empty() {
                return;
            }
            let seen = SEEN.with_borrow(|s| s.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" "));
            let key = if all { format!("all {} {} | {seen}", off.join(" "), on.join(" ")) } else { format!("{} | {seen}", on.join(" ")) };
            if made.last().is_none_or(|(k, _)| *k != key) {
                let alone: Vec<String> = LEFT_ALONE.into_iter().filter(|s| !on.iter().any(|o| o == s)).map(String::from).collect();
                let (allow, block) = if all { (vec![], dusk_patterns(&[off.clone(), alone].concat())) } else { (dusk_patterns(&on), vec![]) };
                let allow: Vec<&str> = allow.iter().map(String::as_str).collect();
                let block: Vec<&str> = block.iter().map(String::as_str).collect();
                let top = webkit::UserScript::for_world(&dusk_source(true), webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, WORLD, &allow, &block);
                let frames = webkit::UserScript::for_world(&dusk_frames(), webkit::UserContentInjectedFrames::AllFrames, webkit::UserScriptInjectionTime::Start, WORLD, &[], &[]);
                made.push((key, [top, frames]));
                // Each site measured makes one: the oldest let go. A page left holding one runs both,
                // which dusk.js takes as one updating the other.
                let extra = made.len().saturating_sub(4);
                made.drain(..extra);
            }
            for script in &made.last().expect("just made").1 {
                content.add_script(script);
            }
        });
        for (site, css) in self.site_styles.borrow().iter().filter(|(_, css)| !css.trim().is_empty()) {
            content.add_style_sheet(&sheet(site, css));
        }
    }

    /// Once per page's content: the test that keeps Dusk off pages already dark.
    pub fn dusk_test(&self, content: &webkit::UserContentManager) {
        SELECTION.with(|s| content.add_script(s));
        DRAFTS.with(|s| content.add_script(s));
        // A picture opened in a tab of its own sits on dark grey, not white (the Mac's ImageBackdrop).
        content.add_script(&webkit::UserScript::for_world(IMAGE_BACKDROP, webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, WORLD, &[], &[]));
        let s = self.settings.borrow();
        for (on, script) in [(s.autoscroll, &AUTOSCROLL), (s.single_keys, &KEYS), (s.privacy_signal, &GPC)] {
            if on {
                script.with(|s| content.add_script(s));
            }
        }
    }

    /// Scrolling with the middle button, turned on or off for every open page and its next loads.
    pub fn set_autoscroll(&self, on: bool) {
        self.page_script(on, &AUTOSCROLL, include_str!("autoscroll.js"), "window.__searchAutoScrollOff = true;");
    }

    /// Single-key shortcuts, the same way.
    pub fn set_single_keys(&self, on: bool) {
        self.page_script(on, &KEYS, include_str!("keys.js"), "window.__searchKeysOff = true;");
    }

    /// Global Privacy Control on or off for every open page, from its next load.
    pub fn set_privacy_signal(&self, on: bool) {
        self.wr_tell();
        for view in self.state.borrow().values().filter_map(|t| t.view.as_ref()) {
            let Some(content) = view.user_content_manager() else { continue };
            GPC.with(|s| if on { content.add_script(s) } else { content.remove_script(s) });
        }
    }

    fn page_script(&self,on: bool, script: &'static std::thread::LocalKey<webkit::UserScript>, source: &str, off: &str) {
        let views: Vec<_> = self.state.borrow().values().filter_map(|t| t.view.clone()).collect();
        for view in views {
            let Some(content) = view.user_content_manager() else { continue };
            script.with(|s| if on { content.add_script(s) } else { content.remove_script(s) });
            view.evaluate_javascript(if on { source } else { off }, Some(WORLD), None, NO_CANCEL, |_| {});
        }
    }

    pub fn keep_selection(&self, text: &str) {
        SELECTED.with(|s| s.replace(text.to_string()));
    }

    /// On selected words: Go to the address they are, and Search for them, each in a new tab
    /// (the Mac's GoToSelection), under WebKit's Copy.
    pub fn selection_menu(&self, menu: &webkit::ContextMenu, hit: &webkit::HitTestResult) {
        let text = SELECTED.with(|s| s.take());
        let text = text.trim();
        if text.is_empty() || !(hit.context_is_selection() || hit.context_is_editable()) {
            return;
        }
        let Some(action) = self.window.lookup_action("open-tab") else { return };
        let short = |s: &str, n: usize| if s.chars().count() > n { s.chars().take(n / 2).chain(['…']).chain(s.chars().skip(s.chars().count() - n / 2 + 1)).collect() } else { s.to_string() };
        let mut at = menu.n_items().min(1);
        if let Some(url) = address::in_selection(text) {
            let shown = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest).trim_end_matches('/');
            menu.insert(&webkit::ContextMenuItem::from_gaction(&action, &format!("Go to {}", short(shown, 40)), Some(&url.to_variant())), at as i32);
            at += 1;
        }
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let s = self.settings.borrow();
        let search = address::search(&words, &s.engine, &s.custom_engine);
        menu.insert(&webkit::ContextMenuItem::from_gaction(&action, &format!("Search for “{}”", short(&words, 30)), Some(&search.to_variant())), at as i32);
    }

    /// A single key a page let through: J, K, D, V, / or Space.
    pub fn single_key(&self, page: &adw::TabPage, key: &str) {
        if !self.settings.borrow().single_keys || self.current().as_ref() != Some(page) {
            return;
        }
        match key {
            "j" => self.run_command("win.next-tab"),
            "k" => self.run_command("win.previous-tab"),
            "d" => self.run_command("win.close-tab"),
            "v" => self.run_command("win.split"),
            "/" | "space" => self.run_command("win.new-tab"),
            _ => {}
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
            // Every light page: the sites switched off are kept. Only some, or one left alone: the sites switched on.
            let all = s.dusk_all && !left_alone(&site);
            let list = if all { &mut s.dusk_off } else { &mut s.dusk };
            let listed = match list.iter().position(|d| d == &site) {
                Some(i) => {
                    list.remove(i);
                    false
                }
                None => {
                    list.push(site);
                    true
                }
            };
            listed != all
        };
        self.save_settings();
        self.state_of("dusk", on);
        self.restyle();
        // The page in front at once; the next ones have the script from the start. Its frames
        // hear of it from the page (dusk_relay).
        if let (Some(view), true) = (self.current_view(), adw::StyleManager::default().is_dark()) {
            view.evaluate_javascript(&dusk_source(on), Some(WORLD), None, NO_CANCEL, |_| {});
        }
    }

    /// Whether the site's pages are darkened, when they measure light.
    pub fn dusk_on(&self, site: &str) -> bool {
        let s = self.settings.borrow();
        if s.dusk_all && !left_alone(site) { !s.dusk_off.iter().any(|d| d == site) } else { s.dusk.iter().any(|d| d == site) }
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

    /// Every minute: a tab not looked at for long enough gives its page back. Not one playing
    /// sound, using the camera, microphone or screen, or holding something typed (the Mac's busy).
    pub fn watch_sleep(self: &Rc<Self>) {
        let b = Rc::downgrade(self);
        glib::timeout_add_seconds_local(60, move || {
            let Some(b) = b.upgrade() else { return glib::ControlFlow::Break };
            let minutes = b.settings.borrow().sleep_after;
            let now = store::now();
            // The tabs being looked at are seen now.
            let front: Vec<adw::TabPage> = b.current().into_iter().chain(b.pair.borrow().clone()).collect();
            for page in &front {
                b.tab(page, |t| t.seen = now);
            }
            b.close_idle(&front, now);
            if minutes > 0 {
                let idle: Vec<adw::TabPage> = b
                    .state
                    .borrow()
                    .iter()
                    .filter(|(_, t)| t.view.as_ref().is_some_and(|v| !v.is_playing_audio() && !on_a_call(v)) && left_long_enough(now, t.seen, t.heard, u64::from(minutes) * 60))
                    .map(|(p, _)| p.clone())
                    .collect();
                // Something typed and not sent keeps a tab awake (the Mac's sleep).
                for page in idle.iter().filter(|p| !front.contains(p)) {
                    b.sleep_unless_typed(page, false);
                }
            }
            glib::ControlFlow::Continue
        });
    }

    /// The peek as the tab in front changes (Peek.swift's followPeek): with Peek stays with its
    /// tab, hidden and muted behind another tab and back with its own; without, put away.
    pub fn follow_peek(&self) {
        let Some((from, dialog, view, shown)) = PEEK.with_borrow(|p| p.as_ref().map(|p| (p.from.clone(), p.dialog.clone(), p.view.clone(), p.shown))) else { return };
        // Another window's peek is that window's to follow.
        if from.child().ancestor(adw::TabView::static_type()).is_some_and(|tabs| tabs != *self.tabs.upcast_ref::<gtk::Widget>()) {
            return;
        }
        let front = self.current().as_ref() == Some(&from);
        let gone = !self.state.borrow().contains_key(&from);
        if !self.settings.borrow().peek_stays || gone {
            if !front || gone {
                PEEK.take();
                dialog.close();
            }
            return;
        }
        if front != shown {
            PEEK.with_borrow_mut(|p| p.as_mut().map(|p| p.shown = front));
            view.set_is_muted(!front);
            if front {
                dialog.present(Some(&self.window));
            } else {
                dialog.close();
            }
        }
    }

    /// Peek (Peek.swift): a Shift-clicked link opens over the page, 82% by 86% of the window,
    /// the page dimmed behind; Escape or a click outside closes it, Open as Tab or a pinch
    /// spread past the line keeps it.
    pub fn peek(self: &Rc<Self>, url: &str, private: bool) {
        if let Some(old) = PEEK.with_borrow_mut(Option::take) {
            old.dialog.close();
        }
        let network = if private { webkit::NetworkSession::new_ephemeral() } else { self.space_network() };
        if private {
            crate::proxy::attach(&network);
        }
        let view = webkit::WebView::builder().web_context(&self.context).settings(&self.web_settings).network_session(&network).vexpand(true).build();
        if let Some(filter) = self.filter.borrow().as_ref().filter(|_| self.settings.borrow().shield) {
            if let Some(content) = view.user_content_manager() {
                content.add_filter(filter);
            }
        }
        view.load_uri(url);
        let title = adw::WindowTitle::new(&address::pretty(url), "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        let keep = gtk::Button::builder().label("Open as Tab").tooltip_text("Ctrl+Return").css_classes(["suggested-action"]).build();
        header.pack_start(&keep);
        view.connect_title_notify(move |v| title.set_title(&v.title().unwrap_or_default()));
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&header);
        bars.set_content(Some(&view));
        let (w, h) = (self.window.width(), self.window.height());
        let dialog = adw::Dialog::builder().child(&bars).content_width(w * 82 / 100).content_height(h * 86 / 100).build();
        let (b, d, v) = (self.clone(), dialog.clone(), view.clone());
        let open = Rc::new(move || {
            let url = v.uri().map(String::from).unwrap_or_default();
            d.close();
            if !url.is_empty() {
                let page = b.add_page(&url, None, private, b.current().as_ref());
                b.tabs.set_selected_page(&page);
            }
        });
        let o = open.clone();
        keep.connect_clicked(move |_| o());
        let o2 = open.clone();
        let keys = gtk::EventControllerKey::new();
        // Before the page: the tab keys go on working with the peek up, so it can stay with its tab.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let tabs = self.tabs.clone();
        keys.connect_key_pressed(move |_, key, _, state| {
            use gtk::gdk::{Key, ModifierType};
            if key == Key::Return && state.contains(ModifierType::CONTROL_MASK) {
                open();
                return glib::Propagation::Stop;
            }
            if state.contains(ModifierType::CONTROL_MASK) {
                let back = state.contains(ModifierType::SHIFT_MASK);
                match key {
                    Key::Tab | Key::ISO_Left_Tab if back => tabs.select_previous_page(),
                    Key::Tab | Key::Page_Down => tabs.select_next_page(),
                    Key::Page_Up => tabs.select_previous_page(),
                    _ => return glib::Propagation::Proceed,
                };
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        dialog.add_controller(keys);
        // A pinch spread past the line: the panel's page becomes the tab, the zoom seen to its end.
        // Short of it, the panel grows with the fingers towards the whole window, as the Mac's,
        // and goes back to its size when they let go.
        let pinch = gtk::GestureZoom::new();
        // Before the page, and claimed: else the page's own zoom takes the pinch.
        pinch.set_propagation_phase(gtk::PropagationPhase::Capture);
        pinch.connect_begin(|g, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
        });
        let grown = Rc::new(std::cell::Cell::new(false));
        let (base, full) = ((w * 82 / 100, h * 86 / 100), (w, h));
        let d = dialog.downgrade();
        pinch.connect_scale_changed(move |_, scale| {
            if scale > PINCH_LINE {
                if !grown.replace(true) {
                    o2();
                }
                return;
            }
            if let Some(d) = d.upgrade() {
                let (width, height) = pinched(base, full, scale);
                d.set_content_width(width);
                d.set_content_height(height);
            }
        });
        let d = dialog.downgrade();
        pinch.connect_end(move |_, _| {
            if let Some(d) = d.upgrade() {
                d.set_content_width(base.0);
                d.set_content_height(base.1);
            }
        });
        bars.add_controller(pinch);
        // Closed by its owner, not hidden behind another tab: the peek is gone.
        dialog.connect_closed(|_| {
            PEEK.with_borrow_mut(|p| {
                if p.as_ref().is_some_and(|p| p.shown) {
                    *p = None;
                }
            });
        });
        if let Some(from) = self.current() {
            PEEK.replace(Some(Peek { from, dialog: dialog.clone(), view, shown: true }));
        }
        dialog.present(Some(&self.window));
    }

    /// A Wi-Fi network that wants a sign-in first (CaptivePortal.swift): NetworkManager already
    /// asks the internet each time the network changes, and GIO says what it found.
    pub fn watch_portal(self: &Rc<Self>) {
        let monitor = gio::NetworkMonitor::default();
        let b = Rc::downgrade(self);
        let check = move |monitor: &gio::NetworkMonitor| {
            let Some(b) = b.upgrade() else { return };
            let portal = b.settings.borrow().captive_portal && monitor.connectivity() == gio::NetworkConnectivity::Portal;
            b.portal_banner.set_revealed(portal);
        };
        check(&monitor);
        let again = check.clone();
        monitor.connect_connectivity_notify(move |m| again(m));
        monitor.connect_network_changed(move |m, _| check(m));
        let b = self.clone();
        // Any plain http address: the network answers it with its sign-in page.
        self.portal_banner.connect_button_clicked(move |banner| {
            banner.set_revealed(false);
            b.new_tab("http://captive.apple.com/", false);
        });
    }

    /// Tabs left alone for longer than Settings says close by themselves, into the archive (Closing.swift).
    /// Never the ones in front, pinned, renamed, private, blank, or playing sound.
    pub fn close_idle(&self, front: &[adw::TabPage], now: u64) {
        let hours = u64::from(self.settings.borrow().close_after);
        if hours == 0 {
            return;
        }
        let gone: Vec<(adw::TabPage, String)> = self
            .state
            .borrow()
            .iter()
            .filter(|(p, t)| !front.contains(p) && !p.is_pinned() && !t.named && !t.private && !t.url.is_empty() && now.saturating_sub(t.seen) > hours * 3600)
            .filter(|(_, t)| t.view.as_ref().is_none_or(|v| !v.is_playing_audio()))
            .map(|(p, t)| (p.clone(), t.url.clone()))
            .collect();
        if gone.is_empty() {
            return;
        }
        let mut archive: Vec<store::Archived> = store::read("archive.json");
        for (page, url) in &gone {
            archive.insert(0, store::Archived { url: url.clone(), title: page.title().into(), closed: now });
        }
        // Thirty days, five hundred at most, as on the Mac.
        archive.retain(|a| now.saturating_sub(a.closed) < 30 * 86_400);
        archive.truncate(500);
        store::write("archive.json", &archive);
        for (page, _) in gone {
            self.tabs.close_page(&page);
        }
    }

    /// History → Archived Tabs: what Search closed by itself; a click opens it again.
    pub fn show_archive(self: &Rc<Self>) {
        self.panel(
            "Archived Tabs",
            "Tabs Search closes by itself show here for 30 days. Turn that on in Settings.",
            |_| {
                let archive: Vec<store::Archived> = store::read("archive.json");
                archive.iter().map(|a| crate::Item { title: if a.title.is_empty() { a.url.clone() } else { a.title.clone() }, subtitle: address::editable(&a.url), key: a.url.clone() }).collect()
            },
            |b, url| {
                let mut archive: Vec<store::Archived> = store::read("archive.json");
                archive.retain(|a| a.url != url);
                store::write("archive.json", &archive);
                b.open(url);
            },
            Some(Rc::new(|_: &Rc<Browser>, url: &str| {
                let mut archive: Vec<store::Archived> = store::read("archive.json");
                archive.retain(|a| a.url != url);
                store::write("archive.json", &archive);
            })),
        );
    }

    /// A page whose site's name didn't resolve is tried again twice, as the network may just be waking.
    pub fn retry_dns(&self, view: &webkit::WebView) {
        let tries = Rc::new(Cell::new(0u32));
        // Bumped by every load that starts, so a retry due after you went elsewhere is dropped.
        let loads = Rc::new(Cell::new(0u64));
        let (t, l) = (tries.clone(), loads.clone());
        view.connect_load_changed(move |_, event| match event {
            // Finished also follows a failed load, so only a page that committed resets the tries.
            webkit::LoadEvent::Committed => t.set(0),
            webkit::LoadEvent::Started => l.set(l.get() + 1),
            _ => {}
        });
        view.connect_load_failed(move |view, _, uri, error| {
            // WebKitGTK 2.5x's network process hands a lookup that failed on as GIO's "cancelled" (a stop
            // of yours is WebKit's own NetworkError::Cancelled, left alone below); libsoup alone says resolver.
            let unresolved = error.kind::<gio::ResolverError>().is_some() || error.message().contains("resolving") || error.matches(gio::IOErrorEnum::Cancelled);
            if unresolved && tries.get() < 2 && !error.matches(webkit::NetworkError::Cancelled) {
                tries.set(tries.get() + 1);
                let (view, uri, loads, at) = (view.downgrade(), uri.to_string(), loads.clone(), loads.get());
                glib::timeout_add_seconds_local_once(2 * tries.get(), move || {
                    if let Some(view) = view.upgrade().filter(|_| loads.get() == at) {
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

/// A page using the camera, the microphone or the screen: a call goes on behind (the Mac's busy).
fn on_a_call(view: &webkit::WebView) -> bool {
    let none = webkit::MediaCaptureState::None;
    view.camera_capture_state() != none || view.microphone_capture_state() != none || view.display_capture_state() != none
}

/// Whether a tab has been left `wait` seconds since it was looked at (`seen`) and, a page that
/// played sound, at least two hours since it was last heard, so a paused player is still where it
/// was when you come back (the Mac's leftLongEnough, #1906). `heard` 0 is never.
pub fn left_long_enough(now: u64, seen: u64, heard: u64, wait: u64) -> bool {
    now.saturating_sub(seen) > wait && (heard == 0 || now.saturating_sub(heard) >= wait.max(2 * 3600))
}

/// One more death of a page's process at `now` (µs): whether loading it again is still worth it.
/// Twice in a minute, yes; more, it would only die again (the Mac's CrashCount).
pub fn another_crash(times: &mut Vec<i64>, now: i64) -> bool {
    times.retain(|t| now - t < 60_000_000);
    times.push(now);
    times.len() <= 2
}

/// What a page that kept crashing shows instead, with Try Again, which asks for its address again
/// (the Mac's PageEnd.message; WebKit reloads a page put in place as about:blank). No title of its
/// own, so the tab and its history keep the page's.
pub fn crashed_page(uri: &str, memory: bool) -> String {
    let said = if memory { "This page kept running out of memory." } else { "This page kept crashing." };
    let uri = serde_json::to_string(uri).unwrap_or_default().replace("</", "<\\/");
    format!(
        "<!doctype html><meta charset=utf-8><meta name=color-scheme content='light dark'>\
         <body style='font:15px system-ui,sans-serif;display:grid;place-items:center;height:90vh;margin:0'>\
         <div style='text-align:center'><p style='font-size:20px;font-weight:600'>{said}</p>\
         <button id=again style='font:inherit;padding:6px 18px'>Try Again</button></div>\
         <script>again.onclick = () => location.replace({uri})</script>"
    )
}

/// Whether WebKit loads an address itself: the Mac's list, with what WebKitGTK serves of its own.
/// Anything else is an address for another app (Browser.handOff). A `javascript:` one stays WebKit's.
pub fn web_scheme(uri: &str) -> bool {
    glib::Uri::peek_scheme(uri).is_none_or(|s| ["http", "https", "file", "about", "data", "blob", "javascript", "resource", "webkit-pdfjs-viewer", crate::extensions::SCHEME].contains(&s.as_str()))
}

#[cfg(test)]
mod tests {
    use gtk::prelude::FileExt;

    #[test]
    fn a_paused_player_sleeps_late() {
        use super::left_long_enough;
        let (now, hour) = (100_000, 3600);
        assert!(left_long_enough(now, now - hour, 0, 1800));
        assert!(!left_long_enough(now, now - 60, 0, 1800));
        // Heard an hour ago: two hours from then, whatever the wait.
        assert!(!left_long_enough(now, now - hour, now - hour, 1800));
        assert!(left_long_enough(now, now - 3 * hour, now - 2 * hour, 1800));
        // A wait longer than two hours is the wait.
        assert!(!left_long_enough(now, now - 4 * hour, now - 2 * hour - 1, 3 * hour));
    }

    #[test]
    fn crashes_in_a_minute() {
        use super::another_crash;
        let mut times = Vec::new();
        let s = 1_000_000;
        // Loaded again after the first and the second; the third in a minute gives up.
        assert!(another_crash(&mut times, 0));
        assert!(another_crash(&mut times, 10 * s));
        assert!(!another_crash(&mut times, 20 * s));
        // A minute after the first two, it is worth another go.
        assert!(another_crash(&mut times, 81 * s));
    }

    #[test]
    fn other_apps() {
        use super::web_scheme;
        for app in ["zoommtg://zoom.us/join?confno=1", "sv4app://open", "MAILTO:a@b.example", "tel:+15551234"] {
            assert!(!web_scheme(app), "{app}");
        }
        for web in ["https://a.example/", "HTTP://a.example/", "file:///tmp/x", "about:blank", "javascript:void(0)", "chrome-extension://abc/p.html", "data:text/plain,x", ""] {
            assert!(web_scheme(web), "{web}");
        }
    }

    #[test]
    fn local_text() {
        let dir = std::env::temp_dir().join(format!("search-local-text-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (text, binary) = (dir.join("notes.conf"), dir.join("blob.bin"));
        std::fs::write(&text, "key = value\n").unwrap();
        std::fs::write(&binary, [0x7f, b'E', 0, 1]).unwrap();
        let uri = |p: &std::path::Path| gtk::gio::File::for_path(p).uri().to_string();
        assert_eq!(super::local_text(&uri(&text)).as_deref(), Some(&b"\xEF\xBB\xBFkey = value\n"[..]));
        assert_eq!(super::local_text(&uri(&binary)), None);
        assert_eq!(super::local_text(&uri(&dir)), None);
        assert_eq!(super::local_text("https://example.com/notes.conf"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn icon_addresses() {
        use super::{data_uri, page_of};
        assert_eq!(data_uri("data:image/png;base64,iVBO Rw0K").as_deref(), Some(&b"\x89PNG\r\n"[..]));
        assert_eq!(data_uri("data:image/svg+xml,%3Csvg%2F%3E").as_deref(), Some(&b"<svg/>"[..]));
        assert_eq!(data_uri("data:image/png;base64,"), None, "nothing in it");
        assert_eq!(data_uri("https://example.org/icon.png"), None);
        assert_eq!(page_of("https://mail.example.org/u/0/#inbox"), "https://mail.example.org/u/0/");
        assert_eq!(page_of("https://example.org/"), "https://example.org/");
    }

    #[test]
    fn pinch_grows_peek() {
        use super::pinched;
        assert_eq!(pinched((984, 688), (1200, 800), 1.0), (984, 688));
        assert_eq!(pinched((984, 688), (1200, 800), 0.7), (984, 688), "pinched in, it keeps its size");
        assert_eq!(pinched((984, 688), (1200, 800), 1.15), (1092, 744), "half way to the line, half way to the window");
        assert_eq!(pinched((984, 688), (1200, 800), 2.0), (1200, 800));
    }

    #[test]
    fn shorts_ambient() {
        // Chosen on a watch page: Shorts takes it, and has a choice of its own from then.
        assert_eq!(super::with_shorts_choice("tz=Asia.Taipei&f7=50&f6=40000000").as_deref(), Some("tz=Asia.Taipei&f7=18050&f6=40000000"));
        assert_eq!(super::with_shorts_choice("f7=8040").as_deref(), Some("f7=10040"));
        // Never chosen, or Shorts chose already.
        assert_eq!(super::with_shorts_choice("f7=10"), None);
        assert_eq!(super::with_shorts_choice("f7=18050"), None);
        assert_eq!(super::with_shorts_choice("f6=40000000"), None);
    }
}
