//! The field's other talents, as the Mac app's: searching a site from the field
//! (SiteSearch.swift: a site's name, then Tab), commands typed as words
//! (AddressCommands.swift), and the search engine's suggestions (EngineSuggest.swift).

use crate::{address, Browser};
use adw::prelude::*;
use gtk::{glib, pango};
use soup::prelude::*;
use std::{rc::Rc, time::Duration};

/// (name, aliases, template). Wikipedia's language is filled in from the desktop's.
const SITES: [(&str, &[&str], &str); 16] = [
    ("Google", &[], "https://www.google.com/search?q=%s"),
    ("Reddit", &[], "https://www.reddit.com/search/?q=%s"),
    ("YouTube", &["yt"], "https://www.youtube.com/results?search_query=%s"),
    ("X", &["twitter"], "https://x.com/search?q=%s"),
    ("ChatGPT", &["gpt", "openai"], "https://chatgpt.com/?q=%s"),
    ("Claude", &[], "https://claude.ai/new?q=%s"),
    ("Perplexity", &[], "https://www.perplexity.ai/search?q=%s"),
    ("Wikipedia", &["wiki"], "https://{lang}.wikipedia.org/w/index.php?search=%s"),
    ("GitHub", &["gh"], "https://github.com/search?q=%s"),
    ("Stack Overflow", &["so"], "https://stackoverflow.com/search?q=%s"),
    ("MDN", &[], "https://developer.mozilla.org/search?q=%s"),
    ("Amazon", &[], "https://www.amazon.com/s?k=%s"),
    ("Google Maps", &["maps"], "https://www.google.com/maps/search/%s"),
    ("IMDb", &[], "https://www.imdb.com/find/?q=%s"),
    ("Spotify", &[], "https://open.spotify.com/search/%s"),
    ("Figma Community", &["figma"], "https://www.figma.com/community/search?query=%s"),
];

/// Exact words, and the command each runs.
const COMMANDS: [(&[&str], &str); 9] = [
    (&["settings", "preferences"], "settings"),
    (&["new tab"], "new-tab"),
    (&["new private tab", "private tab"], "new-private-tab"),
    (&["new space"], "new-space"),
    (&["bookmarks"], "bookmarks"),
    (&["history"], "history"),
    (&["downloads"], "downloads"),
    (&["passwords"], "passwords"),
    (&["toggle sidebar", "sidebar"], "fold"),
];

/// Each engine's OpenSearch suggestion address.
const SUGGEST: [(&str, &str); 8] = [
    ("google", "https://suggestqueries.google.com/complete/search?client=firefox&q=%s"),
    ("duckduckgo", "https://duckduckgo.com/ac/?q=%s&type=list"),
    ("bing", "https://www.bing.com/osjson.aspx?query=%s"),
    ("ecosia", "https://ac.ecosia.org/autocomplete?q=%s&type=list"),
    ("startpage", "https://www.startpage.com/osuggestions?q=%s"),
    ("kagi", "https://kagi.com/api/autosuggest?q=%s"),
    ("brave", "https://search.brave.com/api/suggest?q=%s"),
    ("qwant", "https://api.qwant.com/api/suggest/?q=%s&client=opensearch"),
];

/// The site a typed name stands for: your keywords first, then the built-in ones.
/// Two letters at least; a whole name or alias beats a beginning, then the shortest name.
pub fn site(typed: &str, keywords: &[(String, String)]) -> Option<(String, String)> {
    let typed = typed.trim().to_lowercase();
    if typed.chars().count() < 2 || typed.contains(' ') {
        return None;
    }
    if let Some((k, t)) = keywords.iter().find(|(k, t)| k.to_lowercase() == typed && t.starts_with("https://")) {
        return Some((k.clone(), t.clone()));
    }
    let host = |t: &str| t.split('/').nth(2).unwrap_or("").trim_start_matches("www.").to_string();
    let whole = SITES.iter().find(|(name, aliases, _)| name.to_lowercase() == typed || aliases.contains(&typed.as_str()));
    let begins = || SITES.iter().filter(|(name, _, t)| name.to_lowercase().starts_with(&typed) || host(t).starts_with(&typed)).min_by_key(|(name, _, _)| name.len());
    let (name, _, template) = whole.or_else(begins)?;
    let lang = std::env::var("LANG").ok().and_then(|l| l.get(..2).map(str::to_lowercase)).filter(|l| l.chars().all(|c| c.is_ascii_lowercase())).unwrap_or_else(|| "en".into());
    Some((name.to_string(), template.replace("{lang}", &lang)))
}

