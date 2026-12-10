//! The Recorder (the Mac's DevToolsShared/Recorder.swift): what you do on a page — clicks, typing,
//! keys, scrolls, the pages it goes through — written down as steps, played back on the tab, and
//! saved as Chrome's Recorder JSON, which @puppeteer/replay and Chrome's own Recorder read (the
//! file's shape only; no code of theirs is used).
//!
//! Recording is a script in a world of its own, listening in the capture phase and posting each
//! step to a handler that is there only while recording; it takes only events the person made.
//! Playing back runs no recorded text as code: each step is data handed to one fixed function in
//! that world, which knows a short list of actions, and Search loads a navigate step's address
//! itself. A file read from disk goes through the same checks as a step from the page.

use crate::{Browser, NO_CANCEL};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webkit::prelude::*;

const WORLD: &str = "search-recorder";
const HANDLER: &str = "search-recorder";
const KINDS: [&str; 9] = ["setViewport", "navigate", "click", "doubleClick", "change", "keyDown", "keyUp", "scroll", "waitForElement"];
const LARGEST_FILE: usize = 5_000_000;
const MOST_STEPS: usize = 2_000;

fn record_script() -> String {
    format!("(function() {{\n{}\n{}\n}})();", include_str!("recorder-selectors.js"), include_str!("recorder-record.js"))
}

/// A step from a file or from the page, checked field by field and written back with only the
/// fields its kind uses, each of the type and size it should be; a step in a frame, or a kind not
/// listed, is refused.
pub fn check(raw: &Value) -> Result<Value, String> {
    let o = raw.as_object().ok_or("A step isn't an object with a type")?;
    let kind = o.get("type").and_then(Value::as_str).ok_or("A step isn't an object with a type")?;
    if !KINDS.contains(&kind) {
        return Err(format!("Not supported: a “{}” step", kind.chars().take(40).collect::<String>()));
    }
    if o.get("target").is_some_and(|t| t != "main") {
        return Err("Not supported: steps in other targets".into());
    }
    if o.get("frame").is_some_and(|f| !f.as_array().is_some_and(Vec::is_empty)) {
        return Err("Not supported: steps in frames".into());
    }
    let bad = |what: &str| format!("Not valid: {what}");
    let text = |key: &str, limit: usize| -> Result<Option<String>, String> {
        match o.get(key) {
            None => Ok(None),
            Some(Value::String(s)) if s.encode_utf16().count() <= limit => Ok(Some(s.clone())),
            Some(_) => Err(bad(key)),
        }
    };
    let number = |key: &str| -> Result<Option<f64>, String> {
        match o.get(key) {
            None => Ok(None),
            Some(Value::Number(n)) => n.as_f64().filter(|n| n.is_finite() && n.abs() <= 1_000_000.0).map(Some).ok_or_else(|| bad(key)),
            Some(_) => Err(bad(key)),
        }
    };
    let mut selectors: Vec<Vec<String>> = Vec::new();
    if let Some(list) = o.get("selectors") {
        let list = list.as_array().filter(|l| l.len() <= 10).ok_or_else(|| bad("selectors"))?;
        for entry in list {
            let parts = entry.as_array().cloned().unwrap_or_else(|| vec![entry.clone()]);
            if parts.is_empty() || parts.len() > 5 {
                return Err(bad("selectors"));
            }
            let parts = parts.iter().map(|p| p.as_str().filter(|p| !p.is_empty() && p.encode_utf16().count() <= 2_000).map(String::from)).collect::<Option<Vec<_>>>();
            selectors.push(parts.ok_or_else(|| bad("selectors"))?);
        }
    }
    let mut out = Map::new();
    out.insert("type".into(), kind.into());
    if kind != "navigate" && kind != "setViewport" {
        out.insert("target".into(), "main".into());
    }
    if !selectors.is_empty() {
        out.insert("selectors".into(), json!(selectors));
    }
    let needs_selectors = || if selectors.is_empty() { Err(bad("selectors")) } else { Ok(()) };
    match kind {
        "navigate" => {
            let url = text("url", 8_000)?.filter(|u| glib::Uri::parse(u, glib::UriFlags::NONE).is_ok_and(|u| ["http", "https"].contains(&u.scheme().to_lowercase().as_str()))).ok_or_else(|| bad("url"))?;
            out.insert("url".into(), url.into());
        }
        "click" | "doubleClick" => {
            needs_selectors()?;
            for key in ["offsetX", "offsetY"] {
                if let Some(n) = number(key)? {
                    out.insert(key.into(), n.into());
                }
            }
            if let Some(button) = text("button", 16)? {
                if !["primary", "auxiliary", "secondary"].contains(&button.as_str()) {
                    return Err(bad("button"));
                }
                if button != "primary" {
                    out.insert("button".into(), button.into());
                }
            }
        }
        "change" => {
            needs_selectors()?;
            out.insert("value".into(), text("value", 100_000)?.ok_or_else(|| bad("value"))?.into());
        }
        "keyDown" | "keyUp" => {
            out.insert("key".into(), text("key", 32)?.filter(|k| !k.is_empty()).ok_or_else(|| bad("key"))?.into());
        }
        "scroll" => {
            out.insert("x".into(), number("x")?.unwrap_or(0.0).into());
            out.insert("y".into(), number("y")?.unwrap_or(0.0).into());
        }
        "waitForElement" => needs_selectors()?,
        _ => {
            let (Some(w), Some(h)) = (number("width")?, number("height")?) else { return Err(bad("viewport")) };
            if !(50.0..=4096.0).contains(&w) || !(50.0..=4096.0).contains(&h) {
                return Err(bad("viewport"));
            }
            out.extend([("width".into(), (w as i64).into()), ("height".into(), (h as i64).into()), ("deviceScaleFactor".into(), 1.into()), ("isMobile".into(), false.into()), ("hasTouch".into(), false.into()), ("isLandscape".into(), false.into())]);
        }
    }
    let navigation = o.get("assertedEvents").and_then(Value::as_array).is_some_and(|e| e.iter().any(|e| e["type"] == "navigation"));
    if kind == "navigate" || navigation {
        let mut event = json!({"type": "navigation"});
        if kind == "navigate" {
            event["url"] = out["url"].clone();
        }
        let title = o.get("assertedEvents").and_then(|e| e[0]["title"].as_str()).or(o.get("title").and_then(Value::as_str));
        if let Some(title) = title {
            event["title"] = title.chars().take(200).collect::<String>().into();
        }
        out.insert("assertedEvents".into(), json!([event]));
    }
    Ok(Value::Object(out))
}

