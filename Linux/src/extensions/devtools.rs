//! Extension DevTools, the Mac's ExtensionDevtools: an extension's `devtools_page` and the panels
//! it makes with `chrome.devtools.panels.create`. Search here has no DevTools of its own to put them
//! in (Web Inspector is WebKit's), so View › Extension DevTools opens a window beside the browser's
//! for the tab in front: each enabled extension's devtools page loads there unseen, as in Chrome,
//! and the panels it makes are the window's tabs. As on the Mac, a panel is a frame of its devtools
//! page (`ext_api.js`), so what shows under a panel is that page's view, the panel laid over it.

use super::*;

/// Each extension's panels at most, as on the Mac: a page asking in a loop fills no strip.
const LIMIT: usize = 8;
const UNAVAILABLE: &str = "DevTools is unavailable for this extension and inspected page.";

/// inspectedWindow.eval in the page's own world, answered as Chrome answers: [result, exceptionInfo].
const EVAL: &str = r#"let value;
try { value = (0, eval)(source); } catch (error) { return JSON.stringify([null, { isException: true, value: String(error) }]); }
try { return JSON.stringify([value === undefined ? null : value, null]); }
catch (_) { return JSON.stringify([null, { isError: true, code: "E_FAILED", description: "DevTools evaluation must return a JSON value.", details: [] }]); }"#;

thread_local! {
    /// The devtools pages up, with what their chrome.devtools is told: the tab and the theme.
    static INSPECTING: RefCell<Vec<(glib::WeakRef<webkit::WebView>, Value)>> = RefCell::default();
}

/// What chrome.devtools says in `view`, when it is a devtools page Search loaded.
pub fn inspecting(view: &webkit::WebView) -> Option<Value> {
    INSPECTING.with_borrow_mut(|all| {
        all.retain(|(w, _)| w.upgrade().is_some());
        all.iter().find(|(w, _)| w.upgrade().as_ref() == Some(view)).map(|(_, v)| v.clone())
    })
}

/// A page of the extension's own: an .html path inside its folder, without "." or ".." parts,
/// its query and fragment kept. None for an address elsewhere (the Mac's ownPage).
pub fn own_page(raw: &str) -> Option<String> {
    let path = raw.trim();
    if path.starts_with("//") {
        return None;
    }
    let (file, rest) = path.split_at(path.find(['?', '#']).unwrap_or(path.len()));
    let decoded = glib::Uri::unescape_string(file, None::<&str>)?;
    let parts: Vec<&str> = decoded.strip_prefix('/').unwrap_or(&decoded).split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\0', '\\', ':', '?', '#'])) {
        return None;
    }
    let name = parts.last()?.to_ascii_lowercase();
    (name.ends_with(".html") || name.ends_with(".htm")).then(|| format!("{}{rest}", parts.join("/")))
}

fn failure(message: &str) -> Value {
    json!([null, {"isError": true, "code": "E_FAILED", "description": message, "details": []}])
}

/// A devtools page Search loaded: whose it is, its view, and its panels, each a page of the window's.
struct Host {
    ext: String,
    view: webkit::WebView,
    panels: Vec<(String, gtk::Box)>,
}

pub struct DevTools {
    window: adw::Window,
    stack: adw::ViewStack,
    bars: adw::ToolbarView,
    empty: adw::StatusPage,
    hosts: RefCell<Vec<Host>>,
    /// The tab inspected.
    tab: RefCell<Option<adw::TabPage>>,
    /// The extension whose devtools page is shown, under one of its panels.
    shown: RefCell<Option<String>>,
    made: Cell<u32>,
}

