//! Offering to save a password when a sign-in is sent, filling it in next time,
//! and the list of them. The passwords themselves are in the keyring (secrets.rs).

use crate::{secrets, Browser, Item, NO_CANCEL, WORLD};
use adw::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::{cell::RefCell, rc::Rc};
use webkit::prelude::*;

const LOGINS: &str = include_str!("logins.js");

thread_local! {
    /// The list of accounts hanging from a sign-in box, while it shows.
    static ACCOUNTS: RefCell<Option<(gtk::Popover, gtk::ListBox)>> = RefCell::default();
    /// Each time the caret moves, so a list read for a box the caret has left is never shown.
    static ASKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

impl Browser {
    /// A site's own name-and-password box (HTTP authentication), Search's in place of WebKit's,
    /// once no extension has answered it. Kept for the session only.
    /// shortcut: not offered for saving in the keyring; when asked.
    pub fn site_sign_in(&self, request: &webkit::AuthenticationRequest) {
        let host = request.host().map(|h| h.to_string()).unwrap_or_default();
        let mut body = format!("{host} asks for a name and password.");
        if let Some(realm) = request.realm().filter(|r| !r.is_empty()) {
            body.push_str(&format!(" It says: “{realm}”."));
        }
        if request.is_retry() {
            body.push_str(" The last ones weren't right.");
        }
        let name = adw::EntryRow::builder().title("Name").activates_default(true).build();
        if let Some(user) = request.proposed_credential().and_then(|mut c| c.username()) {
            name.set_text(&user);
        }
        let password = adw::PasswordEntryRow::builder().title("Password").activates_default(true).build();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.append(&name);
        list.append(&password);
        let dialog = adw::AlertDialog::builder().heading("Sign In").body(body).extra_child(&list).focus_widget(&name).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("sign-in", "Sign In")]);
        dialog.set_response_appearance("sign-in", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("sign-in"));
        dialog.set_close_response("cancel");
        let r = request.clone();
        dialog.connect_response(None, move |_, response| match response {
            "sign-in" => r.authenticate(Some(&webkit::Credential::new(&name.text(), &password.text(), webkit::CredentialPersistence::ForSession))),
            // Cancel goes on without a name, so the page shows the site's own refusal, as Chrome and the Mac do.
            _ => r.authenticate(None),
        });
        // The page went, or loaded something else: the box goes too.
        let d = dialog.downgrade();
        request.connect_cancelled(move |_| {
            if let Some(d) = d.upgrade() {
                d.force_close();
            }
        });
        dialog.present(Some(&self.window));
    }

    /// Never in a private tab: nothing typed there is kept. In every frame, for a payment
    /// service's card boxes; a frame's sign-in boxes are left alone (logins.js).
    pub fn add_logins(&self, content: &webkit::UserContentManager, private: bool) {
        if !private {
            content.add_script(&webkit::UserScript::for_world(LOGINS, webkit::UserContentInjectedFrames::AllFrames, webkit::UserScriptInjectionTime::End, WORLD, &[], &[]));
        }
    }

    /// The login goes in as the function's arguments, never written into its text (the Mac's).
    fn fill_login(view: &webkit::WebView, user: &str, password: &str) {
        let args = glib::VariantDict::new(None);
        args.insert("user", user);
        args.insert("password", password);
        view.call_async_javascript_function("if (window.__searchFill) window.__searchFill(user, password);", Some(&args.end()), Some(WORLD), None, NO_CANCEL, |_| {});
    }

    /// What logins.js says: a page with a password field, a sign-in sent, or the caret in a sign-in box.
    pub fn login_said(self: &Rc<Self>, page: &adw::TabPage, said: &serde_json::Value) {
        // An agent's tab is never offered your logins or your card, nor offers to keep a login.
        if self.tab(page, |t| t.private) != Some(false) || crate::agent::is_agents(page) {
            return;
        }
        let Some(view) = self.view(page) else { return };
        if let Some(spot) = said.get("card") {
            return self.card_under(&view, spot);
        }
        if said.get("payment").is_some() || said.get("card_sent").is_some() {
            return self.card_said(&view, said);
        }
        if said.get("accounts").is_some_and(|s| s.is_null()) {
            if let Some((old, _)) = ACCOUNTS.take() {
                old.popdown();
            }
            return;
        }
        // Where the page is now, not where the message said it was.
        let Some(site) = view.uri().and_then(|u| secrets::origin(&u)) else { return };
        if let Some(spot) = said.get("accounts").filter(|_| self.settings.borrow().offer_passwords) {
            return self.accounts(&view, site, spot);
        }
        if let Some(at) = said["accounts_pick"].as_i64() {
            let list = ACCOUNTS.with_borrow(|a| a.as_ref().map(|(_, list)| list.clone()));
            if let Some((list, row)) = list.and_then(|l| l.row_at_index(at as i32).map(|r| (l, r))) {
                list.select_row(Some(&row));
                if said["fill"] == true {
                    row.activate();
                }
            }
            return;
        }
        if !self.settings.borrow().offer_passwords {
            return;
        }
        // Asked for first, nothing is filled before you pick it.
        if said["wants_login"] == true && !self.settings.borrow().ask_before_filling {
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

    /// The accounts kept for the site, under the box at `spot` (the page's CSS pixels; null: none),
    /// one line each, the name and the site under it (the Mac's AccountList). A click fills the form;
    /// only then is that one password read, unlocking the keyring if it has to.
    /// ↓ ↑ in the box pick a line, Return fills it (logins.js), the caret staying in the box.
    fn accounts(self: &Rc<Self>, view: &webkit::WebView, site: String, spot: &serde_json::Value) {
        let asked = Self::asked_anew();
        let (b, view, spot) = (self.clone(), view.clone(), spot.clone());
        secrets::list(move |logins| {
            let mine: Vec<_> = logins.into_iter().filter(|l| l.site == site).collect();
            // Still on the site, and nothing else asked for since.
            if view.uri().and_then(|u| secrets::origin(&u)).as_deref() != Some(site.as_str()) || ASKED.get() != asked {
                return;
            }
            let host = site.split("://").nth(1).unwrap_or(&site).to_string();
            let rows: Vec<_> = mine.iter().map(|l| (if l.user.is_empty() { "No user name".to_string() } else { l.user.clone() }, host.clone())).collect();
            let view2 = view.clone();
            Self::hang(&view, &spot, &rows, move |i| {
                let Some(login) = mine.get(i) else { return };
                let (b, view, user, item) = (b.clone(), view2.clone(), login.user.clone(), login.item.clone());
                b.clone().before_filling(&site, move || {
                    secrets::password(&item, move |password| match password {
                        Some(password) => Self::fill_login(&view, &user, &password),
                        None => b.toast("The keyring stayed locked"),
                    });
                });
            });
        });
    }

    /// Nothing else asked for since `asked`.
    pub(crate) fn still_asked(asked: u32) -> bool {
        ASKED.get() == asked
    }

    /// Whatever hangs under a box goes; what comes next is the newest asked for.
    pub(crate) fn asked_anew() -> u32 {
        if let Some((old, _)) = ACCOUNTS.take() {
            old.popdown();
        }
        let asked = ASKED.get().wrapping_add(1);
        ASKED.set(asked);
        asked
    }

    /// Your card under a box a form asks your details in (the Mac's MeCard): what the box takes
    /// on the line, with the rest beside it; picked, the form's empty boxes that take a part of it
    /// get it. Nothing of it goes into the page before that.
    /// Your other addresses under it too, each with something for the box (the Mac's SavedAddress).
    fn card_under(&self, view: &webkit::WebView, spot: &serde_json::Value) {
        Self::asked_anew();
        let kind = spot["kind"].as_str().unwrap_or("");
        let cards: Vec<(serde_json::Map<String, serde_json::Value>, &str)> = {
            let s = self.settings.borrow();
            std::iter::once((s.me_card.fields(), "Your card")).chain(s.addresses.iter().take(4).map(|a| (a.fields(), "Saved in Search"))).collect()
        };
        let mut rows = vec![];
        let mut fills = vec![];
        for (fields, whose) in cards {
            let shown = |k: &str| fields.get(k).and_then(|v| v.as_str()).map(|v| v.replace('\n', ", "));
            let Some(title) = shown(if kind == "country" { "country-name" } else { kind }) else { continue };
            let detail = [shown("name"), shown("email"), shown("street-address")].into_iter().flatten().find(|d| *d != title).map_or_else(|| whose.to_string(), |d| format!("{d} · {whose}"));
            rows.push((title, detail));
            fills.push(serde_json::Value::Object(fields).to_string());
        }
        let view2 = view.clone();
        Self::hang(view, spot, &rows, move |i| {
            let Some(fill) = fills.get(i) else { return };
            view2.evaluate_javascript(&format!("window.__searchCardFill && window.__searchCardFill({fill})"), Some(WORLD), None, NO_CANCEL, |_| {});
        });
    }

    /// A list under the box at `spot` (the page's CSS pixels): a line and a dimmer one under it
    /// for each row; a click on one, or ↓ ↑ and Return in the box (logins.js), picks it.
    pub(crate) fn hang(view: &webkit::WebView, spot: &serde_json::Value, rows: &[(String, String)], pick: impl Fn(usize) + 'static) {
        let zoom = view.zoom_level();
        let at = |key: &str| (spot[key].as_f64().unwrap_or(0.0) * zoom).round() as i32;
        if rows.is_empty() || !spot.is_object() || at("w") < 1 {
            return;
        }
        let rect = gdk::Rectangle::new(at("x"), at("y"), at("w"), at("h"));
        let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        for (title, detail) in rows {
            let line = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).margin_top(2).margin_bottom(2).build();
            line.append(&gtk::Label::builder().label(title).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build());
            line.append(&gtk::Label::builder().label(detail).xalign(0.0).ellipsize(pango::EllipsizeMode::End).css_classes(["caption", "dim-label"]).build());
            list.append(&line);
        }
        let scroll = gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(240).build();
        let popover = gtk::Popover::builder().child(&scroll).autohide(false).has_arrow(false).position(gtk::PositionType::Bottom).pointing_to(&rect).build();
        popover.set_size_request(rect.width().clamp(220, 360), -1);
        popover.set_parent(view);
        popover.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        let p = popover.clone();
        list.connect_row_activated(move |_, row| {
            p.popdown();
            ACCOUNTS.take();
            pick(row.index() as usize);
        });
        popover.popup();
        view.evaluate_javascript(&format!("window.__searchAccounts && window.__searchAccounts({})", rows.len()), Some(WORLD), None, NO_CANCEL, |_| {});
        ACCOUNTS.set(Some((popover, list)));
    }

    fn offer_to_save(self: &Rc<Self>,site: String, user: String, password: String) {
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
            let b2 = b.clone();
            b.before_filling(&site, move || {
                secrets::password(&login.item, move |password| match password {
                    Some(password) => Self::fill_login(&view, &login.user, &password),
                    None => b2.toast("The keyring stayed locked"),
                });
            });
        });
    }

    /// Settings › Ask for your password before filling (the Mac's Touch ID before filling, off
    /// at first): you first (owner.rs), and the password not even read till then; held a minute a site.
    fn before_filling(self: &Rc<Self>, site: &str, go: impl FnOnce() + 'static) {
        if !self.settings.borrow().ask_before_filling {
            return go();
        }
        let b = self.clone();
        crate::owner::prove(site, move |proven| match proven {
            Ok(()) => go(),
            Err(why) => b.toast(&format!("The password wasn't filled: {why}")),
        });
    }

    /// A passwords file as Chrome, Firefox or a password manager exports it, read once into the
    /// keyring; Search keeps no copy of it (the Mac's Vault.take(csv:)).
    pub fn import_passwords(self: &Rc<Self>) {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Passwords (CSV)"));
        filter.add_suffix("csv");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let b = self.clone();
        gtk::FileDialog::builder().title("Import Passwords").modal(true).filters(&filters).build().open(Some(&self.window), NO_CANCEL, move |file| {
            let Ok(file) = file else { return };
            let b = b.clone();
            file.load_contents_async(NO_CANCEL, move |loaded| {
                let Ok((bytes, _)) = loaded else { return b.toast("The file couldn't be read") };
                let (mut logins, skipped) = csv_logins(&String::from_utf8_lossy(&bytes));
                logins.reverse();
                b.save_imported(logins, 0, skipped);
            });
        });
    }

    /// One at a time, so the keyring asks to be unlocked once.
    pub(crate) fn save_imported(self: &Rc<Self>, mut logins: Vec<(String, String, String)>, kept: usize, skipped: usize) {
        let Some((site, user, password)) = logins.pop() else {
            let skipped = if skipped == 0 { String::new() } else { format!(", {skipped} skipped") };
            return self.toast(&format!("{kept} {} imported{skipped}", if kept == 1 { "password" } else { "passwords" }));
        };
        let b = self.clone();
        secrets::save(&site, &user, &password, move |done| {
            if let (Err(trouble), 0) = (&done, kept) {
                // Nothing saved yet and the keyring said no: it will say no to the rest too.
                return b.toast(&format!("Couldn't import the passwords: {trouble}"));
            }
            let (kept, skipped) = if done.is_ok() { (kept + 1, skipped) } else { (kept, skipped + 1) };
            glib::idle_add_local_once(move || b.save_imported(logins, kept, skipped));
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
            // Picked: you first (owner.rs), then the password goes to the clipboard, for a few seconds' use.
            |b, item| {
                let (b, item) = (b.clone(), item.to_string());
                crate::owner::prove("settings", move |proven| {
                    if let Err(why) = proven {
                        return b.toast(&format!("The password wasn't copied: {why}"));
                    }
                    secrets::password(&item, move |password| match password {
                        Some(password) => {
                            copy_secret(&b.window.clipboard(), &password);
                            b.toast("Password copied");
                        }
                        None => b.toast("The keyring stayed locked"),
                    });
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

/// The sign-ins in a passwords CSV, as (origin, user, password), and how many rows were skipped.
/// The columns are found by name: Chrome's `url`, Bitwarden's `login_uri`, others' `website`.
fn csv_logins(text: &str) -> (Vec<(String, String, String)>, usize) {
    let mut rows = csv(text).into_iter();
    let Some(header) = rows.next() else { return (vec![], 0) };
    let header: Vec<String> = header.iter().map(|h| h.trim().to_lowercase()).collect();
    let column = |names: &[&str]| header.iter().position(|h| names.contains(&h.as_str()));
    let (Some(url), Some(user), Some(pass)) = (column(&["url", "login_uri", "website", "site"]), column(&["username", "login_username", "user", "email"]), column(&["password", "login_password"])) else {
        return (vec![], rows.count());
    };
    let (mut found, mut skipped) = (vec![], 0);
    for row in rows {
        let site = row.get(url).map(|u| u.trim()).and_then(|u| if u.contains("://") { secrets::origin(u) } else { secrets::origin(&format!("https://{u}")) });
        match (site, row.get(user), row.get(pass).filter(|p| !p.is_empty())) {
            (Some(site), Some(user), Some(pass)) => found.push((site, user.clone(), pass.clone())),
            _ => skipped += 1,
        }
    }
    (found, skipped)
}

/// Quoted fields, doubled quotes inside them and newlines inside those: all three turn up in a real export.
fn csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut quoted) = (vec![], vec![], String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\r' | '\n' if !quoted => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                let row = std::mem::take(&mut row);
                if row.iter().any(|f| !f.is_empty()) {
                    rows.push(row);
                }
            }
            c => field.push(c),
        }
    }
    row.push(field);
    if row.iter().any(|f| !f.is_empty()) {
        rows.push(row);
    }
    rows
}

/// A password on the clipboard (the Mac's): marked as one for clipboard managers, KDE's mark that
/// Klipper and others keep out of their history, and gone after 90 seconds if still there.
fn copy_secret(clipboard: &gdk::Clipboard, password: &str) {
    let provider = gdk::ContentProvider::new_union(&[
        gdk::ContentProvider::for_value(&password.to_value()),
        // shortcut: GTK's X11 backend lists this slash-less type but won't serve its bytes (Wayland does); revisit if GTK fixes that.
        gdk::ContentProvider::for_bytes("x-kde-passwordManagerHint", &glib::Bytes::from_static(b"secret")),
    ]);
    clipboard.set_content(Some(&provider)).ok();
    let clipboard = clipboard.downgrade();
    glib::timeout_add_seconds_local_once(90, move || {
        if let Some(clipboard) = clipboard.upgrade().filter(|c| c.content().as_ref() == Some(&provider)) {
            clipboard.set_content(None::<&gdk::ContentProvider>).ok();
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn passwords_csv() {
        let chrome = "name,url,username,password,note\r\nEx,https://example.com/login,me,\"p,\"\"w\nd\",\r\nApp,android://x@com.app/,a,b,\r\nNo,https://empty.org/,a,,\r\n";
        let (found, skipped) = super::csv_logins(chrome);
        assert_eq!(found, vec![("https://example.com".to_string(), "me".to_string(), "p,\"w\nd".to_string())]);
        assert_eq!(skipped, 2);
        let firefox = "\"url\",\"username\",\"password\"\n\"http://localhost:8080\",\"\",\"x\"\n";
        assert_eq!(super::csv_logins(firefox).0, vec![("http://localhost:8080".to_string(), String::new(), "x".to_string())]);
        assert_eq!(super::csv_logins("website,email,password\nexample.org,a@b.c,y\n").0[0].0, "https://example.org");
        assert_eq!(super::csv_logins("a,b\n1,2\n"), (vec![], 1));
    }
}
