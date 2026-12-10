//! Shortcuts you choose (the Mac's Shortcuts.swift and ShortcutsPage): every command of the menu
//! bar under Settings → Shortcuts, with its keys; a click asks for new ones. Kept in settings.json
//! as (action, keys), "" for none; the rest keep their own.

use crate::Browser;
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

thread_local! {
    /// Each action's own keys, for Reset.
    static OWN: RefCell<HashMap<String, Vec<String>>> = RefCell::default();
    /// Where Settings shows each action's keys, while it is open.
    static SHOWN: RefCell<HashMap<String, glib::WeakRef<gtk::ShortcutLabel>>> = RefCell::default();
}

/// The keys an action starts with: yours if you chose some, else its own, kept for Reset.
pub fn keys_for(name: &str, own: &[&str], yours: &[(String, String)]) -> Vec<String> {
    let own: Vec<String> = own.iter().map(|k| k.to_string()).collect();
    OWN.with_borrow_mut(|all| all.insert(name.to_string(), own.clone()));
    match yours.iter().find(|(n, _)| n == name) {
        Some((_, keys)) if keys.is_empty() => vec![],
        Some((_, keys)) => vec![keys.clone()],
        None => own,
    }
}

/// (menu, label, action) for each of the window's commands in a menu, in order, once each.
/// Items with a target (a tab, a space, a bookmark) are not commands of their own.
fn commands(model: &gio::MenuModel, menu: &str, out: &mut Vec<(String, String, String)>) {
    let text = |i, key| model.item_attribute_value(i, key, Some(glib::VariantTy::STRING)).and_then(|v| v.get::<String>());
    for i in 0..model.n_items() {
        let label = text(i, "label").unwrap_or_default();
        if let Some(name) = text(i, "action").as_deref().and_then(|a| a.strip_prefix("win.")) {
            if model.item_attribute_value(i, "target", None).is_none() && !out.iter().any(|c| c.2 == name) {
                out.push((menu.to_string(), label.clone(), name.to_string()));
            }
        }
        if let Some(sub) = model.item_link(i, "submenu") {
            commands(&sub, if menu.is_empty() { &label } else { menu }, out);
        }
        if let Some(section) = model.item_link(i, "section") {
            commands(&section, menu, out);
        }
    }
}

/// A key that only changes others: not a shortcut by itself.
fn modifier(key: gdk::Key) -> bool {
    key.name().is_some_and(|n| ["Shift", "Control", "Alt", "Super", "Meta", "Hyper", "ISO_Level", "Caps_Lock"].iter().any(|m| n.starts_with(m)))
}

impl Browser {
    pub fn shortcuts_page(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::builder().name("shortcuts").title("Shortcuts").icon_name("input-keyboard-symbolic").build();
        let Some(app) = self.window.application() else { return page };
        let Some(bar) = app.menubar() else { return page };
        // The Mac's Settings › Keyboard › From any app (hotkey.rs).
        let anywhere = adw::SwitchRow::builder().title("Open the address field from any app").active(self.settings.borrow().launcher).build();
        crate::hotkey::show_in(&anywhere);
        let b = self.clone();
        anywhere.connect_active_notify(move |row| {
            b.settings.borrow_mut().launcher = row.is_active();
            b.save_settings();
            if let Some(app) = b.window.application().and_downcast::<adw::Application>() {
                crate::hotkey::set(&app, row.is_active());
            }
        });
        let g = adw::PreferencesGroup::builder().title("From any app").build();
        g.add(&anywhere);
        page.add(&g);
        let mut all = vec![];
        commands(&bar, "", &mut all);
        let mut group: Option<(String, adw::PreferencesGroup)> = None;
        for (menu, label, name) in all {
            if group.as_ref().is_none_or(|(m, _)| *m != menu) {
                let g = adw::PreferencesGroup::builder().title(&menu).build();
                page.add(&g);
                group = Some((menu, g));
            }
            let shown = gtk::ShortcutLabel::builder().accelerator(app.accels_for_action(&format!("win.{name}")).first().map_or("", |a| a.as_str())).disabled_text("None").valign(gtk::Align::Center).build();
            let row = adw::ActionRow::builder().title(&label).activatable(true).build();
            row.add_suffix(&shown);
            SHOWN.with_borrow_mut(|all| all.insert(name.clone(), shown.downgrade()));
            let b = self.clone();
            row.connect_activated(move |row| b.ask_keys(&name, &label, row));
            if let Some((_, g)) = &group {
                g.add(&row);
            }
        }
        page
    }