/// A file of Chrome's Recorder JSON, checked before anything of it is kept.
pub fn read_file(data: &[u8]) -> Result<(String, Vec<Value>), String> {
    if data.len() > LARGEST_FILE {
        return Err("Not valid: not a recording".into());
    }
    let raw: Value = serde_json::from_slice(data).map_err(|_| "Not valid: not a recording")?;
    let steps = raw["steps"].as_array().filter(|s| s.len() <= MOST_STEPS).ok_or("Not valid: steps")?;
    let title = raw["title"].as_str().unwrap_or("Imported recording").chars().take(200).collect();
    Ok((title, steps.iter().map(check).collect::<Result<_, _>>()?))
}

/// One line for the list.
pub fn summary(step: &Value) -> String {
    let target = step["selectors"][0][0].as_str().unwrap_or("");
    let n = |key: &str| step[key].as_f64().unwrap_or(0.0) as i64;
    let s = |key: &str| step[key].as_str().unwrap_or("").to_string();
    match step["type"].as_str().unwrap_or("") {
        "setViewport" => format!("Set viewport {} × {}", n("width"), n("height")),
        "navigate" => format!("Navigate to {}", s("url")),
        "click" => format!("{} {target}", match step["button"].as_str() { Some("secondary") => "Right-click", Some("auxiliary") => "Middle-click", _ => "Click" }),
        "doubleClick" => format!("Double-click {target}"),
        "change" => format!("Change {target} to “{}”", s("value")),
        "keyDown" => format!("Key down {}", s("key")),
        "keyUp" => format!("Key up {}", s("key")),
        "scroll" => format!("Scroll to {}, {}{}", n("x"), n("y"), if target.is_empty() { String::new() } else { format!(" in {target}") }),
        _ => format!("Wait for {target}"),
    }
}