impl Browser {
    fn devtools(self: &Rc<Self>) -> Rc<DevTools> {
        if let Some(d) = self.devtools.borrow().clone() {
            return d;
        }
        let stack = adw::ViewStack::new();
        let header = adw::HeaderBar::builder().title_widget(&adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).build()).build();
        let empty = adw::StatusPage::builder().icon_name("applications-engineering-symbolic").title("No Extension Panels").description("Panels that extensions with a DevTools page make for the tab in front show here").build();
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&header);
        bars.set_content(Some(&empty));
        let window = adw::Window::builder().title("Extension DevTools").default_width(720).default_height(480).transient_for(&self.window).hide_on_close(true).content(&bars).build();
        // Search's own window, with Search's menus, not an application of its own.
        window.set_application(self.window.application().as_ref());
        let d = Rc::new(DevTools { window, stack, bars, empty, hosts: RefCell::default(), tab: RefCell::default(), shown: RefCell::default(), made: Cell::new(0) });
        let b = Rc::downgrade(self);
        d.stack.connect_visible_child_name_notify(move |_| {
            if let Some(b) = b.upgrade() {
                b.devtools_switch();
            }
        });
        let b = Rc::downgrade(self);
        d.window.connect_close_request(move |_| {
            if let Some(b) = b.upgrade() {
                b.devtools_stop();
            }
            glib::Propagation::Proceed
        });
        *self.devtools.borrow_mut() = Some(d.clone());
        d
    }

    /// View › Extension DevTools.
    pub fn devtools_show(self: &Rc<Self>) {
        let d = self.devtools();
        // Nekoland raises a window already up only with a recent click of its own (recorder.rs).
        d.window.set_visible(false);
        d.window.present();
        self.devtools_start();
    }

    /// The devtools page of each extension that is on and has one, for the tab in front.
    fn devtools_start(self: &Rc<Self>) {
        self.devtools_stop();
        let Some(d) = self.devtools.borrow().clone() else { return };
        // Not a private tab: extensions hear nothing of those.
        let Some(page) = self.current().filter(|p| self.tab(p, |t| !t.private) == Some(true)) else { return };
        let tab = self.tab(&page, |t| t.id).unwrap_or(0);
        *d.tab.borrow_mut() = Some(page);
        let theme = if adw::StyleManager::default().is_dark() { "dark" } else { "default" };
        let pages: Vec<(String, String)> = self.exts.borrow().iter().filter(|e| e.info.enabled).filter_map(|e| Some((e.info.id.clone(), own_page(e.manifest["devtools_page"].as_str()?)?))).collect();
        for (id, path) in pages {
            if self.ext_file(&id, path.split(['?', '#']).next().unwrap_or("")).is_none() {
                continue;
            }
            let view = self.ext_view(&id, "devtools");
            INSPECTING.with_borrow_mut(|all| all.push((view.downgrade(), json!({"tabId": tab, "theme": theme}))));
            // A devtools page loaded again makes its panels again.
            let (b, ext) = (Rc::downgrade(self), id.clone());
            view.connect_load_changed(move |_, event| {
                if let (webkit::LoadEvent::Committed, Some(b)) = (event, b.upgrade()) {
                    b.devtools_forget(&ext);
                }
            });
            view.load_uri(&format!("{SCHEME}://{id}/{path}"));
            d.hosts.borrow_mut().push(Host { ext: id, view, panels: Vec::new() });
        }
    }

    /// The window closed: the devtools pages go, and their panels.
    fn devtools_stop(&self) {
        let Some(d) = self.devtools.borrow().clone() else { return };
        let exts: Vec<String> = d.hosts.borrow().iter().map(|h| h.ext.clone()).collect();
        for ext in exts {
            self.devtools_forget(&ext);
        }
        for host in d.hosts.take() {
            INSPECTING.with_borrow_mut(|all| all.retain(|(w, _)| w.upgrade().as_ref() != Some(&host.view)));
        }
        d.tab.take();
    }

    /// Another tab in front while the window is up: its own devtools pages, as each tab has its DevTools.
    pub(super) fn devtools_follow(self: &Rc<Self>) {
        let Some(d) = self.devtools.borrow().clone() else { return };
        if d.window.is_visible() && *d.tab.borrow() != self.current() {
            self.devtools_start();
        }
    }

    /// The inspected tab went to another page: network.onNavigated.
    pub(super) fn devtools_navigated(&self, page: &adw::TabPage, url: &str) {
        let Some(d) = self.devtools.borrow().clone() else { return };
        if d.tab.borrow().as_ref() == Some(page) {
            let places = d.hosts.borrow().iter().map(|h| (h.view.clone(), None)).collect();
            self.ext_ask(places, json!({"event": "devtools.network.onNavigated", "args": [url]}), |_| {});
        }
    }

    fn devtools_tell(&self, view: &webkit::WebView, event: &str, args: Value) {
        self.ext_ask(vec![(view.clone(), None)], json!({"event": event, "args": args}), |_| {});
    }

    /// A panel picked: its devtools page's view goes under it and shows it, and another
    /// extension's page is told its panel is hidden.
    fn devtools_switch(&self) {
        let Some(d) = self.devtools.borrow().clone() else { return };
        let picked = d.stack.visible_child_name().map(String::from);
        let found = picked.as_ref().and_then(|name| d.hosts.borrow().iter().find_map(|h| h.panels.iter().find(|p| &p.0 == name).map(|p| (h.ext.clone(), h.view.clone(), p.1.clone()))));
        let before = d.shown.replace(found.as_ref().map(|f| f.0.clone()));
        if let Some(before) = before.filter(|b| found.as_ref().map(|f| &f.0) != Some(b)) {
            let view = d.hosts.borrow().iter().find(|h| h.ext == before).map(|h| h.view.clone());
            if let Some(view) = view {
                self.devtools_tell(&view, "devtools.hide", json!([]));
            }
        }
        let Some((_, view, holder)) = found else { return };
        if view.parent().as_ref() != Some(holder.upcast_ref::<gtk::Widget>()) {
            if let Some(parent) = view.parent().and_downcast::<gtk::Box>() {
                parent.remove(&view);
            }
            view.set_vexpand(true);
            holder.append(&view);
        }
        self.devtools_tell(&view, "devtools.show", json!([picked]));
    }

    /// An extension's panels gone from the window.
    fn devtools_forget(&self, ext: &str) {
        let Some(d) = self.devtools.borrow().clone() else { return };
        let holders: Vec<gtk::Box> = d.hosts.borrow_mut().iter_mut().filter(|h| h.ext == ext).flat_map(|h| h.panels.drain(..).map(|p| p.1)).collect();
        if d.shown.borrow().as_deref() == Some(ext) {
            d.shown.take();
        }
        for holder in holders {
            d.stack.remove(&holder);
        }
        if d.stack.pages().n_items() == 0 {
            d.bars.set_content(Some(&d.empty));
        }
    }

    /// chrome.devtools' calls, from the devtools page Search loaded for the extension (or its panels' frames).
    pub(super) fn devtools_call(self: &Rc<Self>, id: &str, ctx: &Ctx, call: &str, args: &[Value], reply: Reply) {
        let Some(d) = self.devtools.borrow().clone() else { return reply(Err(UNAVAILABLE.into())) };
        let Ctx::Page(view, None) = ctx else { return reply(Err(UNAVAILABLE.into())) };
        if !d.hosts.borrow().iter().any(|h| h.ext == id && &h.view == view) {
            return reply(Err(UNAVAILABLE.into()));
        }
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
        match call {
            "devtools.panels.create" => {
                let title: String = arg(0).as_str().unwrap_or("").trim().chars().take(40).collect();
                let own = arg(2).as_str().and_then(own_page).is_some_and(|p| self.ext_file(id, p.split(['?', '#']).next().unwrap_or("")).is_some());
                let count = d.hosts.borrow().iter().find(|h| h.ext == id).map_or(0, |h| h.panels.len());
                if !own || count >= LIMIT {
                    return reply(Err("Could not add the panel. Select an HTML file from this extension and check the panel limit.".into()));
                }
                d.made.set(d.made.get() + 1);
                let panel = format!("{id}:{}", d.made.get());
                let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
                if let Some(h) = d.hosts.borrow_mut().iter_mut().find(|h| h.ext == id) {
                    h.panels.push((panel.clone(), holder.clone()));
                }
                d.bars.set_content(Some(&d.stack));
                // shortcut: the toolbar's puzzle for every panel, not the icon the extension gives, as a
                // ViewStack page takes only an icon name; a switcher of our own would show it.
                d.stack.add_titled_with_icon(&holder, Some(&panel), if title.is_empty() { "Panel" } else { &title }, "application-x-addon-symbolic");
                reply(Ok(json!(panel)));
            }
            "devtools.panels.show" => {
                let panel = arg(0).as_str().unwrap_or("").to_string();
                if !d.hosts.borrow().iter().any(|h| h.ext == id && h.panels.iter().any(|p| p.0 == panel)) {
                    return reply(Err("Unknown extension panel.".into()));
                }
                d.stack.set_visible_child_name(&panel);
                reply(Ok(Value::Null));
            }
            "devtools.inspectedWindow.eval" | "devtools.inspectedWindow.reload" => {
                let page = d.tab.borrow().clone();
                let Some((page, target)) = page.and_then(|p| self.view(&p).map(|v| (p, v))) else { return reply(Err(UNAVAILABLE.into())) };
                if PROTECTED.iter().any(|p| matches(p, &self.url(&page))) {
                    return reply(Err("The extensions gallery cannot be scripted.".into()));
                }
                let options = arg(if call.ends_with("eval") { 1 } else { 0 });
                if call.ends_with("reload") {
                    if options.as_object().is_some_and(|o| o.keys().any(|k| k != "ignoreCache")) {
                        return reply(Err("DevTools reload supports only the ignoreCache option.".into()));
                    }
                    if options["ignoreCache"] == true {
                        target.reload_bypass_cache();
                    } else {
                        target.reload();
                    }
                    return reply(Ok(Value::Null));
                }
                let Some(expression) = arg(0).as_str().filter(|e| e.len() <= 131_072).map(String::from) else { return reply(Ok(failure("Missing or oversized DevTools expression."))) };
                if options.as_object().is_some_and(|o| o.keys().any(|k| k != "useContentScriptContext")) || options["useContentScriptContext"] == true {
                    return reply(Ok(failure("DevTools evaluation supports the inspected tab's main page world.")));
                }
                let source = glib::VariantDict::new(None);
                source.insert("source", expression);
                target.call_async_javascript_function(EVAL, Some(&source.end()), None, None, NO_CANCEL, move |result| {
                    reply(Ok(match result {
                        Ok(v) if v.is_string() && v.to_str().len() <= 1_048_576 => serde_json::from_str(&v.to_str()).unwrap_or_else(|_| failure("No reply from the inspected page")),
                        Ok(_) => failure("DevTools evaluation must return a JSON value no larger than 1 MB."),
                        Err(e) => failure(e.message()),
                    }))
                });
            }
            _ => reply(Err(format!("{call} isn't supported."))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::own_page;

    #[test]
    fn own_pages() {
        assert_eq!(own_page("devtools.html").as_deref(), Some("devtools.html"));
        assert_eq!(own_page(" /panel/p.htm?x=1#y ").as_deref(), Some("panel/p.htm?x=1#y"));
        for elsewhere in ["https://example.org/p.html", "//example.org/p.html", "../p.html", "a/./p.html", "a//p.html", "p.js", "%2e%2e/p.html", "", "a\\p.html"] {
            assert_eq!(own_page(elsewhere), None, "{elsewhere}");
        }
    }
}
