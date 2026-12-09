//! The field's other talents, as the Mac app's: searching a site from the field
//! (SiteSearch.swift: a site's name, then Tab), commands typed as words
//! (AddressCommands.swift), and the search engine's suggestions (EngineSuggest.swift).

use crate::{address, fuzzy, Browser};
use adw::prelude::*;
use gtk::{gio, glib, pango};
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
    (&["settings", "preferences"], "win.settings"),
    (&["new tab"], "win.new-tab"),
    (&["new private tab", "private tab"], "win.new-private-tab"),
    (&["new space"], "win.new-space"),
    (&["bookmarks"], "win.bookmarks"),
    (&["history"], "win.history"),
    (&["downloads"], "win.downloads"),
    (&["passwords"], "win.passwords"),
    (&["toggle sidebar", "sidebar"], "win.fold"),
];

/// Menu commands that make no sense from the field: it is already open, or there is nothing found to step through.
const UNOFFERED: [&str; 4] = ["win.address", "win.find-next", "win.find-previous", "win.open-url"];
/// More words for a few, the ones other browsers use.
const ALSO_CALLED: [(&str, &str); 7] = [
    ("win.reader", "reader view"),
    ("win.mute", "mute"),
    ("win.inspector", "devtools developer tools"),
    ("win.bookmark", "bookmark"),
    ("win.hide", "zapper"),
    ("win.site-style", "boost css"),
    ("win.dusk", "dark mode"),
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

/// The site a typed name stands for: your keywords first, then the built-in ones, then those
/// learned from sites you visited. Two letters at least; a whole name or alias beats a
/// beginning, then the shortest name.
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
    let Some((name, _, template)) = whole.or_else(begins) else {
        // Named by their address, the only name a site can't choose for itself.
        return LEARNED.with_borrow_mut(|l| learned(l).iter().filter(|(h, _)| h.starts_with(&typed)).min_by_key(|(h, _)| h.len()).cloned());
    };
    let lang = std::env::var("LANG").ok().and_then(|l| l.get(..2).map(str::to_lowercase)).filter(|l| l.chars().all(|c| c.is_ascii_lowercase())).unwrap_or_else(|| "en".into());
    Some((name.to_string(), template.replace("{lang}", &lang)))
}

// ---- Sites learned from their OpenSearch description (SiteSearch.swift's learn)

const LEARNED_FILE: &str = "search-sites.json";
/// Never more than this many: the oldest go first.
const MOST_LEARNED: usize = 40;
thread_local! {
    static LEARNED: std::cell::RefCell<Option<Vec<(String, String)>>> = const { std::cell::RefCell::new(None) };
}

fn learned(cache: &mut Option<Vec<(String, String)>>) -> &mut Vec<(String, String)> {
    cache.get_or_insert_with(|| crate::store::read(LEARNED_FILE))
}

/// Forgotten, all of them: with the history.
pub fn forget_learned() {
    LEARNED.with_borrow_mut(|l| *l = Some(Vec::new()));
    let _ = std::fs::remove_file(crate::store::dir().join(LEARNED_FILE));
}

/// What a page's `<link rel="search">` asks, in Search's own world.
pub const LOOKUP: &str = "(function(){var l=document.querySelector('link[rel~=\"search\"][type=\"application/opensearchdescription+xml\"][href]');return l?l.href:'';})()";

/// An https address's host, lowercased, without its www.
fn https_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?.split('@').next_back()?.split(':').next()?.to_lowercase();
    (!host.is_empty() && !host.contains(['%', '{'])).then(|| host.trim_start_matches("www.").to_string())
}

/// On the site `host` or a part of it, so the words go where the page said they would.
fn on_site(url: &str, host: &str) -> bool {
    https_host(&url.replace("%s", "x")).is_some_and(|h| h == host || h.ends_with(&format!(".{host}")))
}

/// The value of `key="…"` in a tag's attributes.
fn attribute(tag: &str, key: &str) -> Option<String> {
    let mut from = 0;
    while let Some(at) = tag[from..].find(key).map(|i| i + from) {
        from = at + key.len();
        let before = tag[..at].chars().next_back();
        let rest = tag[from..].trim_start();
        if before.is_some_and(char::is_whitespace) {
            if let Some(rest) = rest.strip_prefix('=').map(str::trim_start) {
                let quote = rest.chars().next().filter(|q| *q == '"' || *q == '\'')?;
                let value = rest[1..].split(quote).next()?;
                return Some(value.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">"));
            }
        }
    }
    None
}

/// An OpenSearch description's address for HTML results, with the words as %s. Anything it
/// asks for besides the words is left out if optional, and the description refused if not.
pub fn opensearch(xml: &str) -> Option<String> {
    for tag in xml.split('<').skip(1).map(|t| t.split('>').next().unwrap_or("")) {
        let name = tag.split_whitespace().next().unwrap_or("");
        if name.rsplit(':').next() != Some("Url")
            || !attribute(tag, "type").is_some_and(|t| t.eq_ignore_ascii_case("text/html"))
            || attribute(tag, "method").is_some_and(|m| !m.eq_ignore_ascii_case("get"))
        {
            continue;
        }
        let mut template = attribute(tag, "template")?.replace("{searchTerms}", "%s");
        while let Some(open) = template.find('{') {
            let close = template[open..].find('}').map(|i| i + open)?;
            if !template[..close].ends_with('?') {
                return None;
            }
            template.replace_range(open..=close, "");
        }
        return (template.matches("%s").count() == 1).then_some(template);
    }
    None
}