pub fn command(typed: &str) -> Option<&'static str> {
    let typed = typed.trim().to_lowercase();
    COMMANDS.iter().find(|(words, _)| words.contains(&typed.as_str())).map(|(_, action)| *action)
}

/// Only plain words go to the engine: never an address, an email, or what looks like a secret.
pub fn sendable(text: &str) -> bool {
    let text = text.trim();
    let digits = text.chars().filter(char::is_ascii_digit).count();
    let secret = text.split_whitespace().any(|w| {
        let mixed = w.chars().any(|c| c.is_alphabetic()) && w.chars().any(|c| c.is_ascii_digit());
        (w.len() >= 12 && mixed) || (w.len() >= 24 && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    });
    !text.is_empty() && text.chars().count() <= 80 && !text.contains("://") && !text.contains('@') && address::url(text).is_none() && digits < 9 && !secret
}

/// The answer's list: ["typed", ["one", "two"]], trimmed, without what was typed, six at most.
pub fn suggestions(typed: &str, body: &[u8]) -> Vec<String> {
    let Ok(serde_json::Value::Array(answer)) = serde_json::from_slice::<serde_json::Value>(body) else { return vec![] };
    let mut found: Vec<String> = Vec::new();
    for s in answer.get(1).and_then(|l| l.as_array()).into_iter().flatten().filter_map(|s| s.as_str()) {
        let s = s.trim();
        if !s.is_empty() && s.len() <= 200 && !s.eq_ignore_ascii_case(typed.trim()) && !found.iter().any(|f| f == s) {
            found.push(s.to_string());
        }
    }
    found.truncate(6);
    found
}

impl Browser {
    /// A line under the field: what it says, and in grey where it goes.
    pub fn suggestion_row(&self, title: &str, detail: &str) {
        let line = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(12).margin_top(8).margin_bottom(8).margin_start(12).margin_end(12).build();
        line.append(&gtk::Label::builder().label(title).xalign(0.0).hexpand(true).ellipsize(pango::EllipsizeMode::End).build());
        line.append(&gtk::Label::builder().label(detail).css_classes(["dim-label"]).ellipsize(pango::EllipsizeMode::Middle).max_width_chars(36).build());
        self.suggestion_list.append(&gtk::ListBoxRow::builder().child(&line).can_focus(false).build());
    }

    /// Tab after a site's name: what is typed next searches that site.
    pub fn site_tab(&self) -> bool {
        if self.site_search.borrow().is_some() {
            return false;
        }
        let Some((name, template)) = site(&self.field.text(), &self.settings.borrow().keywords) else { return false };
        self.fill("");
        self.field.set_placeholder_text(Some(&format!("Search {name}")));
        // A chip before the field, as the Mac's: a click on it, or Backspace, and the field is itself again.
        self.site_chip.set_label(&name);
        self.site_chip.set_visible(true);
        self.site_search.replace(Some((name, template)));
        self.suggestions.popdown();
        true
    }

    pub fn site_off(&self) {
        if self.site_search.take().is_some() {
            self.field.set_placeholder_text(Some("Search or enter address"));
            self.site_chip.set_visible(false);
        }
    }

    /// Where Return goes from the field, when not to an address or a search: a site's search, or a command.
    pub fn omni_go(&self, typed: &str) -> Option<String> {
        let chosen = self.site_search.borrow().clone();
        if let Some((_, template)) = chosen {
            self.site_off();
            return Some(template.replace("%s", &address::escape(typed.trim())));
        }
        if self.settings.borrow().commands {
            if let Some(action) = command(typed) {
                ActionGroupExt::activate_action(&self.window, action, None);
                return Some(String::new());
            }
        }
        None
    }

    /// The site and the command the typing matches, as the first lines under the field.
    pub fn omni_rows(&self, text: &str, found: &mut Vec<(String, String)>) {
        if self.site_search.borrow().is_some() {
            return;
        }
        if let Some((name, template)) = site(text, &self.settings.borrow().keywords) {
            let home = template.split('/').take(3).collect::<Vec<_>>().join("/");
            found.insert(0, (format!("Search {name} — press Tab"), home));
        }
        if let Some(action) = command(text).filter(|_| self.settings.borrow().commands) {
            found.insert(0, (format!("Run “{}”", text.trim()), format!("command:{action}")));
        }
    }

    /// After a pause in typing, the engine's suggestions join the lines, when asked for in Settings.
    pub fn ask_engine(self: &Rc<Self>, typed: &str) {
        let generation = self.suggest_gen.get() + 1;
        self.suggest_gen.set(generation);
        let private = self.current().and_then(|p| self.tab(&p, |t| t.private)).unwrap_or(false);
        let engine = self.settings.borrow().engine.clone();
        let Some((_, template)) = SUGGEST.iter().find(|s| s.0 == engine).filter(|_| self.settings.borrow().suggest && !private && sendable(typed) && self.site_search.borrow().is_none()) else { return };
        let (b, typed, url) = (self.clone(), typed.to_string(), template.replace("%s", &address::escape(typed.trim())));
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            if b.suggest_gen.get() != generation {
                return;
            }
            // Its own session: no cookies, no cache, no following a redirect anywhere.
            let session = soup::Session::new();
            session.set_timeout(1);
            let Ok(message) = soup::Message::new("GET", &url) else { return };
            message.set_flags(soup::MessageFlags::NO_REDIRECT);
            if let Some(headers) = message.request_headers() {
                headers.append("Accept", "application/json, text/javascript;q=0.9");
            }
            let b2 = b.clone();
            session.send_and_read_async(&message, glib::Priority::DEFAULT, crate::NO_CANCEL, move |got| {
                let Ok(body) = got else { return };
                if b2.suggest_gen.get() != generation || b2.field.text() != typed.as_str() {
                    return;
                }
                let words = suggestions(&typed, &body);
                for word in &words {
                    b2.suggestion_row(&format!("🔍 {word}"), "");
                }
                b2.suggested.borrow_mut().extend(words);
                if !b2.suggested.borrow().is_empty() {
                    b2.suggestions.set_size_request(b2.field.width(), -1);
                    b2.suggestions.popup();
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_and_commands() {
        assert_eq!(site("yt", &[]).unwrap().0, "YouTube");
        assert_eq!(site("red", &[]).unwrap().0, "Reddit");
        assert_eq!(site("github", &[]).unwrap().0, "GitHub");
        assert!(site("r", &[]).is_none());
        assert!(site("zzzz", &[]).is_none());
        assert_eq!(site("so", &[("so".into(), "https://example.com/?q=%s".into())]).unwrap().1, "https://example.com/?q=%s");
        assert_eq!(command(" History "), Some("history"));
        assert_eq!(command("histor"), None);
    }

    #[test]
    fn what_may_be_sent() {
        assert!(sendable("how to bake bread"));
        assert!(!sendable("example.com"));
        assert!(!sendable("me@example.com"));
        assert!(!sendable("hunter2hunter2abc"));
        assert!(!sendable("0912345678"));
        assert_eq!(suggestions("cat", br#"["cat",["cat"," cats ","cat food","cats"]]"#), ["cats", "cat food"]);
    }
}
