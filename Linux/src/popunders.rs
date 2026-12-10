//! Pop-unders (the Mac's PopUnders.swift, #2025): on some streaming and download sites the first
//! click anywhere on the page opens an ad for another site in a new tab. It comes with a real click,
//! the click's one window, so the pop-up rule lets it through; the block lists miss it, as these
//! networks serve from fresh domains every few days. So a new tab a page asks for on a press of the
//! mouse is refused when it is a web page of another site than the page's and the pressed link's, in
//! a window with no size (sign in with Google, payment and share windows open with one), and said as
//! a refused pop-up is, with Open. A key or a menu item opens as before. On wherever Block Ads and
//! Trackers is: off with it, on a site it is paused for, and on one whose pop-ups you allowed.
//! What was pressed comes from selection.js, in Search's world, which the page can't see.
//! shortcut: WebKitGTK names no asking frame, so a frame's own site isn't counted as the page's; a
//! frame of another site that opens its own site's page on a click is refused too.

use crate::site_data::site;
use std::{cell::RefCell, collections::HashMap, time::{Duration, Instant}};

thread_local! {
    /// Each tab's last press: the mouse's (and the link it was on), or a key's or a menu's.
    static PRESSES: RefCell<HashMap<adw::TabPage, (bool, String, Instant)>> = RefCell::default();
}

pub fn pressed(page: &adw::TabPage, mouse: bool, link: &str) {
    PRESSES.with_borrow_mut(|all| all.insert(page.clone(), (mouse, link.to_string(), Instant::now())));
}

pub fn forget(page: &adw::TabPage) {
    PRESSES.with_borrow_mut(|all| all.remove(page));
}

/// The link under the page's last press, when that was the mouse's, in the last five seconds.
pub fn mouse_press(page: &adw::TabPage) -> Option<String> {
    PRESSES.with_borrow(|all| all.get(page).filter(|p| p.0 && p.2.elapsed() < Duration::from_secs(5)).map(|p| p.1.clone()))
}

/// Whether a new tab asked for on a press of the mouse is a pop-under: a web page on another site
/// than the page's and the pressed link's, in a window with no size.
pub fn refuses(target: &str, page: &str, link: &str, sized: bool) -> bool {
    let Some(target) = site(target).filter(|_| !sized) else { return false };
    ![page, link].iter().any(|own| site(own).as_deref() == Some(target.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pop_unders() {
        let page = "https://www.stream.net/watch/1";
        assert!(refuses("https://ads.fresh-domain.xyz/land", page, "", false));
        // A sized window, the page's own site, the pressed link's, or nothing that is a web page: left alone.
        assert!(!refuses("https://ads.fresh-domain.xyz/land", page, "", true));
        assert!(!refuses("https://cdn.stream.net/next", page, "", false));
        assert!(!refuses("https://news.example.org/story", page, "https://www.news.example.org/story", false));
        assert!(!refuses("about:blank", page, "", false));
        assert!(!refuses("javascript:void(0)", page, "", false));
        // A link elsewhere doesn't cover a third site.
        assert!(refuses("https://ads.fresh-domain.xyz/", page, "https://news.example.org/", false));
    }
}
