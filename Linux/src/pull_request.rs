//! A GitHub pull request's state beside its tab's title, when Settings turns it on (the Mac's
//! PullRequestStatus.swift, with Octicons.swift's four icons). Read from the page's own header
//! in Search's world once it has loaded, never asked of GitHub: nothing leaves the computer for it.

use crate::{Browser, NO_CANCEL, WORLD};
use adw::prelude::*;
use gtk::{gdk, glib};
use std::{cell::RefCell, collections::HashMap};
use webkit::prelude::*;

thread_local! {
    /// Each tab's sign in its row of the sidebar.
    static SIGNS: RefCell<HashMap<adw::TabPage, glib::WeakRef<gtk::Image>>> = RefCell::default();
    /// Each tab's read under way: a newer one, or a clear, makes an older answer stale.
    static READS: RefCell<HashMap<adw::TabPage, u32>> = RefCell::default();
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Open,
    Draft,
    Merged,
    Closed,
}

impl State {
    fn named(name: &str) -> Option<State> {
        Some(match name {
            "open" => State::Open,
            "draft" => State::Draft,
            "merged" => State::Merged,
            "closed" => State::Closed,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            State::Open => "Pull request open",
            State::Draft => "Pull request draft",
            State::Merged => "Pull request merged",
            State::Closed => "Pull request closed",
        }
    }

    /// GitHub's own colours for it, light and dark, as the Mac's.
    fn colour(self, dark: bool) -> &'static str {
        match (self, dark) {
            (State::Open, false) => "#1a7f37",
            (State::Open, true) => "#3fb950",
            (State::Merged, false) => "#8250df",
            (State::Merged, true) => "#ab7df8",
            (State::Closed, false) => "#d1242f",
            (State::Closed, true) => "#f85149",
            (State::Draft, false) => "#59636e",
            (State::Draft, true) => "#9198a1",
        }
    }

    /// The 16-unit Octicon (Primer Octicons, MIT), unmodified but for its fill.
    fn icon(self) -> &'static str {
        match self {
            State::Open => "M1.5 3.25a2.25 2.25 0 1 1 3 2.122v5.256a2.251 2.251 0 1 1-1.5 0V5.372A2.25 2.25 0 0 1 1.5 3.25Zm5.677-.177L9.573.677A.25.25 0 0 1 10 .854V2.5h1A2.5 2.5 0 0 1 13.5 5v5.628a2.251 2.251 0 1 1-1.5 0V5a1 1 0 0 0-1-1h-1v1.646a.25.25 0 0 1-.427.177L7.177 3.427a.25.25 0 0 1 0-.354ZM3.75 2.5a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Zm0 9.5a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Zm8.25.75a.75.75 0 1 0 1.5 0 .75.75 0 0 0-1.5 0Z",
            State::Draft => "M3.25 1A2.25 2.25 0 0 1 4 5.372v5.256a2.251 2.251 0 1 1-1.5 0V5.372A2.251 2.251 0 0 1 3.25 1Zm9.5 14a2.25 2.25 0 1 1 0-4.5 2.25 2.25 0 0 1 0 4.5ZM2.5 3.25a.75.75 0 1 0 1.5 0 .75.75 0 0 0-1.5 0ZM3.25 12a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Zm9.5 0a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5ZM14 7.5a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 0 1 2.5 0Zm0-4.25a1.25 1.25 0 1 1-2.5 0 1.25 1.25 0 0 1 2.5 0Z",
            State::Merged => "M5.45 5.154A4.25 4.25 0 0 0 9.25 7.5h1.378a2.251 2.251 0 1 1 0 1.5H9.25A5.734 5.734 0 0 1 5 7.123v3.505a2.25 2.25 0 1 1-1.5 0V5.372a2.25 2.25 0 1 1 1.95-.218ZM4.25 13.5a.75.75 0 1 0 0-1.5.75.75 0 0 0 0 1.5Zm8.5-4.5a.75.75 0 1 0 0-1.5.75.75 0 0 0 0 1.5ZM5 3.25a.75.75 0 1 0 0 .005V3.25Z",
            State::Closed => "M3.25 1A2.25 2.25 0 0 1 4 5.372v5.256a2.251 2.251 0 1 1-1.5 0V5.372A2.251 2.251 0 0 1 3.25 1Zm9.5 5.5a.75.75 0 0 1 .75.75v3.378a2.251 2.251 0 1 1-1.5 0V7.25a.75.75 0 0 1 .75-.75Zm-2.03-5.273a.75.75 0 0 1 1.06 0l.97.97.97-.97a.748.748 0 0 1 1.265.332.75.75 0 0 1-.205.729l-.97.97.97.97a.751.751 0 0 1-.018 1.042.751.751 0 0 1-1.042.018l-.97-.97-.97.97a.749.749 0 0 1-1.275-.326.749.749 0 0 1 .215-.734l.97-.97-.97-.97a.75.75 0 0 1 0-1.06ZM2.5 3.25a.75.75 0 1 0 1.5 0 .75.75 0 0 0-1.5 0ZM3.25 12a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Zm9.5 0a.75.75 0 1 0 0 1.5.75.75 0 0 0 0-1.5Z",
        }
    }

    fn texture(self, dark: bool) -> Option<gdk::Texture> {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path fill="{}" d="{}"/></svg>"#, self.colour(dark), self.icon());
        gdk::Texture::from_bytes(&glib::Bytes::from_owned(svg.into_bytes())).ok()
    }
}