pub struct Recorder {
    window: adw::Window,
    list: gtk::ListBox,
    status: gtk::Label,
    record: gtk::Button,
    play: gtk::Button,
    title: RefCell<String>,
    steps: RefCell<Vec<Value>>,
    /// The page being recorded, its handler, and the script for its next pages.
    recording: RefCell<Option<(webkit::WebView, glib::SignalHandlerId, webkit::UserScript)>>,
    /// Which run of the steps is playing; Stop starts another that none is.
    run: Cell<u32>,
    playing: Cell<bool>,
    last_input: Cell<Option<Instant>>,
}

impl Browser {
    /// View › Recorder: its window, beside this one.
    pub fn recorder(self: &Rc<Self>) -> Rc<Recorder> {
        if let Some(r) = self.recorder.borrow().clone() {
            return r;
        }
        let record = gtk::Button::builder().icon_name("media-record-symbolic").tooltip_text("Record").build();
        let play = gtk::Button::builder().icon_name("media-playback-start-symbolic").tooltip_text("Play on This Tab").build();
        let open = gtk::Button::builder().icon_name("document-open-symbolic").tooltip_text("Open a Recording…").build();
        let save = gtk::Button::builder().icon_name("document-save-symbolic").tooltip_text("Save as Chrome Recorder JSON…").build();
        let header = adw::HeaderBar::new();
        header.pack_start(&record);
        header.pack_start(&play);
        header.pack_end(&save);
        header.pack_end(&open);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["navigation-sidebar"]).build();
        list.set_placeholder(Some(&adw::StatusPage::builder().icon_name("media-record-symbolic").description("Record what you do on the tab in front, or open a recording").css_classes(["compact"]).build()));
        let status = gtk::Label::builder().wrap(true).xalign(0.0).margin_start(12).margin_end(12).margin_top(6).margin_bottom(6).visible(false).build();
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&header);
        bars.set_content(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).child(&list).build()));
        bars.add_bottom_bar(&status);
        let window = adw::Window::builder().title("Recorder").default_width(380).default_height(520).transient_for(&self.window).hide_on_close(true).content(&bars).build();
        // Search's own window, with Search's menus, not an application of its own.
        window.set_application(self.window.application().as_ref());
        let r = Rc::new(Recorder { window, list, status, record: record.clone(), play: play.clone(), title: RefCell::default(), steps: RefCell::default(), recording: RefCell::default(), run: Cell::new(0), playing: Cell::new(false), last_input: Cell::new(None) });
        let b = self.clone();
        record.connect_clicked(move |_| b.recorder_toggle());
        let b = self.clone();
        play.connect_clicked(move |_| b.recorder_play());
        let b = self.clone();
        open.connect_clicked(move |_| b.recorder_open());
        let b = self.clone();
        save.connect_clicked(move |_| b.recorder_save());
        let b = self.clone();
        r.window.connect_close_request(move |_| {
            b.recorder_stop();
            glib::Propagation::Proceed
        });
        *self.recorder.borrow_mut() = Some(r.clone());
        r
    }

    pub fn recorder_show(self: &Rc<Self>) {
        let r = self.recorder();
        // Nekoland raises a window already up only with a recent click of its own, which the
        // desktop's menu bar never gives; one shown anew comes up in front.
        r.window.set_visible(false);
        r.window.present();
        self.recorder_list(None);
    }

    /// Record, or Stop what is recording or playing.
    pub fn recorder_toggle(self: &Rc<Self>) {
        let r = self.recorder();
        if r.recording.borrow().is_some() || r.playing.get() {
            return self.recorder_stop();
        }
        let Some(view) = self.current_view() else { return };
        let Some(content) = view.user_content_manager() else { return };
        let zoom = view.zoom_level().max(0.1);
        let mut steps = vec![json!({"type": "setViewport", "width": (view.width() as f64 / zoom) as i64, "height": (view.height() as f64 / zoom) as i64, "deviceScaleFactor": 1, "isMobile": false, "hasTouch": false, "isLandscape": false})];
        if let Some(url) = view.uri().map(String::from).filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
            let title = view.title().map(String::from).unwrap_or_default();
            steps.push(json!({"type": "navigate", "url": url, "assertedEvents": [{"type": "navigation", "url": url, "title": title}]}));
        }
        *r.steps.borrow_mut() = steps;
        *r.title.borrow_mut() = format!("Recording {}", glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d %H:%M").ok()).unwrap_or_default());
        content.register_script_message_handler(HANDLER, Some(WORLD));
        let b = self.clone();
        let handler = content.connect_script_message_received(Some(HANDLER), move |_, value| b.recorder_heard(&value.to_str()));
        let script = webkit::UserScript::for_world(&record_script(), webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, WORLD, &[], &[]);
        content.add_script(&script);
        view.evaluate_javascript(&record_script(), Some(WORLD), None, NO_CANCEL, |_| {});
        *r.recording.borrow_mut() = Some((view, handler, script));
        r.last_input.set(None);
        self.recorder_list(None);
    }

    pub fn recorder_stop(self: &Rc<Self>) {
        let Some(r) = self.recorder.borrow().clone() else { return };
        r.run.set(r.run.get() + 1);
        r.playing.set(false);
        if let Some((view, handler, script)) = r.recording.take() {
            if let Some(content) = view.user_content_manager() {
                content.disconnect(handler);
                content.unregister_script_message_handler(HANDLER, Some(WORLD));
                content.remove_script(&script);
            }
            view.evaluate_javascript("if (window.__searchRecorder) window.__searchRecorder.stop();", Some(WORLD), None, NO_CANCEL, |_| {});
        }
        self.recorder_list(None);
    }

    /// A message from the recording script, in its own world on the page's main frame.
    fn recorder_heard(self: &Rc<Self>, message: &str) {
        let Some(r) = self.recorder.borrow().clone() else { return };
        let Ok(body) = serde_json::from_str::<Value>(message) else { return };
        if r.recording.borrow().is_none() || r.steps.borrow().len() >= MOST_STEPS {
            return;
        }
        match body["kind"].as_str() {
            Some("step") => {
                let Ok(step) = check(&body["step"]) else { return };
                if step["type"] == "navigate" || step["type"] == "setViewport" {
                    return;
                }
                r.last_input.set(Some(Instant::now()));
                let mut steps = r.steps.borrow_mut();
                // A field typed into is one step, with what it holds at the end.
                match steps.last_mut() {
                    Some(last) if step["type"] == "change" && last["type"] == "change" && last["selectors"] == step["selectors"] => last["value"] = step["value"].clone(),
                    _ => steps.push(step),
                }
            }
            Some("load") => {
                let Ok(step) = check(&json!({"type": "navigate", "url": body["url"], "title": body["title"]})) else { return };
                let mut steps = r.steps.borrow_mut();
                // The step just before a page loads led there, or the address changed on its own.
                let led = r.last_input.get().is_some_and(|t| t.elapsed() < Duration::from_secs(5));
                match steps.last_mut() {
                    Some(last) if last["type"] == "navigate" && last["url"] == step["url"] => return,
                    Some(last) if led && ["click", "doubleClick", "keyDown", "keyUp", "change"].contains(&last["type"].as_str().unwrap_or("")) => last["assertedEvents"] = json!([{"type": "navigation"}]),
                    _ => steps.push(step),
                }
            }
            _ => return,
        }
        self.recorder_list(None);
    }

    /// Each step in turn on the tab in front; the first that fails stops the run there.
    pub fn recorder_play(self: &Rc<Self>) {
        let r = self.recorder();
        if r.recording.borrow().is_some() || r.playing.get() || r.steps.borrow().is_empty() {
            return;
        }
        let Some(view) = self.current_view() else { return };
        let steps = r.steps.borrow().clone();
        r.run.set(r.run.get() + 1);
        let run = r.run.get();
        r.playing.set(true);
        let b = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let still = || r.run.get() == run;
            for (i, step) in steps.iter().enumerate() {
                if !still() {
                    return;
                }
                b.recorder_list(Some((i, None)));
                match step["type"].as_str() {
                    // The size is the device toolbar's, only while it's up.
                    Some("setViewport") => b.device_size(step["width"].as_i64().unwrap_or(0) as i32, step["height"].as_i64().unwrap_or(0) as i32),
                    Some("navigate") => {
                        view.load_uri(step["url"].as_str().unwrap_or(""));
                        settle(&view).await;
                    }
                    _ => {
                        let args = glib::VariantDict::new(None);
                        args.insert("json", step.to_string());
                        let body = format!("const step = JSON.parse(json);\n{}\n{}", include_str!("recorder-selectors.js"), include_str!("recorder-replay.js"));
                        let answer = view.call_async_javascript_function_future(&body, Some(&args.end()), Some(WORLD), None).await;
                        let answer: Value = answer.ok().and_then(|v| v.to_json(0)).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
                        if answer["ok"] != true {
                            if still() {
                                r.playing.set(false);
                                let error = answer["error"].as_str().unwrap_or("The step couldn't run on this page").to_string();
                                b.recorder_list(Some((i, Some(error))));
                            }
                            return;
                        }
                        // A click may start loading a page a moment later.
                        glib::timeout_future(Duration::from_millis(150)).await;
                        if step.get("assertedEvents").is_some() || view.is_loading() {
                            settle(&view).await;
                        }
                    }
                }
            }
            if still() {
                r.playing.set(false);
                b.recorder_list(None);
                r.status.set_label("Played");
                r.status.set_visible(true);
            }
        });
    }

    fn recorder_save(self: &Rc<Self>) {
        let r = self.recorder();
        let data = json!({"title": *r.title.borrow(), "steps": *r.steps.borrow()});
        let Ok(text) = serde_json::to_string_pretty(&data) else { return };
        let name: String = r.title.borrow().chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '-' }).take(80).collect();
        let dialog = gtk::FileDialog::builder().title("Save Recording").initial_folder(&downloads()).initial_name(format!("{}.json", name.trim())).build();
        let r2 = r.clone();
        dialog.save(Some(&r.window), NO_CANCEL, move |file| {
            let Ok(file) = file else { return };
            if let Err(e) = file.replace_contents(text.as_bytes(), None, false, gio::FileCreateFlags::REPLACE_DESTINATION, NO_CANCEL) {
                r2.status.set_label(&format!("Couldn't save: {}", e.message()));
                r2.status.set_visible(true);
            }
        });
    }

    fn recorder_open(self: &Rc<Self>) {
        let r = self.recorder();
        if r.recording.borrow().is_some() || r.playing.get() {
            return;
        }
        let filter = gtk::FileFilter::new();
        filter.add_suffix("json");
        filter.set_name(Some("Recordings"));
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder().title("Open a Recording").initial_folder(&downloads()).filters(&filters).build();
        let b = self.clone();
        dialog.open(Some(&r.window), NO_CANCEL, move |file| {
            let Ok(file) = file else { return };
            let read = file.load_contents(NO_CANCEL).map_err(|e| e.message().to_string()).and_then(|(data, _)| read_file(&data));
            let r = b.recorder();
            match read {
                Ok((title, steps)) => {
                    *r.title.borrow_mut() = title;
                    *r.steps.borrow_mut() = steps;
                    b.recorder_list(None);
                }
                Err(e) => {
                    b.recorder_list(None);
                    r.status.set_label(&format!("Not opened. {e}"));
                    r.status.set_visible(true);
                }
            }
        });
    }

    /// The steps in the list; `at`, the one playing and why it failed.
    fn recorder_list(self: &Rc<Self>, at: Option<(usize, Option<String>)>) {
        let Some(r) = self.recorder.borrow().clone() else { return };
        let recording = r.recording.borrow().is_some();
        let busy = recording || r.playing.get();
        r.record.set_icon_name(if busy { "media-playback-stop-symbolic" } else { "media-record-symbolic" });
        r.record.set_tooltip_text(Some(if busy { "Stop" } else { "Record" }));
        r.play.set_sensitive(!busy && !r.steps.borrow().is_empty());
        // Row by row: remove_all() takes the placeholder too.
        while let Some(row) = r.list.row_at_index(0) {
            r.list.remove(&row);
        }
        for (i, step) in r.steps.borrow().iter().enumerate() {
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&summary(step)).as_str()).title_lines(2).build();
            let remove = gtk::Button::builder().icon_name("list-remove-symbolic").tooltip_text("Remove This Step").valign(gtk::Align::Center).sensitive(!busy).css_classes(["flat"]).build();
            let b = self.clone();
            remove.connect_clicked(move |_| {
                if let Some(r) = b.recorder.borrow().clone() {
                    if i < r.steps.borrow().len() {
                        r.steps.borrow_mut().remove(i);
                    }
                }
                b.recorder_list(None);
            });
            row.add_suffix(&remove);
            r.list.append(&row);
        }
        let failed = at.as_ref().and_then(|(_, e)| e.clone());
        match &at {
            Some((i, _)) => r.list.select_row(r.list.row_at_index(*i as i32).as_ref()),
            None => r.list.unselect_all(),
        }
        r.status.set_visible(recording || failed.is_some());
        r.status.set_label(&match (recording, failed) {
            (true, _) => format!("Recording {} steps", r.steps.borrow().len()),
            (_, Some(error)) => format!("Step {} failed: {error}", at.map_or(0, |(i, _)| i + 1)),
            _ => String::new(),
        });
    }
}

