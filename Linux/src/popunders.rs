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

/// Whether a new window's `geometry` is one the page asked for. WebKitGTK gives a window that names
/// no size the window's default size (not its size on screen, which leaves out the frame's shadow,
/// nor its size maximized), at least 100 and kept within the screen. Its toolbars show either way,
/// so they can't tell, as the Mac's do.
/// shortcut: X11's work area is the bound rather than the monitor; a window whose default size is
/// past it on a desktop with panels counts as sized, and is let through.
pub fn sized(geometry: (i32, i32), default: (i32, i32), screen: Option<(i32, i32)>) -> bool {
    let kept = |side: i32, bound: Option<i32>| bound.map_or(side.max(100), |b| side.max(100).min(b));
    geometry != default && geometry != (kept(default.0, screen.map(|s| s.0)), kept(default.1, screen.map(|s| s.1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sized_windows() {
        // What the on-screen pass saw: the window 1190x730 on screen, 1200x740 by default.
        assert!(!sized((1200, 740), (1200, 740), Some((1280, 800))), "no size named");
        assert!(sized((690, 356), (1200, 740), Some((1280, 800))), "width=400,height=300 and the chrome");
        assert!(!sized((1280, 800), (1500, 900), Some((1280, 800))), "a default past the screen, kept on it");
        assert!(!sized((1500, 900), (1500, 900), None));
    }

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
