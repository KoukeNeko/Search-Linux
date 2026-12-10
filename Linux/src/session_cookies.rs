//! Session cookies kept across a relaunch (the Mac's SessionCookies.swift). A sign-in kept as a
//! cookie with no expiry lives in WebKit's network process alone, so every relaunch signed you out
//! of sites that keep it that way while their tabs came back. Each session on disk (the profile's,
//! a space's with sign-ins of its own) keeps its session cookies in session-cookies.json beside its
//! own cookies, for you alone (0600), never synced nor in Backups: written a moment after they
//! change and once more at quit, set back at launch before the first page of that session loads
//! (a second at most), unless the site has set a newer one of the same name since. A file older
//! than two weeks is dropped; nothing is kept with Start with a fresh window; private tabs have no
//! session on disk. Clear Browsing Data, a space signed back in or deleted take it with their cookies.
//! shortcut: a network process that ended mid-run is read as an empty jar and empties the file;
//! the Mac notices the new process and sets them back, which WebKitGTK names no process to tell.

use crate::{store, NO_CANCEL};
use gtk::{glib, prelude::*};
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

const FILE: &str = "session-cookies.json";
const KEEP_FOR: u64 = 14 * 24 * 3600;
/// The longest a page waits for its session's cookies at launch, and quitting for the last read.
const RESTORE_WAIT: Duration = Duration::from_secs(1);
const QUIT_WAIT: Duration = Duration::from_secs(3);

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Saved {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
    /// "none", "lax" or "strict".
    #[serde(default)]
    pub same_site: String,
}

#[derive(Serialize, Deserialize, Default)]
struct Kept {
    saved: u64,
    cookies: Vec<Saved>,
}

impl Saved {
    fn of(c: &mut soup::Cookie) -> Saved {
        let same_site = match c.same_site_policy() {
            soup::SameSitePolicy::Lax => "lax",
            soup::SameSitePolicy::Strict => "strict",
            _ => "none",
        };
        Saved { name: c.name().unwrap_or_default().into(), value: c.value().unwrap_or_default().into(), domain: c.domain().unwrap_or_default().into(), path: c.path().unwrap_or_default().into(), secure: c.is_secure(), http_only: c.is_http_only(), same_site: same_site.into() }
    }

    /// The cookie again, a session cookie as it was.
    fn cookie(&self) -> soup::Cookie {
        let mut c = soup::Cookie::new(&self.name, &self.value, &self.domain, if self.path.is_empty() { "/" } else { &self.path }, -1);
        c.set_secure(self.secure);
        c.set_http_only(self.http_only);
        c.set_same_site_policy(match self.same_site.as_str() {
            "lax" => soup::SameSitePolicy::Lax,
            "strict" => soup::SameSitePolicy::Strict,
            _ => soup::SameSitePolicy::None,
        });
        c
    }
}

/// What a jar's cookies keep: the session ones with a name, in a stable order, so an unchanged jar
/// is an unchanged file.
fn keeping(all: Vec<soup::Cookie>) -> Vec<Saved> {
    let mut kept: Vec<Saved> = all.into_iter().filter_map(|mut c| c.expires().is_none().then(|| Saved::of(&mut c))).filter(|s| !s.name.is_empty()).collect();
    kept.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));
    kept
}

/// What to bring back: nothing from a file older than two weeks or dated ahead of now.
fn fresh(kept: &Kept, now: u64) -> &[Saved] {
    let age = now as i64 - kept.saved as i64;
    if (-60..=KEEP_FOR as i64).contains(&age) { &kept.cookies } else { &[] }
}

/// Whether a page could be sent both: their domains, a leading dot and case aside, one the other
/// or under it, and their paths one the other or under it (the Mac's sentTogether).
fn sent_together(a: &Saved, b: &Saved) -> bool {
    let host = |s: &Saved| s.domain.to_lowercase().trim_start_matches('.').to_string();
    let folder = |s: &Saved| if s.path.ends_with('/') { s.path.clone() } else { format!("{}/", s.path) };
    let (ha, hb) = (host(a), host(b));
    let (pa, pb) = (folder(a), folder(b));
    (ha == hb || ha.ends_with(&format!(".{hb}")) || hb.ends_with(&format!(".{ha}"))) && (pa.starts_with(&pb) || pb.starts_with(&pa))
}

/// Of `back`, those the jar has nothing of the same name for that would go out with them: one
/// there already was set this run, or kept with an expiry, and is newer than the file (#1953).
fn missing<'a>(back: &'a [Saved], present: &[Saved]) -> Vec<&'a Saved> {
    back.iter().filter(|c| !present.iter().any(|p| p.name == c.name && sent_together(p, c))).collect()
}

