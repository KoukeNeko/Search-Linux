//! Settings › Privacy › Proxy (the Mac's Proxy.swift): an HTTP or SOCKS5 proxy everything Search
//! fetches goes through, pages and its own requests (suggestions, filter lists, extensions) alike,
//! or the desktop's own when it is off. A proxy that only covered pages would be worse than none.
//! This computer and .local names stay direct; a proxy that can't be reached fails rather than
//! going direct, since GLib's resolver is given no fallback. Its password is in the keyring.

use crate::{store::Proxy, Browser};
use adw::prelude::*;
use gtk::{gio, glib};
use soup::prelude::*;
use std::{cell::RefCell, rc::Rc};

const DIRECT: [&str; 4] = ["localhost", "127.0.0.1", "::1", "*.local"];

/// A proxy's address, the hosts that go around it, and other proxies for some schemes.
type Way = (String, Vec<String>, Vec<(String, String)>);

/// Where the extension's proxy is kept, so it holds over a restart as in Chrome.
const KEPT: &str = "extension-proxy.json";

thread_local! {
    /// What is used now, None for the desktop's own: an extension's, or else Settings'.
    static NOW: RefCell<Option<Way>> = const { RefCell::new(None) };
    /// Settings' address with its credential, and that password.
    static USER: RefCell<Option<String>> = const { RefCell::new(None) };
    static PASSWORD: RefCell<String> = const { RefCell::new(String::new()) };
    /// The extension that set one (chrome.proxy.settings), its way and the value it set.
    static EXTENSION: RefCell<Option<(String, Way, serde_json::Value)>> = const { RefCell::new(None) };
    static SESSIONS: RefCell<Vec<glib::WeakRef<webkit::NetworkSession>>> = const { RefCell::new(Vec::new()) };
}

/// The keyring "site" the password is kept under, one a profile: a sign-in never has it.
fn key() -> String {
    format!("search:proxy:{}", crate::store::profile())
}

/// The host on its own, brackets off an IPv6 address; None when a scheme, port, path or user
/// came with it ("localhost:8080" would pass and then resolve to nothing).
fn bare(host: &str) -> Option<&str> {
    let text = host.trim();
    let text = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(text);
    if text.is_empty() || text.contains(char::is_whitespace) || text.contains(['/', '@']) {
        return None;
    }
    (!text.contains(':') || text.parse::<std::net::Ipv6Addr>().is_ok()).then_some(text)
}

/// What Settings says is wrong, or None when it can be used.
pub fn problem(p: &Proxy) -> Option<&'static str> {
    if p.mode.is_empty() {
        return None;
    }
    if bare(&p.host).is_none() {
        return Some("Enter a host name or IP address on its own, without a scheme, a port or a path.");
    }
    match p.port.trim().parse::<u16>() {
        Ok(n) if n > 0 => None,
        _ => Some("Enter a port from 1 to 65535."),
    }
}

/// socks5://user:password@host:port, or None for the desktop's own: a proxy is whole and used, or absent.
pub fn uri(p: &Proxy, password: &str) -> Option<String> {
    if p.mode.is_empty() || problem(p).is_some() {
        return None;
    }
    let host = bare(&p.host)?;
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
    let scheme = if p.mode == "socks5" { "socks5" } else { "http" };
    let user = p.user.trim();
    let who = if user.is_empty() { String::new() } else { format!("{}:{}@", glib::Uri::escape_string(user, None, false), glib::Uri::escape_string(password, None, false)) };
    Some(format!("{scheme}://{who}{host}:{}", p.port.trim()))
}

fn around(way: &Way) -> Vec<&str> {
    way.1.iter().map(String::as_str).collect()
}

fn stamp(session: &webkit::NetworkSession, now: Option<&Way>) {
    match now {
        Some(way) => {
            let mut settings = webkit::NetworkProxySettings::new(Some(&way.0), &around(way));
            for (scheme, uri) in &way.2 {
                settings.add_proxy_for_scheme(scheme, uri);
            }
            session.set_proxy_settings(webkit::NetworkProxyMode::Custom, Some(&settings))
        }
        None => session.set_proxy_settings(webkit::NetworkProxyMode::Default, None),
    }
}

