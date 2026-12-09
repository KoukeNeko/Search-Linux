//! Saved passwords, kept in the desktop's keyring through the Secret Service
//! (GNOME Keyring, KeePassXC and the like), never in Search's own files.
//! The Mac app keeps them in the Keychain (Sources/Search/Passwords.swift).

use glib::variant::ObjectPath;
use gtk::{gio, glib, prelude::*};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
};

const SCHEMA: &str = "app.searchbrowser.Password";
const NAME: &str = "org.freedesktop.secrets";
const SERVICE: &str = "/org/freedesktop/secrets";
const NONE: Option<&gio::Cancellable> = None;

/// A saved sign-in, without its password.
pub struct Login {
    pub item: String,
    pub site: String,
    pub user: String,
}

type Done<T> = Box<dyn FnOnce(Result<T, String>)>;
type Pending = Rc<RefCell<Option<Box<dyn FnOnce(bool)>>>>;

fn bus() -> Result<gio::DBusConnection, String> {
    gio::bus_get_sync(gio::BusType::Session, NONE).map_err(|e| e.to_string())
}

/// A keyring that once didn't answer isn't waited for again until Search restarts.
static SILENT: AtomicBool = AtomicBool::new(false);

fn call(bus: &gio::DBusConnection, path: &str, iface: &str, method: &str, args: glib::Variant, reply: &str) -> Result<glib::Variant, String> {
    if SILENT.load(Ordering::Relaxed) {
        return Err("The keyring isn't answering".into());
    }
    let reply = glib::VariantTy::new(reply).expect("a reply type");
    bus.call_sync(Some(NAME), path, iface, method, Some(&args), Some(reply), gio::DBusCallFlags::NONE, 5_000, NONE).map_err(|e| {
        if e.matches(gio::IOErrorEnum::TimedOut) {
            SILENT.store(true, Ordering::Relaxed);
        }
        e.message().to_string()
    })
}

/// Done on a thread of its own, so a slow keyring never holds up the window.
fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, then: impl FnOnce(T) + 'static) {
    glib::MainContext::default().spawn_local(async move {
        if let Ok(value) = gio::spawn_blocking(work).await {
            then(value);
        }
    });
}

/// `kind` is Service, Collection, Item or Prompt.
fn secret(bus: &gio::DBusConnection, path: &str, kind: &str, method: &str, args: glib::Variant, reply: &str) -> Result<glib::Variant, String> {
    call(bus, path, &format!("org.freedesktop.Secret.{kind}"), method, args, reply)
}

fn object(path: &str) -> ObjectPath {
    ObjectPath::try_from(path).unwrap_or_else(|_| ObjectPath::try_from("/").expect("the root path"))
}

fn path_of(v: &glib::Variant) -> String {
    v.str().unwrap_or("/").to_string()
}

fn paths_of(v: &glib::Variant) -> Vec<String> {
    (0..v.n_children()).map(|i| path_of(&v.child_value(i))).collect()
}

/// A plain session: the bus is the user's own, as libsecret allows.
fn session(bus: &gio::DBusConnection) -> Result<ObjectPath, String> {
    let r = secret(bus, SERVICE, "Service", "OpenSession", ("plain", "".to_variant()).to_variant(), "(vo)")?;
    Ok(object(&path_of(&r.child_value(1))))
}

/// Shows the desktop's own prompt (to unlock, or to make a keyring) when there is one.
fn prompt(bus: &gio::DBusConnection, at: &str, done: impl FnOnce(bool) + 'static) {
    if at == "/" {
        return done(true);
    }
    let done: Pending = Rc::new(RefCell::new(Some(Box::new(done))));
    let held: Rc<RefCell<Option<gio::SignalSubscription>>> = Rc::default();
    let (d, h) = (done.clone(), held.clone());
    let watch = bus.subscribe_to_signal(Some(NAME), Some("org.freedesktop.Secret.Prompt"), Some("Completed"), Some(at), None, gio::DBusSignalFlags::NONE, move |signal| {
        let dismissed = signal.parameters.child_value(0).get::<bool>().unwrap_or(true);
        // Not dropped inside its own callback.
        let h = h.clone();
        glib::idle_add_local_once(move || drop(h.borrow_mut().take()));
        if let Some(done) = d.borrow_mut().take() {
            done(!dismissed);
        }
    });
    held.replace(Some(watch));
    if secret(bus, at, "Prompt", "Prompt", ("",).to_variant(), "()").is_err() {
        held.borrow_mut().take();
        if let Some(done) = done.borrow_mut().take() {
            done(false);
        }
    }
}

