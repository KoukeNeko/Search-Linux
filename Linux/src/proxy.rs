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

thread_local! {
    /// The proxy's address with its credential, None for the desktop's own; and that password.
    static NOW: RefCell<Option<String>> = const { RefCell::new(None) };
    static PASSWORD: RefCell<String> = const { RefCell::new(String::new()) };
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

fn stamp(session: &webkit::NetworkSession, now: Option<&str>) {
    match now {
        Some(uri) => session.set_proxy_settings(webkit::NetworkProxyMode::Custom, Some(&webkit::NetworkProxySettings::new(Some(uri), &DIRECT))),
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

fn keep(now: Option<String>, password: String) {
    PASSWORD.replace(password);
    if NOW.replace(now.clone()) == now {
        return;
    }
    let sessions: Vec<_> = SESSIONS.with_borrow(|all| all.iter().filter_map(|s| s.upgrade()).collect());
    for session in sessions {
        stamp(&session, now.as_deref());
    }
}

/// A session for Search's own requests, through the proxy when there is one.
pub fn session() -> soup::Session {
    let session = soup::Session::new();
    if let Some(now) = NOW.with_borrow(Clone::clone) {
        session.set_proxy_resolver(Some(&gio::SimpleProxyResolver::new(Some(&now), DIRECT)));
    }
    session
}

pub fn password() -> String {
    PASSWORD.with_borrow(Clone::clone)
}

/// At start: the proxy at once without its password, so nothing goes out directly while the
/// keyring is asked (unlocking it if it must), then with it.
pub fn start(p: &Proxy) {
    keep(uri(p, ""), String::new());
    if NOW.with_borrow(Option::is_some) && !p.user.trim().is_empty() {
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
    }
}
