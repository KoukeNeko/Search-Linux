//! Who is at the keyboard (the Mac's Touch ID before a card, CardProof, and before a password is
//! shown, Vault.prove): before a saved card is read for a page, or a saved password is copied in
//! Settings, Search asks polkit, which asks for your own password through the desktop's agent
//! (data/app.searchbrowser.Search.policy). A yes holds a minute for that site, Settings being a
//! site of its own, as the Mac's grace does. Anything but a yes is a no — no agent, no polkit, the
//! policy not installed — as on the Mac an error is never taken for a yes. The screen locking ends
//! every minute at once, as the Mac's does.
//! shortcut: the lock is known only from GTK's session watch, the desktop portal's Inhibit monitor;
//! a desktop whose portal doesn't tell it, as Nekoland's, leaves the minute to run out.

use gtk::{gio, prelude::*};
use std::{cell::RefCell, collections::HashMap, time::{Duration, Instant}};

const ACTION: &str = "app.searchbrowser.Search.prove";
const GRACE: Duration = Duration::from_secs(60);

thread_local! {
    static PROVEN: RefCell<HashMap<String, Instant>> = RefCell::default();
    static ASKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// This process as polkit names it, pid, start time and uid, so no other can stand in for it.
fn subject() -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The fields after the command's closing bracket: the start time is the 20th of them.
    let start = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.to_string();
    let uid = std::fs::metadata("/proc/self").ok()?.uid();
    Some(format!("{},{start},{uid}", std::process::id()))
}

/// Asks GTK to watch the session (it does only for an app that registers one), before the app
/// starts, and forgets every yes when the screen locks.
pub fn end_on_lock(app: &impl IsA<gtk::Application>) {
    app.set_register_session(true);
    app.connect_screensaver_active_notify(|app| {
        if app.is_screensaver_active() {
            PROVEN.with_borrow_mut(HashMap::clear);
        }
    });
}

/// `done(Ok)` once you are proven for `site`, at once if within the minute; `done(Err(why))`
/// otherwise, and for a second question while one is up.
pub fn prove(site: &str, done: impl FnOnce(Result<(), String>) + 'static) {
    if PROVEN.with_borrow(|p| p.get(site).is_some_and(|at| at.elapsed() < GRACE)) {
        return done(Ok(()));
    }
    if ASKING.replace(true) {
        return done(Err("Search is asking already".into()));
    }
    let answered = move |site: String, result: Result<(), String>| {
        ASKING.set(false);
        if result.is_ok() {
            PROVEN.with_borrow_mut(|p| p.insert(site, Instant::now()));
        }
        done(result);
    };
    let Some(subject) = subject() else { return answered(site.into(), Err("Search couldn't name itself to polkit".into())) };
    let argv = ["pkcheck", "--action-id", ACTION, "--process", &subject, "--allow-user-interaction"].map(std::ffi::OsStr::new);
    let process = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_PIPE) {
        Ok(process) => process,
        Err(trouble) => return answered(site.into(), Err(format!("polkit isn't there to ask ({trouble})"))),
    };
    let (site, p) = (site.to_string(), process.clone());
    process.communicate_utf8_async(None, gio::Cancellable::NONE, move |out| {
        let said = out.ok().and_then(|(_, err)| err).map(|e| e.trim().lines().last().unwrap_or_default().to_string()).unwrap_or_default();
        let yes = p.has_exited() && p.exit_status() == 0;
        answered(site, if yes { Ok(()) } else { Err(if said.is_empty() { "Not confirmed".into() } else { said }) });
    });
}

#[test]
fn names_itself() {
    let subject = subject().expect("a subject");
    let parts: Vec<&str> = subject.split(',').collect();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0], std::process::id().to_string());
    assert!(parts[1].parse::<u64>().is_ok() && parts[2].parse::<u32>().is_ok(), "{subject}");
}