/// A site's own home page has said where its search is: the description is read from that
/// site, over https, 64 KB at most, without cookies or redirects, and the site joins the list.
pub fn learn(page: &str, description: &str) {
    let Some(host) = https_host(page) else { return };
    let known = SITES.iter().any(|(_, _, t)| on_site(t, &host) || https_host(t).is_some_and(|h| host.ends_with(&format!(".{h}"))));
    if known || !on_site(description, &host) || LEARNED.with_borrow_mut(|l| learned(l).iter().any(|(h, _)| *h == host)) {
        return;
    }
    let session = crate::proxy::session();
    session.set_timeout(10);
    let Ok(message) = soup::Message::new("GET", description) else { return };
    message.set_flags(soup::MessageFlags::NO_REDIRECT);
    let m = message.clone();
    session.send_and_read_async(&message, glib::Priority::LOW, crate::NO_CANCEL, move |got| {
        let Ok(body) = got else { return };
        if m.status() != soup::Status::Ok || body.len() > 64 * 1024 {
            return;
        }
        let Some(template) = opensearch(&String::from_utf8_lossy(&body)).filter(|t| on_site(t, &host)) else { return };
        LEARNED.with_borrow_mut(|l| {
            let list = learned(l);
            if !list.iter().any(|(h, _)| *h == host) {
                list.push((host, template));
                let over = list.len().saturating_sub(MOST_LEARNED);
                list.drain(..over);
                crate::store::write(LEARNED_FILE, list);
            }
        });
    });
}

pub fn command(typed: &str) -> Option<&'static str> {
    let typed = typed.trim().to_lowercase();
    COMMANDS.iter().find(|(words, _)| words.contains(&typed.as_str())).map(|(_, action)| *action)
}

/// A command that partly matches: "down", "dwn" or "downlaods" for Downloads. From three
/// letters, and only offered, never run on Return. (Its first words, and the action.)
pub fn near(typed: &str) -> Option<(&'static str, &'static str)> {
    let needle = typed.trim().to_lowercase();
    if needle.chars().count() < 3 || command(&needle).is_some() {
        return None;
    }
    let tests: [&dyn Fn(&str) -> bool; 3] = [
        &|a| a.starts_with(&needle) || a.split(' ').any(|w| w.starts_with(&needle)),
        &|a| a.split(' ').any(|w| fuzzy::abbreviates(&needle, w)),
        &|a| fuzzy::nearly(needle.as_bytes(), a.as_bytes()),
    ];
    tests.iter().find_map(|test| COMMANDS.iter().find_map(|(words, action)| words.iter().any(|w| test(w)).then_some((words[0], *action))))
}

/// Every item of a menu, as (its label, its detailed action).
pub fn menu_items(model: &gio::MenuModel, out: &mut Vec<(String, String)>) {
    for i in 0..model.n_items() {
        let get = |name: &str| model.item_attribute_value(i, name, Some(glib::VariantTy::STRING)).and_then(|v| v.get::<String>());
        if let (Some(label), Some(action)) = (get("label"), get("action")) {
            let target = model.item_attribute_value(i, "target", None);
            out.push((label.replace("__", "_"), gio::Action::print_detailed_name(&action, target.as_ref()).to_string()));
        }
        for link in ["section", "submenu"] {
            if let Some(inner) = model.item_link(i, link) {
                menu_items(&inner, out);
            }
        }
    }
}

/// Menu commands every typed word begins a word of, in any order: "priv tab" for New Private
/// Tab, "hide el" for Hide Elements…. Those whose name starts with what was typed first,
/// then the menus' order. From three letters.
pub fn listed(typed: &str, items: &[(String, String)], taken: &[&str], limit: usize) -> Vec<(String, String)> {
    let needle = typed.trim().to_lowercase();
    if needle.chars().count() < 3 {
        return vec![];
    }
    let asked: Vec<&str> = needle.split_whitespace().collect();
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    for (label, action) in items {
        if taken.contains(&action.as_str()) || UNOFFERED.contains(&action.as_str()) || first.iter().chain(&rest).any(|(_, a): &(String, String)| a == action) {
            continue;
        }
        let name = label.to_lowercase().replace('…', "");
        let extra = ALSO_CALLED.iter().find(|(a, _)| a == action).map_or("", |(_, w)| w);
        let words: Vec<&str> = name.split_whitespace().chain(extra.split_whitespace()).collect();
        if !asked.iter().all(|t| words.iter().any(|w| w.starts_with(t))) {
            continue;
        }
        let row = (label.clone(), action.clone());
        if name.starts_with(&needle) { first.push(row) } else { rest.push(row) }
    }
    first.into_iter().chain(rest).take(limit).collect()
}