/// The conversation path that names a pull request across GitHub's tabs of it (Conversation,
/// Commits, Checks, Files): https://github.com/owner/repo/pull/12 and those under it, lowercased;
/// None for anything else, as the Mac's pattern.
pub fn path(url: &str) -> Option<String> {
    let uri = glib::Uri::parse(url, glib::UriFlags::ENCODED).ok()?;
    let host = uri.host()?;
    if !uri.scheme().eq_ignore_ascii_case("https") || !host.eq_ignore_ascii_case("github.com") || !matches!(uri.port(), -1 | 443) || uri.userinfo().is_some() {
        return None;
    }
    // GLib decodes %32 to 2 even when asked not to; the Mac's pattern sees the escape and refuses it.
    if url.split(['?', '#']).next()?.contains('%') {
        return None;
    }
    let path = uri.path();
    let path = path.strip_suffix('/').unwrap_or(&path);
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    let (owner, repo, pull, number, rest) = match parts.as_slice() {
        [owner, repo, pull, number, rest @ ..] => (*owner, *repo, *pull, *number, rest),
        _ => return None,
    };
    let word = |s: &str, more: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c));
    let sha = |s: &str| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit());
    let tail = match rest {
        [] | ["checks"] => true,
        [tab] | [tab, _] if matches!(*tab, "files" | "changes" | "commits") => rest.get(1).is_none_or(|s| sha(s)),
        _ => false,
    };
    let numbered = number.starts_with(|c: char| ('1'..='9').contains(&c)) && number.chars().all(|c| c.is_ascii_digit());
    (word(owner, "-") && word(repo, "_.-") && pull == "pull" && numbered && tail).then(|| format!("/{owner}/{repo}/pull/{number}").to_lowercase())
}

/// GitHub's React header names the pull request by its Conversation link; the older Files header
/// puts the same on the state partial. Never labels in comments, linked issues or the timeline.
/// Called with `address` and `path`; waits, without polling, for a header coming after pushState.
const INSPECT: &str = r#"
const href = new URL(address).href;
if (location.href !== href) return null;
const read = () => {
  const header = document.querySelector('[data-telemetry-action="pull_requests.header.region"]');
  if (header) {
    const conversation = header.querySelector('a[data-telemetry-action="pull_requests.navigation.conversation"]');
    if (conversation?.getAttribute('href')?.toLowerCase() !== path) return null;
    const label = header.querySelector('[data-component="PageHeader.Description"] [data-component="StateLabel"]');
    switch (label?.dataset.status) {
      case 'pullOpened': return 'open';
      case 'pullClosed': return 'closed';
      case 'pullMerged': return 'merged';
      case 'draft': return 'draft';
      default: return null;
    }
  }
  const partial = document.querySelector('#pull-state');
  if (partial?.dataset.url?.toLowerCase() !== path + '/partials/state') return null;
  switch (partial.querySelector(':scope > .State')?.title) {
    case 'Status: Open': return 'open';
    case 'Status: Closed': return 'closed';
    case 'Status: Merged': return 'merged';
    case 'Status: Draft': return 'draft';
    default: return null;
  }
};
const state = read();
if (state) return state;
return await new Promise(resolve => {
  const finish = value => {
    observer.disconnect();
    clearTimeout(timeout);
    delete window.__searchCancelPRRead;
    resolve(value);
  };
  const observer = new MutationObserver(() => {
    if (location.href !== href) { finish(null); return; }
    const state = read();
    if (state) finish(state);
  });
  const timeout = setTimeout(() => finish(null), 10000);
  window.__searchCancelPRRead = () => finish(null);
  observer.observe(document, {subtree: true, childList: true, attributes: true,
                              attributeFilter: ['href', 'data-url', 'data-status', 'title']});
});
"#;

/// A row's sign, kept to be shown and taken away.
pub fn sign(page: &adw::TabPage, image: &gtk::Image) {
    image.set_visible(false);
    SIGNS.with_borrow_mut(|all| all.insert(page.clone(), image.downgrade()));
}