/// Put on a session of pages as it is made, and again whenever the proxy changes. With none,
/// WebKit's own is left alone, as on the Mac: setting it starts the network process for nothing.
pub fn attach(session: &webkit::NetworkSession) {
    if let Some(now) = NOW.with_borrow(Clone::clone) {
        stamp(session, Some(&now));
    }
    SESSIONS.with_borrow_mut(|all| {
        all.retain(|s| s.upgrade().is_some());
        all.push(session.downgrade());
    });
}

/// An extension's proxy over Settings', as in Chrome; every session told when that changes.
fn restamp() {
    let user = USER.with_borrow(|u| u.clone().map(|uri| (uri, DIRECT.map(String::from).to_vec(), vec![])));
    let now = EXTENSION.with_borrow(|e| e.as_ref().map(|e| e.1.clone())).or(user);
    if NOW.replace(now.clone()) == now {
        return;
    }
    let sessions: Vec<_> = SESSIONS.with_borrow(|all| all.iter().filter_map(|s| s.upgrade()).collect());
    for session in sessions {
        stamp(&session, now.as_ref());
    }
}

fn keep(user: Option<String>, password: String) {
    PASSWORD.replace(password);
    USER.replace(user);
    restamp();
}

/// A session for Search's own requests, through the proxy when there is one.
pub fn session() -> soup::Session {
    let session = soup::Session::new();
    if let Some(way) = NOW.with_borrow(Clone::clone) {
        let resolver = gio::SimpleProxyResolver::new(Some(&way.0), around(&way).as_slice());
        if let Some(simple) = resolver.downcast_ref::<gio::SimpleProxyResolver>() {
            for (scheme, uri) in &way.2 {
                simple.set_uri_proxy(scheme, uri);
            }
        }
        session.set_proxy_resolver(Some(&resolver));
    }
    session
}

/// What chrome.proxy.settings.set asks for, as Search can follow it: Ok(None) for the system's
/// (Settings' here), "direct://" for none, HTTP or SOCKS5 proxies with their bypass list: one for
/// everything, or one for each of http, https and ftp with a fallback for the rest (direct without
/// one), WebSockets going as their scheme's page does. A PAC script, auto-detection and an HTTPS
/// or SOCKS4 proxy are refused, so the extension hears so.
fn extension_way(value: &serde_json::Value) -> Result<Option<Way>, String> {
    let bypass = |rules: &serde_json::Value| {
        let mut all: Vec<String> = DIRECT.map(String::from).to_vec();
        all.extend(rules["bypassList"].as_array().into_iter().flatten().filter_map(|h| h.as_str()).filter(|h| *h != "<local>").map(String::from));
        all
    };
    let server = |server: &serde_json::Value| -> Result<String, String> {
        let scheme = server["scheme"].as_str().unwrap_or("http");
        if !matches!(scheme, "http" | "socks5") {
            return Err(format!("A {scheme} proxy can't be used in Search, only http and socks5"));
        }
        let host = server["host"].as_str().and_then(bare).ok_or("The proxy's host isn't a host name or address")?;
        let host = if host.contains(':') { format!("[{host}]") } else { host.to_string() };
        let port = server["port"].as_u64().unwrap_or(if scheme == "http" { 80 } else { 1080 });
        if !(1..=65535).contains(&port) {
            return Err("The proxy's port isn't from 1 to 65535".into());
        }
        Ok(format!("{scheme}://{host}:{port}"))
    };
    match value["mode"].as_str().unwrap_or("") {
        "system" => Ok(None),
        "direct" => Ok(Some(("direct://".into(), vec![], vec![]))),
        "fixed_servers" => {
            let rules = &value["rules"];
            if rules["singleProxy"].is_object() {
                return Ok(Some((server(&rules["singleProxy"])?, bypass(rules), vec![])));
            }
            let mut schemes = vec![];
            for (key, names) in [("proxyForHttp", ["http", "ws"]), ("proxyForHttps", ["https", "wss"]), ("proxyForFtp", ["ftp", ""])] {
                if rules[key].is_object() {
                    let uri = server(&rules[key])?;
                    schemes.extend(names.iter().filter(|n| !n.is_empty()).map(|n| (n.to_string(), uri.clone())));
                }
            }
            let fallback = if rules["fallbackProxy"].is_object() { server(&rules["fallbackProxy"])? } else { "direct://".into() };
            if schemes.is_empty() && fallback == "direct://" {
                return Err("No proxy server was given".into());
            }
            Ok(Some((fallback, bypass(rules), schemes)))
        }
        mode => Err(format!("Proxy mode {mode:?} can't be followed in Search: only direct, system and fixed_servers")),
    }
}

