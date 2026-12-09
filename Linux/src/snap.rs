//! Capture… (the Mac's Snap.swift): a picture of part of the page, to the clipboard and, but
//! from a private tab, the downloads folder as a PNG. snap.js chooses; WebKit draws.

use crate::{Browser, NO_CANCEL, WORLD};
use gtk::{gdk, glib, prelude::*};
use std::rc::Rc;
use webkit::prelude::*;

impl Browser {
    /// The layer over the page in front; again, it goes away.
    pub fn capture(&self) {
        if let Some(view) = self.current_view() {
            view.evaluate_javascript(include_str!("snap.js"), Some(WORLD), None, NO_CANCEL, |_| {});
        }
    }

    /// snap.js chose: an area or an element of what shows, or the whole page.
    pub fn snap_said(self: &Rc<Self>, page: &adw::TabPage, said: &serde_json::Value) {
        let Some(view) = self.view(page) else { return };
        let whole = said["kind"] == "page";
        let region = if whole { webkit::SnapshotRegion::FullDocument } else { webkit::SnapshotRegion::Visible };
        let private = self.tab(page, |t| t.private).unwrap_or(true);
        let (b, said) = (self.clone(), said.clone());
        view.snapshot(region, webkit::SnapshotOptions::NONE, NO_CANCEL, move |shot| {
            let Ok(texture) = shot else { return b.toast("Couldn't capture the page") };
            let texture = if whole { texture } else { crop(&texture, &said).unwrap_or(texture) };
            b.window.clipboard().set_texture(&texture);
            if private {
                return b.toast("Capture copied");
            }
            let name = glib::DateTime::now_local().and_then(|t| t.format("Capture %Y-%m-%d at %H.%M.%S.png")).map_or_else(|_| "Capture.png".into(), |s| s.to_string());
            match texture.save_to_png(b.downloads_folder().join(name)) {
                Ok(()) => b.toast("Capture copied and saved in Downloads"),
                Err(_) => b.toast("Capture copied; it couldn't be saved"),
            }
        });
    }
}

/// The part chosen, in the viewport's CSS pixels (`vw` wide), out of a picture of what shows.
/// shortcut: an element taller than the window is cut at its edge; use Whole Page for those.
fn crop(texture: &gdk::Texture, said: &serde_json::Value) -> Option<gdk::Texture> {
    let (tw, th) = (texture.width(), texture.height());
    let scale = f64::from(tw) / said["vw"].as_f64().filter(|w| *w > 0.0)?;
    let at = |key: &str, most: i32| ((said[key].as_f64().unwrap_or(0.0) * scale).round() as i32).clamp(0, most);
    let (x, y) = (at("x", tw), at("y", th));
    let (w, h) = ((at("w", tw) + x).min(tw) - x, (at("h", th) + y).min(th) - y);
    if w < 1 || h < 1 {
        return None;
    }
    let stride = tw as usize * 4;
    let mut all = vec![0; stride * th as usize];
    texture.download(&mut all, stride);
    let part: Vec<u8> = (y..y + h).flat_map(|row| &all[row as usize * stride + x as usize * 4..][..w as usize * 4]).copied().collect();
    Some(gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(part), w as usize * 4).upcast())
}