fn read(file: &Path) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Written beside it, for this user alone from the first byte, and put in its place.
fn write(file: &Path, kept: &Kept) -> bool {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let Ok(data) = serde_json::to_vec(kept) else { return false };
    let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
    let part = file.with_extension("json.part");
    let _ = std::fs::remove_file(&part);
    let ok = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part).and_then(|mut f| f.write_all(&data)).is_ok() && std::fs::rename(&part, file).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&part);
    }
    ok
}

fn remove(file: &Path) {
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(file.with_extension("json.part"));
}

struct Watched {
    network: webkit::NetworkSession,
    file: PathBuf,
    /// What the file holds, so a jar changed only in its other cookies writes nothing.
    written: RefCell<Option<Vec<Saved>>>,
    /// Raised by `forget`: a read begun before it writes nothing.
    generation: Cell<u32>,
    soon: Cell<bool>,
}

thread_local! {
    static WATCHED: RefCell<Vec<Rc<Watched>>> = const { RefCell::new(Vec::new()) };
    /// Off with Start with a fresh window: nothing kept or brought back.
    static ON: Cell<bool> = const { Cell::new(true) };
    /// Sessions whose cookies are being set back, since when, and the pages waiting for them.
    static RESTORING: Cell<usize> = const { Cell::new(0) };
    static SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    static WAITING: RefCell<Vec<Box<dyn FnOnce()>>> = RefCell::default();
}

pub fn set_on(on: bool) {
    ON.set(on);
    if !on {
        for w in WATCHED.with_borrow(Clone::clone) {
            forget_watched(&w);
        }
    }
}

/// `go` once no session's cookies are being set back, or a second after that began: a page
/// loading meanwhile would go out signed out. At once when none is.
pub fn after_restore(go: impl FnOnce() + 'static) {
    if RESTORING.get() == 0 || SINCE.get().is_none_or(|s| s.elapsed() >= RESTORE_WAIT) {
        return go();
    }
    WAITING.with_borrow_mut(|w| w.push(Box::new(go)));
}

fn let_pages_go() {
    for go in WAITING.take() {
        go();
    }
}

fn end_restore() {
    RESTORING.set(RESTORING.get().saturating_sub(1));
    if RESTORING.get() == 0 {
        SINCE.set(None);
        let_pages_go();
    }
}

/// A session on disk, its cookies in `dir`: last time's session cookies set back, and kept from now.
/// Before any page is loaded in it.
pub fn keep(network: &webkit::NetworkSession, dir: &Path) {
    let Some(jar) = network.cookie_manager() else { return };
    let w = Rc::new(Watched { network: network.clone(), file: dir.join(FILE), written: RefCell::default(), generation: Cell::new(0), soon: Cell::new(false) });
    WATCHED.with_borrow_mut(|all| all.push(w.clone()));
    let kept = if ON.get() { read(&w.file) } else { None };
    let back: Vec<Saved> = kept.as_ref().map(|k| fresh(k, store::now()).to_vec()).unwrap_or_default();
    if back.is_empty() {
        // Too old, or not to be kept: not kept either.
        remove(&w.file);
    } else {
        w.written.replace(kept.map(|k| k.cookies));
        RESTORING.set(RESTORING.get() + 1);
        if SINCE.get().is_none() {
            SINCE.set(Some(Instant::now()));
        }
        glib::timeout_add_local_once(RESTORE_WAIT, let_pages_go);
        let j = jar.clone();
        jar.all_cookies(NO_CANCEL, move |present| {
            let present: Vec<Saved> = present.unwrap_or_default().into_iter().map(|mut c| Saved::of(&mut c)).collect();
            let missing = missing(&back, &present);
            let left = Rc::new(Cell::new(missing.len()));
            if missing.is_empty() {
                return end_restore();
            }
            for saved in missing {
                let left = left.clone();
                j.add_cookie(&saved.cookie(), NO_CANCEL, move |_| {
                    left.set(left.get() - 1);
                    if left.get() == 0 {
                        end_restore();
                    }
                });
            }
        });
    }
    let w2 = w.clone();
    jar.connect_changed(move |_| {
        // Sites set cookies in bursts: read a moment after the last.
        if !w2.soon.replace(true) {
            let w = w2.clone();
            glib::timeout_add_local_once(Duration::from_millis(400), move || {
                w.soon.set(false);
                save(&w, || {});
            });
        }
    });
}

