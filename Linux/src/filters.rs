//! Filter lists of your own (the Mac app's CustomFilters.swift and FilterRules.swift):
//! AdBlock-syntax lists, EasyList and the like, and filters you write, turned into
//! WebKit content-blocker rules and compiled with the built-in block list.

use crate::{store, Browser, NO_CANCEL};
use gtk::glib;
use serde_json::{json, Value};
use soup::prelude::*;
use std::{
    fs,
    hash::{Hash, Hasher},
    path::PathBuf,
    rc::Rc,
};

/// WebKit refuses a list much past this.
const MOST: usize = 150_000;

fn resource(option: &str) -> Option<&'static str> {
    Some(match option {
        "script" => "script",
        "image" => "image",
        "stylesheet" => "style-sheet",
        "font" => "font",
        "media" => "media",
        "xmlhttprequest" | "other" | "websocket" | "ping" => "raw",
        "subdocument" | "document" => "document",
        "popup" => "popup",
        _ => return None,
    })
}

fn domains(list: &str, separator: char, trigger: &mut Value) -> Option<()> {
    let (mut yes, mut no) = (Vec::new(), Vec::new());
    for d in list.split(separator).map(str::trim).filter(|d| !d.is_empty()) {
        match d.strip_prefix('~') {
            Some(d) => no.push(format!("*{d}")),
            None => yes.push(format!("*{d}")),
        }
    }
    // WebKit takes one or the other on a rule, never both.
    match (yes.is_empty(), no.is_empty()) {
        (false, true) => trigger["if-domain"] = json!(yes),
        (true, false) => trigger["unless-domain"] = json!(no),
        (true, true) => {}
        (false, false) => return None,
    }
    Some(())
}

/// An address pattern as WebKit's small regular expressions: no alternation, ASCII only.
fn pattern(text: &str) -> Option<String> {
    if !text.is_ascii() || text.is_empty() || text == "*" || (text.starts_with('/') && text.ends_with('/') && text.len() > 1) {
        return None;
    }
    let (mut out, mut body) = (String::new(), text);
    if let Some(rest) = body.strip_prefix("||") {
        out.push_str("^[^:]+://+([^/]+\\.)?");
        body = rest;
    } else if let Some(rest) = body.strip_prefix('|') {
        out.push('^');
        body = rest;
    }
    let anchored_end = body.ends_with('|');
    let body = body.trim_end_matches('|');
    for c in body.chars() {
        match c {
            '*' => out.push_str(".*"),
            '^' => out.push_str("[/:?&=]"),
            '.' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '$' | '\\' | '|' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    if anchored_end {
        out.push('$');
    }
    Some(out)
}

fn line_rule(line: &str) -> Option<(bool, Value)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
        return None;
    }
    // Element hiding; the scriptlet and exception kinds have nothing in WebKit.
    if ["#@#", "#?#", "#$#", "#%#", "##+js", "##^"].iter().any(|k| line.contains(k)) {
        return None;
    }
    if let Some((sites, selector)) = line.split_once("##") {
        if selector.is_empty() || selector.contains(['{', '}']) || !selector.is_ascii() {
            return None;
        }
        let mut trigger = json!({ "url-filter": ".*" });
        domains(sites, ',', &mut trigger)?;
        return Some((false, json!({ "trigger": trigger, "action": { "type": "css-display-none", "selector": selector } })));
    }
    let (exception, line) = match line.strip_prefix("@@") {
        Some(rest) => (true, rest),
        None => (false, line),
    };
    let (address, options) = match line.rfind('$') {
        Some(i) if !line[i + 1..].contains('/') => (&line[..i], Some(&line[i + 1..])),
        _ => (line, None),
    };
    let mut trigger = json!({ "url-filter": pattern(address)? });
    let mut types = Vec::new();
    for option in options.into_iter().flat_map(|o| o.split(',')).map(str::trim) {
        match option {
            "third-party" | "3p" => trigger["load-type"] = json!(["third-party"]),
            "~third-party" | "1p" | "first-party" => trigger["load-type"] = json!(["first-party"]),
            "important" | "match-case" | "" => {}
            o if o.starts_with("domain=") => domains(&o[7..], '|', &mut trigger)?,
            o => types.push(resource(o)?),
        }
    }
    if !types.is_empty() {
        trigger["resource-type"] = json!(types);
    }
    Some((exception, json!({ "trigger": trigger, "action": { "type": if exception { "ignore-previous-rules" } else { "block" } } })))
}

