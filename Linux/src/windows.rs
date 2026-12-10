//! Several windows of one profile (the Mac's Windows): File › New Window (`Ctrl+N`) opens another
//! beside the first, with tabs of its own and everything else shared: settings, history,
//! bookmarks, downloads, hidden elements, site styles, spaces, extensions, cookies and site data.
//! The first window keeps session.json, as before; every other's tabs are a line in windows.json,
//! and come back with it the next time Search starts. Closing the first window closes the others
//! with it, kept in windows.json; closing another forgets it.
//! shortcut: another window shows the first's space and switches none; an extension's background
//! page lives in the first window and sees only its tabs.

use crate::{store, Browser};
use adw::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

thread_local! {
    /// The windows beside the first, kept alive while open.
    static OTHERS: RefCell<Vec<Rc<Browser>>> = RefCell::default();
    /// The first window is closing, and takes the others with it: they stay in windows.json.
    static QUITTING: Cell<bool> = const { Cell::new(false) };
    /// The first window, which `Ctrl+Q` closes from any.
    static FIRST: RefCell<gtk::glib::WeakRef<adw::ApplicationWindow>> = RefCell::default();
    /// And its browser, for what every window of the profile does at once.
    static FIRST_BROWSER: RefCell<std::rc::Weak<Browser>> = RefCell::default();
}

/// Every window of the profile, the first first.
pub fn all() -> Vec<Rc<Browser>> {
    FIRST_BROWSER.with_borrow(std::rc::Weak::upgrade).into_iter().chain(OTHERS.with_borrow(Clone::clone)).collect()
}

/// Writes every other window's tabs to windows.json.
fn save_others() {
    let sessions: Vec<store::Session> = OTHERS.with_borrow(|others| others.iter().map(|b| b.session()).filter(|s| !s.tabs.is_empty()).collect());
    store::write("windows.json", &sessions);
}

impl Browser {
    /// `Ctrl+N`: another window of this profile, with a new tab.
    pub fn new_window(self: &Rc<Self>) {
        self.another(store::Session::default());
    }

    fn another(self: &Rc<Self>, session: store::Session) {
        let Some(app) = self.window.application().and_downcast::<adw::Application>() else { return };
        let twin = Browser::build(&app, false, Some((self, session)));
        OTHERS.with_borrow_mut(|others| others.push(twin));
        save_others();
    }

    /// Another window's tabs, and the window shown.
    pub fn open_window(self: &Rc<Self>, session: store::Session) {
        self.open_session(&session);
        if session.tabs.is_empty() || session.active < 0 {
            self.new_tab("", false);
        } else {
            self.selected();
        }
        self.window.present();
    }

    /// At start, the other windows open last time, if Search restores its tabs.
    pub fn restore_windows(self: &Rc<Self>) {
        FIRST.set(self.window.downgrade());
        FIRST_BROWSER.set(Rc::downgrade(self));
        if !self.settings.borrow().restore {
            return;
        }
        for session in store::read::<Vec<store::Session>>("windows.json") {
            if !session.tabs.is_empty() {
                self.another(session);
            }
        }
    }

    /// A window's tabs written down: the first's in session.json, another's in windows.json.
    pub fn save_tabs(&self) {
        if self.first {
            store::write("session.json", &self.session());
        } else if !QUITTING.get() {
            save_others();
        }
    }

    /// `Ctrl+Q`: Search closed, its first window and the others with it, kept for next time.
    pub fn quit(&self) {
        FIRST.with_borrow(gtk::glib::WeakRef::upgrade).unwrap_or_else(|| self.window.clone()).close();
    }

    /// A window closing: the first takes the others with it, kept for next time; another is forgotten.
    pub fn window_closing(&self) {
        if self.first {
            self.close_tucked();
            save_others();
            QUITTING.set(true);
            for other in OTHERS.with_borrow_mut(std::mem::take) {
                other.window.close();
            }
        } else if !QUITTING.get() {
            OTHERS.with_borrow_mut(|others| others.retain(|b| !std::ptr::eq(b.as_ref(), self)));
            save_others();
        }
    }
}