/// Where recordings are saved and opened from first: never the folder Search was started in.
pub fn downloads() -> gio::File {
    // As the browser's downloads (prefs.rs), ~/Downloads without user-dirs, home only if that isn't there.
    let folder = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"));
    gio::File::for_path(if folder.is_dir() { folder } else { glib::home_dir() })
}

/// Until the page has loaded, at most 20 s.
async fn settle(view: &webkit::WebView) {
    glib::timeout_future(Duration::from_millis(150)).await;
    let start = Instant::now();
    while view.is_loading() && start.elapsed() < Duration::from_secs(20) {
        glib::timeout_future(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_checked() {
        let click = check(&json!({"type": "click", "target": "main", "selectors": ["#go", ["aria/Go[role=\"button\"]"]], "offsetX": 3, "button": "primary", "junk": 1})).unwrap();
        assert_eq!(click, json!({"type": "click", "target": "main", "selectors": [["#go"], ["aria/Go[role=\"button\"]"]], "offsetX": 3.0}));
        assert_eq!(summary(&click), "Click #go");
        assert!(check(&json!({"type": "click", "selectors": ["#a"], "frame": [0]})).is_err());
        assert!(check(&json!({"type": "click"})).is_err());
        assert!(check(&json!({"type": "navigate", "url": "javascript:alert(1)"})).is_err());
        assert!(check(&json!({"type": "setViewport", "width": 10, "height": 800})).is_err());
        assert!(check(&json!({"type": "customStep", "name": "x"})).is_err());
        assert!(check(&json!({"type": "keyDown", "key": true})).is_err());
        let nav = check(&json!({"type": "navigate", "url": "https://example.org/", "title": "Ex"})).unwrap();
        assert_eq!(nav["assertedEvents"], json!([{"type": "navigation", "url": "https://example.org/", "title": "Ex"}]));
        let file = serde_json::to_vec(&json!({"title": "T", "steps": [nav, click]})).unwrap();
        let (title, steps) = read_file(&file).unwrap();
        assert_eq!((title.as_str(), steps.len()), ("T", 2));
        // Written and read again, a recording is the same.
        assert_eq!(steps.iter().map(|s| check(s).unwrap()).collect::<Vec<_>>(), steps);
    }
}