/// chrome.proxy.settings.set from an extension with the "proxy" permission.
pub fn extension_set(id: &str, value: &serde_json::Value) -> Result<(), String> {
    match extension_way(value)? {
        Some(way) => {
            EXTENSION.replace(Some((id.to_string(), way, value.clone())));
            crate::store::write(KEPT, &serde_json::json!({"id": id, "value": value}));
            restamp();
        }
        None => extension_clear(id),
    }
    Ok(())
}

/// chrome.proxy.settings.clear, and an extension removed or turned off: Settings' again, if it was this one's.
pub fn extension_clear(id: &str) {
    if EXTENSION.with_borrow_mut(|e| e.take_if(|e| e.0 == id)).is_some() {
        crate::store::write(KEPT, &serde_json::Value::Null);
    }
    restamp();
}

/// At start, before any page loads: the proxy an extension set last time, if `enabled` says it
/// is still installed, on and allowed one; nothing ever goes out around it.
pub fn extension_restore(enabled: impl Fn(&str) -> bool) {
    let kept: serde_json::Value = crate::store::read(KEPT);
    match kept["id"].as_str() {
        Some(id) if enabled(id) => drop(extension_set(id, &kept["value"])),
        Some(_) => crate::store::write(KEPT, &serde_json::Value::Null),
        None => {}
    }
}

/// The extension whose proxy is in use, if one's is.
pub fn extension_owner() -> Option<String> {
    EXTENSION.with_borrow(|e| e.as_ref().map(|e| e.0.clone()))
}

/// chrome.proxy.settings.get, as Chrome answers it.
pub fn extension_get(id: &str) -> serde_json::Value {
    EXTENSION.with_borrow(|e| match e {
        Some((who, _, value)) if who == id => serde_json::json!({"value": value, "levelOfControl": "controlled_by_this_extension"}),
        Some(_) => serde_json::json!({"value": {"mode": "system"}, "levelOfControl": "controlled_by_other_extensions"}),
        None => serde_json::json!({"value": {"mode": "system"}, "levelOfControl": "controllable_by_this_extension"}),
    })
}

pub fn password() -> String {
    PASSWORD.with_borrow(Clone::clone)
}

/// At start: the proxy at once without its password, so nothing goes out directly while the
/// keyring is asked (unlocking it if it must), then with it.
pub fn start(p: &Proxy) {
    keep(uri(p, ""), String::new());
    if USER.with_borrow(Option::is_some) && !p.user.trim().is_empty() {
        let p = p.clone();
        crate::secrets::find(&key(), move |found| {
            let password = found.unwrap_or_default();
            keep(uri(&p, &password), password);
        });
    }
}