    /// Waits for the keys, and keeps them: Backspace for none, Escape for no change.
    fn ask_keys(self: &Rc<Self>, name: &str, label: &str, row: &adw::ActionRow) {
        // Settings, for saying where keys were taken from.
        let shown = row.ancestor(adw::PreferencesDialog::static_type()).and_downcast::<adw::PreferencesDialog>();
        let dialog = adw::AlertDialog::builder().heading(format!("Shortcut for {label}")).body("Press the keys. Backspace leaves it with none.").build();
        dialog.add_responses(&[("reset", "Reset"), ("cancel", "Cancel")]);
        dialog.set_close_response("cancel");
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let (b, d, n, s) = (self.clone(), dialog.clone(), name.to_string(), shown.clone());
        keys.connect_key_pressed(move |_, key, _, state| {
            let mods = state & gtk::accelerator_get_default_mod_mask();
            if (key == gdk::Key::Escape && mods.is_empty()) || modifier(key) {
                return glib::Propagation::Proceed;
            }
            let accel = if key == gdk::Key::BackSpace && mods.is_empty() { String::new() } else { gtk::accelerator_name(key.to_lower(), mods).to_string() };
            b.set_keys(&n, Some(accel), s.as_ref());
            d.close();
            glib::Propagation::Stop
        });
        dialog.add_controller(keys);
        let (b, n) = (self.clone(), name.to_string());
        dialog.connect_response(Some("reset"), move |_, _| b.set_keys(&n, None, shown.as_ref()));
        dialog.present(Some(&self.window));
    }

    /// New keys for an action (None: its own again), taken from any other that had them, which
    /// `settings` says. Saved, shown, and the menu bar made again so it shows them.
    fn set_keys(self: &Rc<Self>, name: &str, keys: Option<String>, settings_dialog: Option<&adw::PreferencesDialog>) {
        let Some(app) = self.window.application() else { return };
        let show = |name: &str, keys: &str| {
            if let Some(label) = SHOWN.with_borrow(|all| all.get(name).and_then(glib::WeakRef::upgrade)) {
                label.set_accelerator(keys);
            }
        };
        let action = format!("win.{name}");
        let mut settings = self.settings.borrow_mut();
        let mut keep = |name: &str, keys: Option<&str>| {
            settings.shortcuts.retain(|(n, _)| n != name);
            if let Some(keys) = keys {
                settings.shortcuts.push((name.to_string(), keys.to_string()));
            }
        };
        let mut taken = vec![];
        if let Some(accel) = keys.as_deref().filter(|k| !k.is_empty()) {
            for other in app.actions_for_accel(accel).into_iter().filter(|o| *o != action) {
                let rest: Vec<_> = app.accels_for_action(&other).into_iter().filter(|a| a != accel).collect();
                app.set_accels_for_action(&other, &rest.iter().map(|a| a.as_str()).collect::<Vec<_>>());
                if let Some(other) = other.strip_prefix("win.") {
                    let left = rest.first().map_or("", |a| a.as_str());
                    keep(other, Some(left));
                    show(other, left);
                    taken.push(other.to_string());
                }
            }
        }
        let now = match &keys {
            Some(k) if k.is_empty() => vec![],
            Some(k) => vec![k.clone()],
            None => OWN.with_borrow(|own| own.get(name).cloned().unwrap_or_default()),
        };
        app.set_accels_for_action(&action, &now.iter().map(String::as_str).collect::<Vec<_>>());
        keep(name, keys.as_deref());
        drop(settings);
        self.save_settings();
        show(name, now.first().map_or("", String::as_str));
        // Said, where Settings is open: the keys went from there to here.
        if let (false, Some(bar), Some(dialog)) = (taken.is_empty(), app.menubar(), settings_dialog) {
            let mut all = vec![];
            commands(&bar, "", &mut all);
            let names: Vec<_> = all.into_iter().filter(|c| taken.contains(&c.2)).map(|c| c.1).collect();
            dialog.add_toast(adw::Toast::new(&format!("Taken from {}", names.join(", "))));
        }
        // The bar shows each item's keys as it was made.
        self.remake_menubar();
    }

    /// The menu bar made again, with the same live menus in it.
    pub fn remake_menubar(&self) {
        let Some(app) = self.window.application().and_downcast::<adw::Application>() else { return };
        let Some(bar) = app.menubar() else { return };
        let sub = |name: &str| (0..bar.n_items()).find(|&i| bar.item_attribute_value(i, "label", None).and_then(|v| v.get::<String>()).as_deref() == Some(name)).and_then(|i| bar.item_link(i, "submenu")).and_downcast::<gio::Menu>();
        if let Some(spaces) = sub("Spaces") {
            app.set_menubar(Some(&crate::menubar(&app, &self.marks_menu, &spaces)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yours_over_its_own() {
        let yours = vec![("reload".to_string(), "<Control>e".to_string()), ("print".to_string(), String::new())];
        assert_eq!(keys_for("reload", &["<Ctrl>r", "F5"], &yours), ["<Control>e"]);
        assert!(keys_for("print", &["<Ctrl>p"], &yours).is_empty());
        assert_eq!(keys_for("find", &["<Ctrl>f"], &yours), ["<Ctrl>f"]);
        assert_eq!(OWN.with_borrow(|own| own["reload"].clone()), ["<Ctrl>r", "F5"]);
    }
}
