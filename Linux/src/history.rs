//! History's own commands: File › Export History… saves it as the history file Safari's export
//! holds (the Mac's HistoryExport.swift), and Clear History… forgets as far back as you choose
//! (the Mac's History.Span), the tabs you closed and Search archived in that time with it.

use crate::{store, Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::{gio, glib};
use serde::Serialize;
use std::rc::Rc;

// Safari's history file. Its keys in sorted order, as the Mac writes them, so two exports of one
// history read the same.
#[derive(Serialize)]
struct Document<'a> {
    history: Vec<Entry<'a>>,
    metadata: Metadata,
}

#[derive(Serialize)]
struct Metadata {
    data_type: &'static str,
    version: u32,
}

#[derive(Serialize)]
struct Entry<'a> {
    time_usec: i64,
    title: &'a str,
    url: &'a str,
    visits_count: u32,
}

/// Every page once (history.json keeps one line a page), newest first: its address, title, how
/// often it was visited and when last, in microseconds since 1970. Nothing secret: no cookies, no
/// sign-ins, no page contents.
pub fn export(history: &[store::Visit]) -> String {
    let mut pages: Vec<&store::Visit> = history.iter().collect();
    pages.sort_by_key(|v| std::cmp::Reverse(v.last));
    // A time out of reach is held at the edge rather than overflowing.
    let history = pages.iter().map(|v| Entry { time_usec: i64::try_from(v.last).unwrap_or(i64::MAX).saturating_mul(1_000_000), title: &v.title, url: &v.url, visits_count: v.count }).collect();
    serde_json::to_string_pretty(&Document { history, metadata: Metadata { data_type: "history", version: 1 } }).unwrap_or_default()
}

/// The file's name: the profile's in it once there are several, a / or : in it never read as a folder.
pub fn file_name(profile: &str, several: bool) -> String {
    match (several, profile) {
        (false, _) => "Search History.json".into(),
        (true, "") => "Search History (Personal).json".into(),
        (true, name) => format!("Search History ({}).json", name.replace(['/', ':'], "-")),
    }
}

/// How far back Clear History reaches, as the Mac offers it.
pub const SPANS: [&str; 8] = ["The last hour", "Today", "Today and yesterday", "Last 24 hours", "Last 7 days", "Last 30 days", "All history", "Custom…"];
const ALL: u32 = 6;
const CUSTOM: u32 = 7;

/// The earliest moment cleared, in seconds since 1970, or None for all history (and an unset custom
/// start). Days are the calendar's, in `now`'s time zone.
pub fn cutoff(span: u32, now: &glib::DateTime, custom: Option<i64>) -> Option<i64> {
    let at = now.to_unix();
    let into_day = i64::from(now.hour() * 3600 + now.minute() * 60 + now.second());
    let midnight = glib::DateTime::new(&now.timezone(), now.year(), now.month(), now.day_of_month(), 0, 0, 0.0).ok();
    let days_back = |from: Option<&glib::DateTime>, base: i64, days: i32| from.and_then(|d| d.add_days(-days).ok()).map_or(base - 86_400 * i64::from(days), |d| d.to_unix());
    match span {
        0 => Some(at - 3600),
        1 => Some(midnight.as_ref().map_or(at - into_day, glib::DateTime::to_unix)),
        2 => Some(days_back(midnight.as_ref(), at - into_day, 1)),
        3 => Some(at - 86_400),
        4 => Some(days_back(Some(now), at, 7)),
        5 => Some(days_back(Some(now), at, 30)),
        CUSTOM => custom,
        _ => None,
    }
}

/// What Clear takes, said under the heading: a page visited again in the range goes whole.
fn detail(span: u32, custom: &str) -> String {
    let period = match span {
        0 => "in the last hour".to_string(),
        1 => "today".into(),
        2 => "today and yesterday".into(),
        3 => "in the last 24 hours".into(),
        4 => "in the last 7 days".into(),
        5 => "in the last 30 days".into(),
        CUSTOM => format!("since {custom}"),
        _ => return "Everywhere you have been".into(),
    };
    format!("Pages visited {period}, and their earlier visits")
}