fn capitalised(words: &str) -> String {
    words.split(' ').map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ")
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
        // What was typed, not the address the field finished it to.
        let (text, typed) = (self.field.text().to_string(), self.typed.borrow().clone());
        let typed = if !typed.is_empty() && text.starts_with(&typed) { typed } else { text };
        let Some((name, template)) = site(&typed, &self.settings.borrow().keywords) else { return false };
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
                self.run_command(action);
                return Some(String::new());
            }
        }
        None
    }

    /// A menu command by its detailed name: "win.reload", "win.engine::google".
    pub fn run_command(&self, detailed: &str) {
        if let Ok((name, target)) = gio::Action::parse_detailed_name(detailed) {
            let _ = WidgetExt::activate_action(&self.window, &name, target.as_ref());
        }
    }

    /// Its key as the menu writes it, or "Command".
    pub fn command_key(&self, detailed: &str) -> String {
        let app = self.window.application();
        let accel = app.and_then(|a| a.accels_for_action(detailed).first().cloned());
        accel.and_then(|a| gtk::accelerator_parse(&a)).map_or_else(|| "Command".into(), |(key, mods)| gtk::accelerator_get_label(key, mods).to_string())
    }

    /// Whether the window would run it now: the menu greys out what wouldn't.
    fn enabled(&self, detailed: &str) -> bool {
        let name = detailed.split_once("::").or_else(|| detailed.split_once('(')).map_or(detailed, |(n, _)| n);
        name.strip_prefix("win.").and_then(|n| self.window.lookup_action(n)).is_some_and(|a| a.is_enabled())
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
        if !self.settings.borrow().commands {
            return;
        }
        let exact = command(text);
        if let Some(action) = exact {
            found.insert(0, (format!("Run “{}”", text.trim()), format!("command:{action}")));
        }
        // Lower in the list, so Return still goes where it went: a near command, then the menus'.
        let near = near(text).filter(|(_, a)| self.enabled(a));
        if let Some((words, action)) = near {
            found.push((capitalised(words), format!("command:{action}")));
        }
        if address::url(text).is_some() {
            return;
        }
        let mut items = Vec::new();
        if let Some(bar) = self.window.application().and_then(|a| a.menubar()) {
            menu_items(&bar, &mut items);
        }
        items.retain(|(_, a)| self.enabled(a));
        items.extend(["General", "Privacy", "Pages", "Shortcuts"].map(|p| (format!("{p} Settings"), format!("win.settings-page::{}", p.to_lowercase()))));
        let taken: Vec<&str> = exact.into_iter().chain(near.map(|n| n.1)).collect();
        for (label, action) in listed(text, &items, &taken, 4) {
            found.push((label, format!("command:{action}")));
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
            let session = crate::proxy::session();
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
                    b2.show_suggestions();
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
        assert_eq!(command(" History "), Some("win.history"));
        assert_eq!(command("histor"), None);
        assert_eq!(near("downlaods"), Some(("downloads", "win.downloads")));
        assert_eq!(near("dwn"), Some(("downloads", "win.downloads")));
        assert_eq!(near("priv"), Some(("new private tab", "win.new-private-tab")));
        assert_eq!(near("history"), None);
        let items = [("New Private Tab".to_string(), "win.new-private-tab".to_string()), ("Hide Elements…".into(), "win.hide".into()), ("Reload Page".into(), "win.reload".into())];
        assert_eq!(listed("priv tab", &items, &[], 4)[0].1, "win.new-private-tab");
        assert_eq!(listed("hide el", &items, &[], 4)[0].1, "win.hide");
        assert_eq!(listed("zapper", &items, &[], 4)[0].1, "win.hide");
        assert!(listed("priv tab", &items, &["win.new-private-tab"], 4).is_empty());
    }

    #[test]
    fn opensearch_descriptions() {
        let xml = r#"<?xml version="1.0"?><OpenSearchDescription xmlns="http://a9.com/-/spec/opensearch/1.1/"><ShortName>Ex</ShortName>
            <Url type="application/x-suggestions+json" template="https://example.com/s.json?q={searchTerms}"/>
            <Url
              type="text/html" method="get" template="https://www.example.com/search?q={searchTerms}&amp;p={startPage?}"/></OpenSearchDescription>"#;
        assert_eq!(opensearch(xml).as_deref(), Some("https://www.example.com/search?q=%s&p="));
        assert_eq!(opensearch(r#"<Url type="text/html" template="https://e.com/?q={searchTerms}&l={language}"/>"#), None);
        assert!(on_site("https://www.example.com/search?q=%s", "example.com"));
        assert!(on_site("https://docs.example.com/?q=%s", "example.com"));
        assert!(!on_site("https://evil.com/?q=%s", "example.com"));
        assert!(!on_site("http://example.com/?q=%s", "example.com"));
        assert_eq!(https_host("https://www.Example.com:443/a").as_deref(), Some("example.com"));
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