/// The rules of a list: what it blocks or hides first, its exceptions after, so they win.
pub fn convert(text: &str) -> Vec<Value> {
    let (mut rules, mut exceptions) = (Vec::new(), Vec::new());
    for (exception, rule) in text.lines().filter_map(line_rule) {
        if exception { &mut exceptions } else { &mut rules }.push(rule);
    }
    rules.extend(exceptions);
    rules.truncate(MOST);
    rules
}

fn cached(url: &str) -> PathBuf {
    let mut hasher = std::hash::DefaultHasher::new();
    url.hash(&mut hasher);
    let dir = store::dir().join("lists");
    let _ = fs::create_dir_all(&dir);
    dir.join(format!("{:x}.txt", hasher.finish()))
}

/// Your filters and the lists' last copies, as rules.
pub fn custom(lists: &[String]) -> Vec<Value> {
    let mut text = fs::read_to_string(store::dir().join("my-filters.txt")).unwrap_or_default();
    for url in lists {
        text.push('\n');
        text.push_str(&fs::read_to_string(cached(url)).unwrap_or_default());
    }
    convert(&text)
}

impl Browser {
    /// Fetches the lists not fetched today, and builds the block list again when any came.
    pub fn update_filter_lists(self: &Rc<Self>, all: bool) {
        let lists = self.settings.borrow().filter_lists.clone();
        let stale: Vec<String> = lists
            .into_iter()
            .filter(|url| all || fs::metadata(cached(url)).and_then(|m| m.modified()).map_or(true, |t| t.elapsed().map_or(true, |age| age.as_secs() > 86_400)))
            .collect();
        if stale.is_empty() {
            if all {
                self.prepare_shield();
            }
            return;
        }
        let left = Rc::new(std::cell::Cell::new(stale.len()));
        let session = crate::proxy::session();
        session.set_timeout(60);
        for url in stale {
            let Ok(message) = soup::Message::new("GET", &url) else {
                left.set(left.get() - 1);
                continue;
            };
            let (b, left, url) = (self.clone(), left.clone(), url.clone());
            session.send_and_read_async(&message, glib::Priority::LOW, NO_CANCEL, move |got| {
                match got {
                    Ok(data) if !data.is_empty() => drop(fs::write(cached(&url), &data[..])),
                    _ => b.toast(&format!("Couldn't get the filter list {url}")),
                }
                left.set(left.get() - 1);
                if left.get() == 0 {
                    b.prepare_shield();
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adblock_lines() {
        let rules = convert("! comment\n||ads.example.com^\n@@||ads.example.com/ok^$script\nexample.org##.banner\n##.ad-slot\n/track/*.gif$image,third-party\nsite.example#@#.x\n||x.example^$redirect=noop\n");
        let kinds: Vec<&str> = rules.iter().map(|r| r["action"]["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["block", "css-display-none", "css-display-none", "block", "ignore-previous-rules"]);
        assert_eq!(rules[0]["trigger"]["url-filter"], "^[^:]+://+([^/]+\\.)?ads\\.example\\.com[/:?&=]");
        assert_eq!(rules[1]["trigger"]["if-domain"], json!(["*example.org"]));
        assert_eq!(rules[3]["trigger"]["resource-type"], json!(["image"]));
        assert_eq!(rules[3]["trigger"]["load-type"], json!(["third-party"]));
        assert_eq!(rules[4]["trigger"]["resource-type"], json!(["script"]));
    }
}
