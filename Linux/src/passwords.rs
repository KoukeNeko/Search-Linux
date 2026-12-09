//! Offering to save a password when a sign-in is sent, filling it in next time,
//! and the list of them. The passwords themselves are in the keyring (secrets.rs).

use crate::{secrets, Browser, Item, NO_CANCEL, WORLD};
use gtk::prelude::*;
use std::{cell::RefCell, rc::Rc};
use webkit::prelude::*;

const LOGINS: &str = include_str!("logins.js");

impl Browser {
    /// Never in a private tab: nothing typed there is kept.
    pub fn add_logins(&self, content: &webkit::UserContentManager, private: bool) {
        if !private {
            content.add_script(&webkit::UserScript::for_world(LOGINS, webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::End, WORLD, &[], &[]));
        }
    }

    fn fill_login(view: &webkit::WebView, user: &str, password: &str) {
        let script = format!("window.__searchFill && window.__searchFill({}, {})", serde_json::json!(user), serde_json::json!(password));
        view.evaluate_javascript(&script, Some(WORLD), None, NO_CANCEL, |_| {});
    }

    /// What logins.js says: a page with a password field, or a sign-in sent.
    pub fn login_said(self: &Rc<Self>, page: &adw::TabPage, said: &serde_json::Value) {
        if !self.settings.borrow().offer_passwords || self.tab(page, |t| t.private) != Some(false) {
            return;
        }
        let Some(view) = self.view(page) else { return };
        // Where the page is now, not where the message said it was.
        let Some(site) = view.uri().and_then(|u| secrets::origin(&u)) else { return };
        if said["wants_login"] == true {
            secrets::find_unlocked(&site.clone(), move |found| {
                // Still on the site it was asked for.
                if let Some((user, password)) = found.filter(|_| view.uri().and_then(|u| secrets::origin(&u)).as_deref() == Some(site.as_str())) {
                    Self::fill_login(&view, &user, &password);
                }
            });
            return;
        }
        let (Some(user), Some(password)) = (said["login"]["user"].as_str(), said["login"]["password"].as_str()) else { return };
        if password.is_empty() || password.len() > 1000 || user.len() > 500 {
            return;
        }
        let (b, user, password) = (self.clone(), user.to_string(), password.to_string());
        secrets::known(&site.clone(), &user.clone(), &password.clone(), move |known| {
            if !known {
                b.offer_to_save(site, user, password);
            }
        });
    }

    fn offer_to_save(self: &Rc<Self>, site: String, user: String, password: String) {
        let host = site.split("://").nth(1).unwrap_or(&site).to_string();
        let title = if user.is_empty() { format!("Save the password for {host}?") } else { format!("Save the password for {user} on {host}?") };
        let toast = adw::Toast::builder().title(title).button_label("Save").timeout(15).priority(adw::ToastPriority::High).build();
        let b = self.clone();
        toast.connect_button_clicked(move |_| {
            let b = b.clone();
            secrets::save(&site, &user, &password, move |done| match done {
                Ok(()) => b.toast("Password saved"),
                Err(trouble) => b.toast(&format!("Couldn't save the password: {trouble}")),
            });
        });
        self.toasts.add_toast(toast);
    }

    /// Fills the page in front with its site's saved password, unlocking the keyring if it has to.
    pub fn fill_password(self: &Rc<Self>) {
        let Some(view) = self.current_view() else { return };
        let Some(site) = view.uri().and_then(|u| secrets::origin(&u)) else { return self.toast("No password is saved for this page") };
        let b = self.clone();
        secrets::list(move |logins| {
            let Some(login) = logins.into_iter().find(|l| l.site == site) else { return b.toast("No password is saved for this site") };
            let b = b.clone();
            secrets::password(&login.item, move |password| match password {
                Some(password) => Self::fill_login(&view, &login.user, &password),
                None => b.toast("The keyring stayed locked"),
            });
        });
    }

    pub fn show_passwords(self: &Rc<Self>) {
        let b = self.clone();
        secrets::list(move |logins| b.passwords_panel(logins));
    }

    fn passwords_panel(self: &Rc<Self>, logins: Vec<secrets::Login>) {
        let logins = Rc::new(RefCell::new(logins));
        let (shown, gone) = (logins.clone(), logins);
        self.panel(
            "Passwords",
            "No saved passwords",
            move |_| shown.borrow().iter().map(|l| Item { title: l.site.split("://").nth(1).unwrap_or(&l.site).to_string(), subtitle: if l.user.is_empty() { "No user name".into() } else { l.user.clone() }, key: l.item.clone() }).collect(),
            // Picked: the password goes to the clipboard, for a few seconds' use.
            |b, item| {
                let b = b.clone();
                secrets::password(item, move |password| match password {
                    Some(password) => {
                        b.window.clipboard().set_text(&password);
                        b.toast("Password copied");
                    }
                    None => b.toast("The keyring stayed locked"),
                });
            },
            Some(Rc::new(move |b: &Rc<Browser>, item: &str| {
                gone.borrow_mut().retain(|l| l.item != item);
                let b = b.clone();
                secrets::delete(item, move |ok| {
                    if !ok {
                        b.toast("The password couldn't be removed");
                    }
                });
            })),
        );
    }
}