/// Unlocks what is asked for, through the desktop's prompt when it is locked.
fn unlock(bus: &gio::DBusConnection, paths: &[String], then: impl FnOnce(bool) + 'static) {
    let objects: Vec<ObjectPath> = paths.iter().map(|p| object(p)).collect();
    match secret(bus, SERVICE, "Service", "Unlock", (objects,).to_variant(), "(aoo)") {
        Ok(r) => prompt(bus, &path_of(&r.child_value(1)), then),
        Err(_) => then(false),
    }
}

/// The keyring passwords go in, made if there is none.
fn collection(bus: &gio::DBusConnection, then: Done<String>) {
    let found = secret(bus, SERVICE, "Service", "ReadAlias", ("default",).to_variant(), "(o)").map(|r| path_of(&r.child_value(0)));
    match found {
        Ok(path) if path != "/" => then(Ok(path)),
        Ok(_) => {
            let label: HashMap<String, glib::Variant> = HashMap::from([("org.freedesktop.Secret.Collection.Label".to_string(), "Login".to_variant())]);
            match secret(bus, SERVICE, "Service", "CreateCollection", (label, "default").to_variant(), "(oo)") {
                Ok(r) => {
                    let (made, at) = (path_of(&r.child_value(0)), path_of(&r.child_value(1)));
                    let b = bus.clone();
                    prompt(bus, &at, move |ok| {
                        if !ok {
                            return then(Err("No keyring was made".into()));
                        }
                        let alias = secret(&b, SERVICE, "Service", "ReadAlias", ("default",).to_variant(), "(o)").map(|r| path_of(&r.child_value(0)));
                        then(Ok(alias.ok().filter(|p| p != "/").unwrap_or(made)))
                    });
                }
                Err(e) => then(Err(e)),
            }
        }
        Err(e) => then(Err(e)),
    }
}

fn attributes(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).chain([("xdg:schema".to_string(), SCHEMA.to_string())]).collect()
}

/// Saves (or replaces) the password for a user on a site.
pub fn save(site: &str, user: &str, password: &str, then: impl FnOnce(Result<(), String>) + 'static) {
    let bus = match bus() {
        Ok(bus) => bus,
        Err(e) => return then(Err(e)),
    };
    let (site, user, password) = (site.to_string(), user.to_string(), password.to_string());
    let b = bus.clone();
    collection(
        &bus,
        Box::new(move |found| {
            let place = match found {
                Ok(place) => place,
                Err(e) => return then(Err(e)),
            };
            let b2 = b.clone();
            let asked = place.clone();
            unlock(&b, std::slice::from_ref(&asked), move |ok| {
                if !ok {
                    return then(Err("The keyring stayed locked".into()));
                }
                let result = session(&b2).and_then(|s| {
                    let label = if user.is_empty() { site.clone() } else { format!("{user} on {site}") };
                    let props: HashMap<String, glib::Variant> = HashMap::from([
                        ("org.freedesktop.Secret.Item.Label".to_string(), label.to_variant()),
                        ("org.freedesktop.Secret.Item.Attributes".to_string(), attributes(&[("site", &site), ("user", &user)]).to_variant()),
                    ]);
                    let value = (s, Vec::<u8>::new(), password.as_bytes().to_vec(), "text/plain");
                    secret(&b2, &place, "Collection", "CreateItem", (props, value, true).to_variant(), "(oo)").map(|_| ())
                });
                then(result);
            });
        }),
    );
}

fn search(bus: &gio::DBusConnection, pairs: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    secret(bus, SERVICE, "Service", "SearchItems", (attributes(pairs),).to_variant(), "(aoao)").map_or_else(|_| (vec![], vec![]), |r| (paths_of(&r.child_value(0)), paths_of(&r.child_value(1))))
}

fn login(bus: &gio::DBusConnection, item: &str) -> Option<Login> {
    let r = call(bus, item, "org.freedesktop.DBus.Properties", "Get", ("org.freedesktop.Secret.Item", "Attributes").to_variant(), "(v)").ok()?;
    let found: HashMap<String, String> = r.child_value(0).as_variant()?.get()?;
    Some(Login { item: item.to_string(), site: found.get("site")?.clone(), user: found.get("user").cloned().unwrap_or_default() })
}