/// Forgets a closed tab.
pub fn forget(page: &adw::TabPage) {
    SIGNS.with_borrow_mut(|all| all.remove(page));
    READS.with_borrow_mut(|all| all.remove(page));
}

fn show(page: &adw::TabPage, state: Option<State>) {
    let Some(image) = SIGNS.with_borrow(|all| all.get(page).and_then(glib::WeakRef::upgrade)) else { return };
    // shortcut: coloured for the desktop's light or dark as it is now; a sign up as it changes keeps its colour until read again.
    let texture = state.and_then(|s| s.texture(adw::StyleManager::default().is_dark()));
    image.set_paintable(texture.as_ref());
    image.set_tooltip_text(state.map(State::label));
    image.update_property(&[gtk::accessible::Property::Label(state.map_or("", State::label))]);
    image.set_visible(texture.is_some());
}

impl Browser {
    /// The tab's sign taken away, and a read under way in its page told to stop (the Mac's
    /// clearPullRequestStatus): it went elsewhere, or the setting is off.
    pub fn clear_pull_request(&self, page: &adw::TabPage) {
        let reading = READS.with_borrow_mut(|all| all.get_mut(page).map(|n| *n = n.wrapping_add(1)).is_some());
        if reading {
            if let Some(view) = self.view(page) {
                view.evaluate_javascript("window.__searchCancelPRRead?.()", Some(WORLD), None, NO_CANCEL, |_| {});
            }
        }
        show(page, None);
    }

    /// The page's pull request read from its header, with Settings' switch on, once it has loaded
    /// or moved to another address of its own (the Mac's readPullRequestStatus).
    pub fn read_pull_request(&self, page: &adw::TabPage) {
        let Some(view) = self.view(page).filter(|v| !v.is_loading() && self.settings.borrow().pull_request_status) else { return };
        let Some(url) = view.uri().map(String::from) else { return };
        let Some(path) = path(&url) else { return self.clear_pull_request(page) };
        self.clear_pull_request(page);
        let read = READS.with_borrow_mut(|all| *all.entry(page.clone()).or_default());
        let arguments = glib::VariantDict::new(None);
        arguments.insert("address", url.as_str());
        arguments.insert("path", path.as_str());
        let (page, v) = (page.clone(), view.downgrade());
        view.call_async_javascript_function(INSPECT, Some(&arguments.end()), Some(WORLD), None, NO_CANCEL, move |answer| {
            // The address alone isn't enough: Back, a reload or the switch off and on can bring
            // the same one back while an answer is on its way.
            if READS.with_borrow(|all| all.get(&page).copied()) != Some(read) {
                return;
            }
            let state = answer.ok().filter(|a| a.is_string()).and_then(|a| State::named(&a.to_str()));
            if v.upgrade().is_some_and(|v| v.uri().as_deref() == Some(url.as_str())) {
                show(&page, state);
            }
        });
    }

    /// Settings' switch: every tab's read, or every sign taken away.
    pub fn pull_requests_shown(&self, on: bool) {
        for page in self.pages() {
            if on { self.read_pull_request(&page) } else { self.clear_pull_request(&page) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_request_paths() {
        assert_eq!(path("https://github.com/Owner/Repo.rs/pull/12").as_deref(), Some("/owner/repo.rs/pull/12"));
        assert_eq!(path("https://github.com/o/r/pull/12/").as_deref(), Some("/o/r/pull/12"));
        assert_eq!(path("https://github.com/o/r/pull/12/files?w=1#diff").as_deref(), Some("/o/r/pull/12"));
        assert_eq!(path("https://github.com/o/r/pull/12/checks").as_deref(), Some("/o/r/pull/12"));
        assert_eq!(path(&format!("https://github.com/o/r/pull/12/commits/{}", "a".repeat(40))).as_deref(), Some("/o/r/pull/12"));
        assert_eq!(path("https://github.com:443/o/r/pull/1").as_deref(), Some("/o/r/pull/1"));
        for not in [
            "http://github.com/o/r/pull/12",
            "https://gist.github.com/o/r/pull/12",
            "https://github.com:8443/o/r/pull/12",
            "https://me@github.com/o/r/pull/12",
            "https://github.com/o/r/pull/012",
            "https://github.com/o/r/pull/12/checks/abc",
            "https://github.com/o/r/pull/12/commits/abc",
            "https://github.com/o/r/issues/12",
            "https://github.com/o_x/r/pull/12",
            "https://github.com/o/r/pull/1%32",
            "https://github.com/o/r/pull/12/files/x/y",
        ] {
            assert_eq!(path(not), None, "{not}");
        }
    }

    #[test]
    fn states() {
        assert_eq!(State::named("merged"), Some(State::Merged));
        assert_eq!(State::named("Merged"), None);
        assert_eq!(State::Draft.colour(true), "#9198a1");
    }
}