impl Browser {
    /// File › Export History…: the profile's history as Safari's history file, in Downloads at first.
    pub fn export_history(self: &Rc<Self>) {
        let (json, count) = {
            let history = self.history.borrow();
            (export(&history), history.len())
        };
        let name = file_name(store::profile(), !store::profiles().is_empty());
        let b = self.clone();
        gtk::FileDialog::builder().title("Export History").initial_name(name).initial_folder(&gio::File::for_path(self.downloads_folder())).modal(true).build().save(Some(&self.window), NO_CANCEL, move |file| {
            let Ok(file) = file else { return };
            let b = b.clone();
            file.replace_contents_async(json.into_bytes(), None, false, gio::FileCreateFlags::REPLACE_DESTINATION, NO_CANCEL, move |done| match done {
                Ok(_) if count == 1 => b.toast("1 page exported"),
                Ok(_) => b.toast(&format!("{count} pages exported")),
                Err(trouble) => b.toast(&format!("Couldn't save the history: {}", trouble.1.message())),
            });
        });
    }

    /// History › Clear History…: the last hour, today, … or all of it, or from a day and time of yours.
    pub fn clear_history(self: &Rc<Self>) {
        // The History panel goes, as its own Clear… takes it: from the menu bar it stayed, still
        // listing the pages cleared.
        if let Some(panel) = self.window.visible_dialog().filter(|d| d.title() == "History") {
            panel.close();
        }
        let range = adw::ComboRow::builder().title("Time range").model(&gtk::StringList::new(&SPANS)).selected(ALL).build();
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        rows.append(&range);
        // Custom…: a day and the time on it to clear from, the start of today at first.
        let calendar = gtk::Calendar::new();
        let hour = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
        let minute = gtk::SpinButton::with_range(0.0, 59.0, 1.0);
        let time = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
        time.append(&gtk::Label::new(Some("From")));
        time.append(&hour);
        time.append(&gtk::Label::new(Some(":")));
        time.append(&minute);
        let custom = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).visible(false).build();
        custom.append(&calendar);
        custom.append(&time);
        let extra = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        extra.append(&rows);
        extra.append(&custom);
        let dialog = adw::AlertDialog::builder().heading("Clear History?").body(detail(ALL, "")).extra_child(&extra).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("clear", "Clear History")]);
        dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let start = {
            let (calendar, hour, minute) = (calendar.clone(), hour.clone(), minute.clone());
            move || {
                let day = calendar.date();
                glib::DateTime::from_local(day.year(), day.month(), day.day_of_month(), hour.value_as_int(), minute.value_as_int(), 0.0).ok()
            }
        };
        let said = {
            let (range, custom, dialog, start) = (range.clone(), custom.clone(), dialog.clone(), start.clone());
            move || {
                custom.set_visible(range.selected() == CUSTOM);
                let when = start().and_then(|d| d.format("%e %b %Y, %H:%M").ok()).map(|s| s.trim().to_string()).unwrap_or_default();
                dialog.set_body(&detail(range.selected(), &when));
            }
        };
        let s = said.clone();
        range.connect_selected_notify(move |_| s());
        let s = said.clone();
        calendar.connect_day_selected(move |_| s());
        for spin in [&hour, &minute] {
            let s = said.clone();
            spin.connect_value_changed(move |_| s());
        }
        let b = self.clone();
        dialog.connect_response(Some("clear"), move |_, _| {
            let span = range.selected();
            let now = glib::DateTime::now_local().expect("the local time");
            let cut = cutoff(span, &now, start().map(|d| d.to_unix()));
            // A custom start not yet come clears nothing.
            if span == CUSTOM && cut.is_none_or(|c| c > now.to_unix()) {
                return;
            }
            b.forget_history(cut);
            b.toast(["Cleared the last hour", "Cleared today's history", "Cleared today and yesterday", "Cleared the last 24 hours", "Cleared the last 7 days", "Cleared the last 30 days"].get(span as usize).copied().unwrap_or("History cleared"));
        });
        dialog.present(Some(&self.window));
    }

    /// The pages last visited since `cutoff`, or every one; and as they are where you have been too,
    /// the tabs closed in every window of the profile and those Search archived in that time.
    fn forget_history(&self, cutoff: Option<i64>) {
        let gone = |at: u64| cutoff.is_none_or(|c| i64::try_from(at).unwrap_or(i64::MAX) >= c);
        self.history.borrow_mut().retain(|v| !gone(v.last));
        store::write(&self.history_file(), &*self.history.borrow());
        // Everywhere you have been: the other spaces' histories too, as the Mac's clears every one.
        for file in self.other_history_files() {
            let mut visits: Vec<store::Visit> = store::read(&file);
            visits.retain(|v| !gone(v.last));
            store::write(&file, &visits);
        }
        for window in crate::windows::all() {
            window.closed.borrow_mut().retain(|e| !gone(e.touched));
            window.sync();
        }
        // Backups' copies of the rows of tabs hold where you have been too (the Mac's wipe(since:)).
        store::backups::wipe(&store::dir(), cutoff);
        let mut archive: Vec<store::Archived> = store::read("archive.json");
        archive.retain(|a| !gone(a.closed));
        store::write("archive.json", &archive);
        if cutoff.is_none() {
            // The sites' searches learned from pages visited go with all of it, as on the Mac.
            crate::omni::forget_learned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_reads_as_safaris_file() {
        let v = |url: &str, title: &str, count, last| store::Visit { url: url.into(), title: title.into(), count, last };
        let json = export(&[v("https://a.example/x", "A", 2, 100), v("https://b.example/", "", 1, 200), v("https://c.example/", "C", 1, u64::MAX)]);
        let read: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(read["metadata"], serde_json::json!({"data_type": "history", "version": 1}));
        let urls: Vec<&str> = read["history"].as_array().unwrap().iter().map(|e| e["url"].as_str().unwrap()).collect();
        assert_eq!(urls, ["https://c.example/", "https://b.example/", "https://a.example/x"]);
        assert_eq!(read["history"][0]["time_usec"], i64::MAX);
        assert_eq!(read["history"][2], serde_json::json!({"time_usec": 100_000_000, "title": "A", "url": "https://a.example/x", "visits_count": 2}));
        // Keys sorted, slashes as they are.
        assert!(json.find("\"history\"").unwrap() < json.find("\"metadata\"").unwrap());
        assert!(json.contains("\"https://a.example/x\""));
        assert_eq!(file_name("", false), "Search History.json");
        assert_eq!(file_name("Work/Home:2", true), "Search History (Work-Home-2).json");
        assert_eq!(file_name("", true), "Search History (Personal).json");
    }

    #[test]
    fn how_far_back() {
        let utc = glib::TimeZone::utc();
        let now = glib::DateTime::new(&utc, 2026, 3, 10, 15, 30, 20.0).unwrap();
        let at = now.to_unix();
        let midnight = glib::DateTime::new(&utc, 2026, 3, 10, 0, 0, 0.0).unwrap().to_unix();
        assert_eq!(cutoff(0, &now, None), Some(at - 3600));
        assert_eq!(cutoff(1, &now, None), Some(midnight));
        assert_eq!(cutoff(2, &now, None), Some(midnight - 86_400));
        assert_eq!(cutoff(3, &now, None), Some(at - 86_400));
        assert_eq!(cutoff(4, &now, None), Some(at - 7 * 86_400));
        assert_eq!(cutoff(5, &now, None), Some(at - 30 * 86_400));
        assert_eq!(cutoff(ALL, &now, Some(5)), None);
        assert_eq!(cutoff(CUSTOM, &now, Some(5)), Some(5));
        assert_eq!(cutoff(CUSTOM, &now, None), None);
        assert_eq!(detail(1, ""), "Pages visited today, and their earlier visits");
        assert_eq!(detail(ALL, ""), "Everywhere you have been");
    }
}