/// Every saved sign-in, locked or not; reading them asks for nothing.
pub fn list(then: impl FnOnce(Vec<Login>) + 'static) {
    aside(
        || {
            let Ok(bus) = bus() else { return vec![] };
            let (open, locked) = search(&bus, &[]);
            // Search's own secrets (the proxy's) aren't sign-ins.
            let mut logins: Vec<Login> = open.iter().chain(&locked).filter_map(|item| login(&bus, item)).filter(|l| !l.site.starts_with("search:")).collect();
            logins.sort_by(|a, b| (&a.site, &a.user).cmp(&(&b.site, &b.user)));
            logins
        },
        then,
    );
}

fn passwords(bus: &gio::DBusConnection, items: &[String]) -> HashMap<String, String> {
    let Ok(s) = session(bus) else { return HashMap::new() };
    let objects: Vec<ObjectPath> = items.iter().map(|p| object(p)).collect();
    let Ok(r) = secret(bus, SERVICE, "Service", "GetSecrets", (objects, s).to_variant(), "(a{o(oayays)})") else { return HashMap::new() };
    let all = r.child_value(0);
    (0..all.n_children())
        .filter_map(|i| {
            let entry = all.child_value(i);
            let value: Vec<u8> = entry.child_value(1).child_value(2).get()?;
            Some((path_of(&entry.child_value(0)), String::from_utf8(value).ok()?))
        })
        .collect()
}

/// The first saved sign-in for a site, only when the keyring is already open:
/// a page loading never brings up a prompt.
pub fn find_unlocked(site: &str, then: impl FnOnce(Option<(String, String)>) + 'static) {
    let site = site.to_string();
    aside(
        move || {
            let bus = bus().ok()?;
            let (open, _) = search(&bus, &[("site", &site)]);
            let item = open.first()?;
            let user = login(&bus, item)?.user;
            let password = passwords(&bus, std::slice::from_ref(item)).remove(item)?;
            Some((user, password))
        },
        then,
    );
}

/// Whether this very password is already kept, without asking to unlock.
pub fn known(site: &str, user: &str, password: &str, then: impl FnOnce(bool) + 'static) {
    let (site, user, password) = (site.to_string(), user.to_string(), password.to_string());
    aside(
        move || {
            let Ok(bus) = bus() else { return false };
            let (open, _) = search(&bus, &[("site", &site), ("user", &user)]);
            passwords(&bus, &open).values().any(|p| *p == password)
        },
        then,
    );
}

/// A saved password, unlocking the keyring (with the desktop's prompt) when it has to.
pub fn password(item: &str, then: impl FnOnce(Option<String>) + 'static) {
    let Ok(bus) = bus() else { return then(None) };
    let (b, item) = (bus.clone(), item.to_string());
    let asked = item.clone();
    unlock(&bus, std::slice::from_ref(&asked), move |ok| then(if ok { passwords(&b, std::slice::from_ref(&item)).remove(&item) } else { None }));
}

pub fn delete(item: &str, then: impl FnOnce(bool) + 'static) {
    let Ok(bus) = bus() else { return then(false) };
    match secret(&bus, item, "Item", "Delete", ().to_variant(), "(o)") {
        Ok(r) => prompt(&bus, &path_of(&r.child_value(0)), then),
        Err(_) => then(false),
    }
}

/// A secret of Search's own (the proxy's), kept under a "site" no page has: the first one,
/// unlocking the keyring when it has to.
pub fn find(site: &str, then: impl FnOnce(Option<String>) + 'static) {
    let Ok(bus) = bus() else { return then(None) };
    let (open, locked) = search(&bus, &[("site", site)]);
    match open.first().or(locked.first()) {
        Some(item) => password(item, then),
        None => then(None),
    }
}

/// Search's own secrets under that "site" (the cards'), locked or not, without reading them.
pub fn own(site: &str, then: impl FnOnce(Vec<Login>) + 'static) {
    let site = site.to_string();
    aside(
        move || {
            let Ok(bus) = bus() else { return vec![] };
            let (open, locked) = search(&bus, &[("site", &site)]);
            open.iter().chain(&locked).filter_map(|item| login(&bus, item)).collect()
        },
        then,
    );
}