/// The jar read, and its session cookies written if they changed; then `done`.
fn save(w: &Rc<Watched>, done: impl FnOnce() + 'static) {
    // Being filled from the file: what is read now may be the jar before that.
    if RESTORING.get() > 0 {
        return done();
    }
    if !ON.get() {
        forget_watched(w);
        return done();
    }
    let Some(jar) = w.network.cookie_manager() else { return done() };
    let (w, asked) = (w.clone(), w.generation.get());
    jar.all_cookies(NO_CANCEL, move |all| {
        let Ok(all) = all else { return done() };
        if w.generation.get() != asked {
            return done();
        }
        let now = keeping(all);
        if w.written.borrow().as_ref() == Some(&now) {
            return done();
        }
        if now.is_empty() {
            remove(&w.file);
            w.written.replace(Some(now));
        } else if write(&w.file, &Kept { saved: store::now(), cookies: now.clone() }) {
            w.written.replace(Some(now));
        }
        done();
    });
}

fn forget_watched(w: &Watched) {
    w.generation.set(w.generation.get() + 1);
    w.written.replace(None);
    remove(&w.file);
}

/// A session's cookies all removed (Clear Browsing Data, a space signed back in): the file goes
/// too, and nothing comes back at the next launch.
pub fn forget(network: &webkit::NetworkSession) {
    if let Some(w) = WATCHED.with_borrow(|all| all.iter().find(|w| w.network == *network).cloned()) {
        forget_watched(&w);
    }
}

/// Search quitting: every session read once more and what changed written, holding the quit for
/// that, three seconds at most.
pub fn save_before_quit(app: &impl IsA<gtk::gio::Application>) {
    let all = WATCHED.with_borrow(Clone::clone);
    if all.is_empty() {
        return;
    }
    let hold = Rc::new(RefCell::new(Some(app.hold())));
    let h = hold.clone();
    glib::timeout_add_local_once(QUIT_WAIT, move || drop(h.take()));
    let left = Rc::new(Cell::new(all.len()));
    for w in &all {
        let (left, hold) = (left.clone(), hold.clone());
        save(w, move || {
            left.set(left.get() - 1);
            if left.get() == 0 {
                drop(hold.take());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(name: &str, domain: &str, path: &str) -> Saved {
        Saved { name: name.into(), value: "v".into(), domain: domain.into(), path: path.into(), ..Saved::default() }
    }

    #[test]
    fn only_what_the_jar_lacks_comes_back() {
        let back = [c("sid", "example.com", "/"), c("SIDCC", ".google.com", "/"), c("pref", "app.example.org", "/app"), c("other", "example.net", "/")];
        let present = [c("SIDCC", "accounts.google.com", "/"), c("pref", ".example.org", "/"), c("other", "example.com", "/")];
        let names: Vec<&str> = missing(&back, &present).iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["sid", "other"]);
    }

    #[test]
    fn a_file_is_fresh_for_two_weeks() {
        let kept = Kept { saved: 1_000_000, cookies: vec![c("a", "x.org", "/")] };
        assert_eq!(fresh(&kept, 1_000_000 + KEEP_FOR).len(), 1);
        assert!(fresh(&kept, 1_000_001 + KEEP_FOR).is_empty());
        assert!(fresh(&kept, 1_000_000 - 61).is_empty());
    }

    #[test]
    fn session_cookies_kept_and_read_back() {
        let mut session = soup::Cookie::new("sid", "s3cret", "127.0.0.1", "/", -1);
        session.set_http_only(true);
        session.set_same_site_policy(soup::SameSitePolicy::Lax);
        let lasting = soup::Cookie::new("pref", "1", "127.0.0.1", "/", 3600);
        let kept = keeping(vec![lasting, session]);
        assert_eq!(kept, [Saved { name: "sid".into(), value: "s3cret".into(), domain: "127.0.0.1".into(), path: "/".into(), secure: false, http_only: true, same_site: "lax".into() }]);
        let mut again = kept[0].cookie();
        assert!(again.expires().is_none());
        assert_eq!(Saved::of(&mut again), kept[0]);

        let file = std::env::temp_dir().join(format!("search-session-cookies-{}", std::process::id())).join(FILE);
        assert!(write(&file, &Kept { saved: 5, cookies: kept.clone() }));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read(&file).unwrap().cookies, kept);
        remove(&file);
        assert!(read(&file).is_none());
        let _ = std::fs::remove_dir(file.parent().unwrap());
    }
}