impl Browser {
    /// Settings' Apply: the password first, so a keyring that refuses leaves the proxy as it was.
    pub fn apply_proxy(self: &Rc<Self>, p: Proxy, password: String, dialog: &adw::PreferencesDialog) {
        let say = {
            let dialog = dialog.clone();
            move |text: &str| dialog.add_toast(adw::Toast::new(text))
        };
        if let Some(problem) = problem(&p) {
            return say(problem);
        }
        let password = if p.mode.is_empty() || p.user.trim().is_empty() { String::new() } else { password };
        let (b, told) = (self.clone(), say.clone());
        let finish = move |p: Proxy, password: String| {
            let off = p.mode.is_empty();
            keep(uri(&p, &password), password);
            b.settings.borrow_mut().proxy = p;
            b.save_settings();
            told(if off { "Proxy turned off" } else { "Proxy applied. Reload a page to fetch it through the proxy" });
        };
        crate::secrets::forget(&key());
        if password.is_empty() {
            return finish(p, password);
        }
        let (user, secret) = (p.user.trim().to_string(), password.clone());
        crate::secrets::save(&key(), &user, &secret, move |kept| match kept {
            Ok(()) => finish(p, password),
            Err(trouble) => say(&format!("The proxy password couldn't be kept in the keyring: {trouble}")),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let p = |mode: &str, host: &str, port: &str, user: &str| Proxy { mode: mode.into(), host: host.into(), port: port.into(), user: user.into() };
        assert_eq!(uri(&p("", "x", "1", ""), "").as_deref(), None);
        assert_eq!(uri(&p("socks5", "127.0.0.1", "1080", ""), "").as_deref(), Some("socks5://127.0.0.1:1080"));
        assert_eq!(uri(&p("http", " [::1] ", "8080", "a b"), "p@ss:").as_deref(), Some("http://a%20b:p%40ss%3A@[::1]:8080"));
        assert!(problem(&p("http", "localhost:8080", "1", "")).is_some());
        assert!(problem(&p("http", "http://x", "1", "")).is_some());
        assert!(problem(&p("http", "x", "0", "")).is_some());
        assert!(problem(&p("http", "x", "70000", "")).is_some());
        assert!(uri(&p("http", "proxy.lan", "", ""), "").is_none());

        let way = |v: serde_json::Value| extension_way(&v).map(|w| w.map(|(uri, around, _)| (uri, around.len())));
        // A proxy for https alone: http and anything else go direct; wss goes with https.
        let split = extension_way(&json!({"mode": "fixed_servers", "rules": {"proxyForHttps": {"host": "s"}, "proxyForHttp": {"scheme": "socks5", "host": "h", "port": 9}}})).unwrap().unwrap();
        assert_eq!(split.0, "direct://");
        assert_eq!(split.2, vec![("http".into(), "socks5://h:9".into()), ("ws".into(), "socks5://h:9".into()), ("https".into(), "http://s:80".into()), ("wss".into(), "http://s:80".into())]);
        assert_eq!(way(json!({"mode": "fixed_servers", "rules": {"fallbackProxy": {"host": "f"}}})), Ok(Some(("http://f:80".into(), 4))));
        assert!(way(json!({"mode": "fixed_servers", "rules": {}})).is_err());
        use serde_json::json;
        assert_eq!(way(json!({"mode": "system"})), Ok(None));
        assert_eq!(way(json!({"mode": "direct"})), Ok(Some(("direct://".into(), 0))));
        assert_eq!(way(json!({"mode": "fixed_servers", "rules": {"singleProxy": {"scheme": "socks5", "host": "10.0.0.1", "port": 1080}, "bypassList": ["<local>", "*.corp"]}})), Ok(Some(("socks5://10.0.0.1:1080".into(), 5))));
        assert_eq!(way(json!({"mode": "fixed_servers", "rules": {"proxyForHttp": {"host": "::1"}}})), Ok(Some(("direct://".into(), 4))));
        assert!(way(json!({"mode": "pac_script", "pacScript": {"data": "x"}})).is_err());
        assert!(way(json!({"mode": "fixed_servers", "rules": {"singleProxy": {"scheme": "https", "host": "x"}}})).is_err());
        assert!(way(json!({"mode": "fixed_servers", "rules": {"singleProxy": {"host": "a/b"}}})).is_err());
    }
}