/// Other programs' secrets kept under these schemas (Chromium's "Safe Storage" keys), every one,
/// unlocking the keyring with the desktop's prompt when it has to.
pub fn foreign(schemas: &[&str], then: impl FnOnce(Vec<String>) + 'static) {
    let Ok(bus) = bus() else { return then(vec![]) };
    let items: Vec<String> = schemas
        .iter()
        .flat_map(|schema| {
            let pairs = HashMap::from([("xdg:schema".to_string(), schema.to_string())]);
            secret(&bus, SERVICE, "Service", "SearchItems", (pairs,).to_variant(), "(aoao)").map_or(vec![], |r| [paths_of(&r.child_value(0)), paths_of(&r.child_value(1))].concat())
        })
        .collect();
    if items.is_empty() {
        return then(vec![]);
    }
    let (b, asked) = (bus.clone(), items.clone());
    unlock(&bus, &asked, move |ok| then(if ok { passwords(&b, &items).into_values().collect() } else { vec![] }));
}

/// Chromium's "Safe Storage" keys as KDE keeps them, in KWallet ("Chromium Keys" › "Chromium Safe
/// Storage", Chrome's, Brave's and the rest alike): only a KWallet already running is asked, never
/// started; opening the wallet may ask you in KWallet's own window.
pub fn kwallet(then: impl FnOnce(Vec<String>) + 'static) {
    aside(
        || {
            let Ok(bus) = bus() else { return vec![] };
            let running = |name: &str| {
                bus.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", Some(&(name,).to_variant()), Some(glib::VariantTy::new("(b)").expect("a reply type")), gio::DBusCallFlags::NONE, 2_000, NONE)
                    .is_ok_and(|r| r.child_value(0).get::<bool>() == Some(true))
            };
            let Some(daemon) = ["kwalletd6", "kwalletd5"].into_iter().find(|d| running(&format!("org.kde.{d}"))) else { return vec![] };
            let (name, path, app) = (format!("org.kde.{daemon}"), format!("/modules/{daemon}"), "Search");
            // A minute for you to answer KWallet's own window.
            let ask = |method: &str, args: glib::Variant, reply: &str| bus.call_sync(Some(&name), &path, "org.kde.KWallet", method, Some(&args), Some(glib::VariantTy::new(reply).expect("a reply type")), gio::DBusCallFlags::NONE, 60_000, NONE).ok().map(|r| r.child_value(0));
            let Some(wallet) = ask("networkWallet", ().to_variant(), "(s)").and_then(|v| v.get::<String>()) else { return vec![] };
            let Some(handle) = ask("open", (wallet, 0i64, app).to_variant(), "(i)").and_then(|v| v.get::<i32>()).filter(|h| *h >= 0) else { return vec![] };
            let list = |method: &str, args: glib::Variant| ask(method, args, "(as)").and_then(|v| v.get::<Vec<String>>()).unwrap_or_default();
            let mut found = vec![];
            for folder in list("folderList", (handle, app).to_variant()).into_iter().filter(|f| f.ends_with(" Keys")) {
                for key in list("entryList", (handle, folder.as_str(), app).to_variant()).into_iter().filter(|k| k.ends_with(" Safe Storage")) {
                    if let Some(secret) = ask("readPassword", (handle, folder.as_str(), key.as_str(), app).to_variant(), "(s)").and_then(|v| v.get::<String>()).filter(|s| !s.is_empty()) {
                        found.push(secret);
                    }
                }
            }
            let _ = ask("close", (handle, false, app).to_variant(), "(i)");
            found
        },
        then,
    );
}

/// Every secret kept under that "site" gone.
// shortcut: an item in a locked keyring is left, as Delete would prompt; fine while one is only replaced.
pub fn forget(site: &str) {
    let Ok(bus) = bus() else { return };
    let (open, _) = search(&bus, &[("site", site)]);
    for item in open {
        let _ = secret(&bus, &item, "Item", "Delete", ().to_variant(), "(o)");
    }
}

/// scheme://host[:port]: a password is offered only where it was saved.
pub fn origin(url: &str) -> Option<String> {
    let uri = glib::Uri::parse(url, glib::UriFlags::NONE).ok()?;
    let scheme = uri.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let host = uri.host()?;
    Some(match uri.port() {
        -1 => format!("{scheme}://{host}"),
        port => format!("{scheme}://{host}:{port}"),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn origins() {
        assert_eq!(super::origin("https://accounts.example.com/login?x=1").as_deref(), Some("https://accounts.example.com"));
        assert_eq!(super::origin("http://localhost:8080/").as_deref(), Some("http://localhost:8080"));
        assert_eq!(super::origin("file:///etc/passwd"), None);
    }
}
