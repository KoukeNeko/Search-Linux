//! Chrome extensions, without Chrome. WebKitGTK reads an extension's manifest but runs
//! nothing of it, so Search is the host: extension pages are served from
//! `chrome-extension://<id>/`, the address they have in Chrome; the background page or
//! service worker runs in a web view nobody sees; content scripts run in a script world of
//! their own on the pages they match; and every chrome.* call, from `ext_api.js`, is
//! answered here. The Mac app does the same on WebKit's own extension engine, with
//! `ExtensionShims.swift` filling in what WebKit lacks.
//!
//! What Search can't do, an extension is told by a rejected call or an event that never
//! fires, never by a missing namespace: messages to a content script in a frame other than
//! the top one, and the debugger. webRequest's events come through a web process extension
//! (extensions/web_request.rs).

use super::*;
use crate::crx;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

pub mod devtools;
pub mod web_request;

pub const SCHEME: &str = "chrome-extension";
const API: &str = include_str!("ext_api.js");
/// The message handler an extension's own pages talk through, in their main world.
const PAGE_HANDLER: &str = "searchExtension";
/// chrome.runtime.sendMessage(extensionId, message[, options][, callback]) and
/// chrome.runtime.connect(extensionId[, {name}]) for a listed website.
const EXTERNAL: &str = r#"(() => {
  if (window.chrome && window.chrome.runtime) return;
  const handler = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.HANDLER;
  if (!handler) return;
  const runtime = {};
  const call = (name, args) => handler.postMessage(JSON.stringify({ call: name, args })).then((text) => {
    const said = JSON.parse(text);
    if ("error" in said) throw new Error(said.error);
    return said.ok;
  });
  const failed = (e, then) => {
    runtime.lastError = { message: e.message };
    try { then(); } finally { delete runtime.lastError; }
  };
  runtime.sendMessage = (id, message, ...rest) => {
    const callback = typeof rest[rest.length - 1] === "function" ? rest.pop() : null;
    const sent = call("external.sendMessage", [id, message === undefined ? null : message]);
    if (!callback) return sent;
    sent.then((v) => callback(v), (e) => failed(e, () => callback()));
  };
  const event = () => {
    const list = [];
    return {
      addListener: (f) => { list.push(f); },
      removeListener: (f) => { const i = list.indexOf(f); if (i >= 0) list.splice(i, 1); },
      hasListener: (f) => list.includes(f),
      emit: (...args) => list.slice().forEach((f) => { try { f(...args); } catch (e) { console.error(e); } }),
    };
  };
  const ports = new Map();
  runtime.connect = (id, info) => {
    const key = "web-" + Math.random().toString(36).slice(2) + Date.now().toString(36);
    const port = { name: (info && info.name) || "", onMessage: event(), onDisconnect: event() };
    let open = true;
    const gone = () => {
      if (!open) return;
      open = false;
      ports.delete(key);
      port.onDisconnect.emit(port);
    };
    port.postMessage = (message) => {
      if (!open) throw new Error("Attempting to use a disconnected port object");
      call("external.port", [key, "post", message === undefined ? null : message]).catch(() => {});
    };
    port.disconnect = () => {
      if (!open) return;
      open = false;
      ports.delete(key);
      call("external.port", [key, "disconnect", null]).catch(() => {});
    };
    ports.set(key, { port, gone });
    call("external.connect", [id, key, port.name]).catch((e) => failed(e, gone));
    return port;
  };
  // Search's way back in, for what the extension says on a port: only a port this page made.
  Object.defineProperty(window, "__searchPort", { value: (key, kind, message) => {
    const p = ports.get(key);
    if (!p) return;
    if (kind === "message") p.port.onMessage.emit(message, p.port);
    else p.gone();
  } });
  window.chrome = Object.assign(window.chrome || {}, { runtime });
})();"#;

/// A website's port to an extension: the extension, its tab's view, and the site it was made on.
struct WebPort {
    ext: String,
    view: glib::WeakRef<webkit::WebView>,
    origin: Option<String>,
}

thread_local! {
    static WEB_PORTS: std::cell::RefCell<std::collections::HashMap<String, WebPort>> = std::cell::RefCell::default();
    /// Ports with one end in a tab's page (its content script, or the extension's own page in a
    /// tab): the extension and that tab's view, so the other end hears when the page goes.
    static TAB_PORTS: std::cell::RefCell<std::collections::HashMap<String, (String, glib::WeakRef<webkit::WebView>)>> = std::cell::RefCell::default();
    /// An extension's fetches still under way, by "id/name", for net.abort.
    static FETCHES: std::cell::RefCell<std::collections::HashMap<String, gio::Cancellable>> = std::cell::RefCell::default();
}
const NO_RECEIVER: &str = "Could not establish connection. Receiving end does not exist.";
const WEB_STORE: &str = "https://chromewebstore.google.com/category/extensions";
/// Pages no extension may script, as in Chrome (and WebKit's web process falls over
/// when one does to the Web Store's page).
const PROTECTED: [&str; 2] = ["*://chromewebstore.google.com/*", "*://chrome.google.com/webstore/*"];

/// A script's exclude list, with the protected pages added.
fn excluded(value: &Value) -> Vec<String> {
    let mut list = strings(value);
    list.extend(PROTECTED.iter().map(|p| p.to_string()));
    list
}

/// extensions.json: what is installed, and how.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Installed {
    pub id: String,
    /// The folder of an unpacked extension, run from where it is; None for the Web Store's.
    pub path: Option<String>,
    pub enabled: bool,
    pub pinned: bool,
    /// The version its background last started at, to tell it it was installed or updated.
    pub seen: String,
    /// Optional permissions it was granted.
    pub granted: Vec<String>,
    /// The access you agreed to (`asks`), at install or at Reload's question: a manifest that
    /// asks for more is held to it until you agree again (ext_reload). None before this was kept.
    pub agreed: Option<Vec<String>>,
}

/// Kept per extension in extensions/<id>.json.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Kept {
    pub local: Map<String, Value>,
    pub sync: Map<String, Value>,
    pub scripts: Vec<Value>,
    pub user_scripts: Vec<Value>,
    pub rules: Vec<Value>,
    pub rulesets: Option<Vec<String>>,
}

#[derive(Default, Clone)]
pub struct ActionState {
    pub title: Option<String>,
    pub badge: String,
    pub badge_color: Option<String>,
    pub popup: Option<String>,
    pub icon: Option<gdk::Texture>,
    pub disabled: bool,
    pub tab: HashMap<u32, Map<String, Value>>,
}

pub struct Ext {
    pub info: Installed,
    pub dir: PathBuf,
    pub manifest: Value,
    pub messages: Value,
    pub name: String,
    pub token: String,
    pub kept: Kept,
    pub session: Map<String, Value>,
    pub session_rules: Vec<Value>,
    pub background: Option<webkit::WebView>,
    /// Its popup, options and other pages: they hear its events.
    pub pages: Vec<glib::WeakRef<webkit::WebView>>,
    pub offscreen: Option<webkit::WebView>,
    pub action: ActionState,
    pub menus: Vec<Value>,
    pub alarms: HashMap<String, (Value, glib::SourceId)>,
    pub filter: Option<webkit::UserContentFilter>,
    pub side_panel: Value,
    pub error: Option<String>,
    /// Messages for its background, held while the background is still loading.
    pub waiting: Option<Vec<Box<dyn FnOnce()>>>,
}

/// Where a call came from.
#[derive(Clone)]
pub enum Ctx {
    Content(adw::TabPage),
    Page(webkit::WebView, Option<adw::TabPage>),
    Background,
}

type Reply = Box<dyn FnOnce(Result<Value, String>)>;

fn ext_dir() -> PathBuf {
    let dir = store::dir().join("extensions");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes)).is_err() {
        bytes = store::now().to_le_bytes().repeat(2).try_into().unwrap_or_default();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The languages to look for messages in, best first.
fn languages() -> Vec<String> {
    let mut found = Vec::new();
    for name in glib::language_names() {
        let name = name.split(['.', '@']).next().unwrap_or("").to_string();
        if !name.is_empty() && name != "C" && name != "POSIX" && !found.contains(&name) {
            found.push(name.clone());
            if let Some((lang, _)) = name.split_once('_') {
                if !found.iter().any(|f| f == lang) {
                    found.push(lang.into());
                }
            }
        }
    }
    found
}

pub fn ui_language() -> String {
    languages().first().map_or("en-US".into(), |l| l.replace('_', "-"))
}

/// _locales: the messages of the first language the extension has, over its default's.
fn read_messages(dir: &Path, default: Option<&str>) -> Value {
    let mut merged = Map::new();
    let mut order: Vec<String> = default.map(String::from).into_iter().collect();
    order.extend(languages().into_iter().rev());
    for lang in order {
        let Ok(text) = std::fs::read_to_string(dir.join("_locales").join(&lang).join("messages.json")) else { continue };
        let Ok(Value::Object(messages)) = serde_json::from_str::<Value>(strip_bom(&text)) else { continue };
        for (key, value) in messages {
            merged.insert(key.to_lowercase(), value);
        }
    }
    Value::Object(merged)
}

fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// "__MSG_name__" in the manifest, put in words.
fn localize(text: &str, messages: &Value) -> String {
    let Some(key) = text.strip_prefix("__MSG_").and_then(|t| t.strip_suffix("__")) else { return text.to_string() };
    messages[key.to_lowercase()]["message"].as_str().unwrap_or(text).to_string()
}

/// A manifest read as Chrome reads it: comments allowed.
fn read_manifest(dir: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).map_err(|e| format!("manifest.json: {e}"))?;
    let text = strip_bom(&text);
    serde_json::from_str(text).or_else(|_| serde_json::from_str(&strip_comments(text))).map_err(|e| format!("manifest.json does not read: {e}"))
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if c == '/' && chars.peek() == Some(&'/') {
            for c in chars.by_ref() {
                if c == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut last = ' ';
            for c in chars.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
}

/// The pages an extension may reach: its host permissions and content scripts' matches.
pub fn host_patterns(manifest: &Value) -> Vec<String> {
    let mut found: Vec<String> = strings(&manifest["host_permissions"]);
    found.extend(strings(&manifest["permissions"]).into_iter().filter(|p| p.contains("://") || p == "<all_urls>"));
    found.sort();
    found.dedup();
    found
}

fn permissions(manifest: &Value) -> Vec<String> {
    strings(&manifest["permissions"]).into_iter().filter(|p| !p.contains("://") && p != "<all_urls>").collect()
}

/// Everything a manifest asks for that you are asked about: its permissions, the sites it
/// reaches and those its content scripts run on.
fn asks(manifest: &Value) -> Vec<String> {
    let mut all = permissions(manifest);
    all.extend(host_patterns(manifest));
    all.extend(manifest["content_scripts"].as_array().into_iter().flatten().flat_map(|s| strings(&s["matches"])));
    all.sort();
    all.dedup();
    all
}

/// A manifest held to what was agreed (`asks`): what it asks for beyond is left out.
fn held_to(manifest: &mut Value, agreed: &[String]) {
    let ok = |p: &Value| p.as_str().is_some_and(|p| agreed.iter().any(|a| a == p));
    for key in ["permissions", "host_permissions"] {
        if let Some(list) = manifest[key].as_array_mut() {
            list.retain(ok);
        }
    }
    if let Some(scripts) = manifest["content_scripts"].as_array_mut() {
        for script in scripts.iter_mut() {
            if let Some(list) = script["matches"].as_array_mut() {
                list.retain(ok);
            }
        }
        scripts.retain(|s| s["matches"].as_array().is_some_and(|m| !m.is_empty()));
    }
}

/// Chrome's namespaces held to a permission (the Mac's ExtensionShims.gates): the name under
/// chrome.*, the prefix of its calls here ("" for one ext_api.js answers alone), and the
/// permissions any one of which opens it.
const GATES: &[(&str, &str, &[&str])] = &[
    ("bookmarks", "bookmarks.", &["bookmarks"]),
    ("history", "history.", &["history"]),
    ("downloads", "downloads.", &["downloads"]),
    ("sessions", "sessions.", &["sessions"]),
    ("topSites", "topSites.", &["topSites"]),
    ("browsingData", "browsingData.", &["browsingData"]),
    ("userScripts", "userScripts.", &["userScripts"]),
    ("scripting", "scripting.", &["scripting"]),
    ("identity", "identity.", &["identity"]),
    ("notifications", "notifications.", &["notifications"]),
    ("tts", "tts.", &["tts"]),
    ("tabGroups", "tabGroups.", &["tabGroups"]),
    ("fontSettings", "fontSettings.", &["fontSettings"]),
    ("proxy", "proxy.", &["proxy"]),
    ("privacy", "privacy.", &["privacy"]),
    ("cookies", "cookies.", &["cookies"]),
    ("alarms", "alarms.", &["alarms"]),
    ("storage", "storage.", &["storage"]),
    ("contextMenus", "menus.", &["contextMenus", "menus"]),
    ("menus", "menus.", &["contextMenus", "menus"]),
    ("declarativeNetRequest", "dnr.", &["declarativeNetRequest", "declarativeNetRequestWithHostAccess"]),
    ("webNavigation", "webNavigation.", &["webNavigation"]),
    ("webRequest", "webRequest.", &["webRequest"]),
    ("offscreen", "offscreen.", &["offscreen"]),
    ("sidePanel", "sidePanel.", &["sidePanel"]),
    ("idle", "", &["idle"]),
    ("power", "", &["power"]),
    ("system.cpu", "", &["system.cpu"]),
    ("system.memory", "", &["system.memory"]),
    ("system.storage", "", &["system.storage"]),
    ("system.display", "", &["system.display"]),
    ("contentSettings", "", &["contentSettings"]),
    ("debugger", "", &["debugger"]),
    ("desktopCapture", "", &["desktopCapture"]),
    ("tabCapture", "", &["tabCapture"]),
    ("declarativeContent", "", &["declarativeContent"]),
];

/// The permissions any one of which a call needs; None for one every extension has.
fn gate(call: &str) -> Option<&'static [&'static str]> {
    match call {
        "tabs.group" | "tabs.ungroup" => Some(&["tabGroups"]),
        "management.get" | "management.getAll" => Some(&["management"]),
        _ => GATES.iter().find(|g| !g.1.is_empty() && call.starts_with(g.1)).map(|g| g.2),
    }
}

/// The chrome.* namespaces left out of an extension's places: those it names no permission for,
/// required or optional, as Chrome leaves them out (ext_api.js).
fn absent(manifest: &Value) -> Vec<&'static str> {
    let named: Vec<String> = strings(&manifest["permissions"]).into_iter().chain(strings(&manifest["optional_permissions"])).collect();
    GATES.iter().filter(|g| !g.2.iter().any(|p| named.iter().any(|n| n == p))).map(|g| g.0).collect()
}

/// Where an extension may send a tab (the Mac's mayOpen): never javascript:, which would run its
/// code in whatever page the tab shows, nor a file on this computer. Chrome refuses both. The
/// address is read as WebKit will: tabs and newlines dropped, leading spaces and controls too.
fn may_open(url: &str) -> Result<(), String> {
    let url: String = url.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let scheme = url.trim_start_matches(|c: char| c <= ' ').split_once(':').map(|(s, _)| s.to_ascii_lowercase()).unwrap_or_default();
    match scheme.as_str() {
        "javascript" | "file" => Err(format!("Cannot navigate to a {scheme}: URL.")),
        _ => Ok(()),
    }
}

/// A tab as an extension that may not see its page gets it: without its address, title and icon.
fn blank_tab(tab: &mut Value) {
    if let Some(t) = tab.as_object_mut() {
        for key in ["url", "pendingUrl", "title", "favIconUrl"] {
            t.remove(key);
        }
    }
}

/// Whether the pattern `wanted` lies within `had`, as permissions.contains reads it.
fn within(had: &str, wanted: &str) -> bool {
    had == "<all_urls>" || had == wanted || (wanted != "<all_urls>" && matches(had, &wanted.replace('*', "x")))
}

/// Whether permissions.request may ask for `wanted`: only permissions the manifest names, required
/// or optional, and sites within those it lists, as in Chrome and the Mac.
fn requestable(manifest: &Value, wanted: &Value) -> Result<(), String> {
    let optional = strings(&manifest["optional_permissions"]);
    let named: Vec<String> = permissions(manifest).into_iter().chain(optional.iter().cloned()).collect();
    let mut sites = host_patterns(manifest);
    sites.extend(strings(&manifest["optional_host_permissions"]));
    sites.extend(optional.into_iter().filter(|p| p.contains("://") || p == "<all_urls>"));
    let listed = strings(&wanted["permissions"]).iter().all(|p| named.contains(p)) && strings(&wanted["origins"]).iter().all(|o| sites.iter().any(|s| within(s, o)));
    if listed {
        Ok(())
    } else {
        Err("Only permissions specified in the manifest may be requested.".into())
    }
}

/// Chrome's least for a Manifest V3 extension's own pages (the Mac's minimumPagesPolicy).
const MINIMUM_POLICY: &str = "script-src 'self' 'wasm-unsafe-eval'; object-src 'self'";

/// The Content-Security-Policy an extension's page at `path` is served with, as Chrome holds it:
/// a sandboxed page its sandbox's; Manifest V3 the manifest's, with the minimum beside it as a
/// second policy (the Mac's holdingPagesPolicy); Manifest V2 the manifest's or Chrome's default.
fn page_policy(manifest: &Value, path: &str) -> String {
    let given = &manifest["content_security_policy"];
    if strings(&manifest["sandbox"]["pages"]).iter().any(|p| glob(p.trim_start_matches('/'), path)) {
        let default = "sandbox allow-scripts allow-forms allow-popups allow-modals; script-src 'self' 'unsafe-inline' 'unsafe-eval'; child-src 'self'";
        return given["sandbox"].as_str().unwrap_or(default).to_string();
    }
    if manifest["manifest_version"] == 3 {
        return match given["extension_pages"].as_str().map(str::trim).filter(|p| !p.is_empty()) {
            Some(policy) => format!("{policy}, {MINIMUM_POLICY}"),
            None => MINIMUM_POLICY.to_string(),
        };
    }
    given.as_str().unwrap_or("script-src 'self' blob: filesystem:; object-src 'self'").to_string()
}

thread_local! {
    /// When you last clicked or typed in each extension's pages, or used its button, menu item or
    /// shortcut: Chrome's user gesture (the Mac's Extensions.clicked and touched).
    static TOUCHED: RefCell<HashMap<String, i64>> = RefCell::default();
    /// activeTab: the tab and site each extension was last invoked on.
    static ACTIVE: RefCell<HashMap<String, (u32, String)>> = RefCell::default();
    /// The files each extension downloaded itself: the only ones downloads.open opens for it.
    static OWN_DOWNLOADS: RefCell<HashSet<(String, String)>> = RefCell::default();
}

fn touched(id: &str) {
    TOUCHED.with_borrow_mut(|t| t.insert(id.to_string(), glib::monotonic_time()));
}

/// Whether you did something in this extension in the last `seconds` (the Mac's justUsed).
fn just_used(id: &str, seconds: i64) -> bool {
    TOUCHED.with_borrow(|t| t.get(id).is_some_and(|when| glib::monotonic_time() - when < seconds * 1_000_000))
}

/// scheme://host:port of an address, "" for one with no host.
fn site_of(url: &str) -> String {
    glib::Uri::parse(url, glib::UriFlags::NONE).ok().and_then(|u| Some(format!("{}://{}:{}", u.scheme(), u.host()?, u.port()))).unwrap_or_default()
}

/// Whether activeTab gives extension `id` the page `url` in tab `tab`.
fn active_on(id: &str, tab: u32, url: &str) -> bool {
    ACTIVE.with_borrow(|a| a.get(id).is_some_and(|(t, site)| *t == tab && !site.is_empty() && *site == site_of(url)))
}

/// Clicks and keys in a web view, told as touches of the extension whose page it shows.
pub fn watch_touch(view: &webkit::WebView) {
    let watch = gtk::EventControllerLegacy::new();
    watch.set_propagation_phase(gtk::PropagationPhase::Capture);
    watch.connect_event(|watch, event| {
        let pressed = matches!(event.event_type(), gdk::EventType::ButtonPress | gdk::EventType::KeyPress | gdk::EventType::TouchBegin);
        let page = watch.widget().and_downcast::<webkit::WebView>().and_then(|v| v.uri());
        if let Some(id) = page.as_deref().filter(|_| pressed).and_then(|u| u.strip_prefix(&format!("{SCHEME}://"))).and_then(|r| r.split('/').next()) {
            touched(id);
        }
        glib::Propagation::Proceed
    });
    view.add_controller(watch);
}

/// A host as a match pattern or an address writes it, and the port it names, if any.
fn host_port(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && !p.contains(']') => (h, Some(p)),
        _ => (host, None),
    }
}

/// A pattern's host with a port in it: WebKit's allow lists compare the host alone, so such a
/// pattern never matched. None for a pattern with no port.
fn without_port(pattern: &str) -> Option<String> {
    let (scheme, rest) = pattern.split_once("://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    match host_port(host) {
        (h, Some(_)) => Some(format!("{scheme}://{h}/{path}")),
        _ => None,
    }
}

/// A Chrome match pattern as WebKit's user content takes it; None for every page. One with a
/// port is taken in without it, and the script it brings checks the port itself (`guarded`).
fn webkit_pattern(pattern: &str) -> Option<String> {
    match pattern {
        "<all_urls>" | "*://*/*" => None,
        p => Some(without_port(p).unwrap_or_else(|| p.to_string())),
    }
}

/// The allow list WebKit is given: every page stays web pages, never files of this computer,
/// as Chrome with file access off (the Mac's 1638); an empty list would be every address.
fn patterns(list: &[String]) -> Vec<String> {
    let mut all: Vec<String> = list.iter().filter_map(|p| webkit_pattern(p)).collect();
    if list.iter().any(|p| webkit_pattern(p).is_none()) {
        all.extend(["http://*/*".to_string(), "https://*/*".to_string()]);
    }
    all
}

/// A match pattern as a JavaScript regular expression over the page's address, ports and all.
fn href_regex(pattern: &str) -> Option<String> {
    let (scheme, rest) = pattern.split_once("://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = host_port(host);
    // A `*` host takes in every port.
    let port = port.filter(|p| *p != "*" && host != "*");
    let lit = |s: &str| s.split('*').map(|part| part.chars().map(|c| if c.is_ascii_alphanumeric() || c == '/' { c.to_string() } else { format!("\\{c}") }).collect::<String>()).collect::<Vec<_>>().join(".*");
    let scheme = if scheme == "*" { "https?".to_string() } else { lit(scheme) };
    let host = match host {
        "*" => "[^/]*".to_string(),
        h => h.strip_prefix("*.").map_or_else(|| lit(h), |d| format!("([^/:]*\\.)?{}", lit(d))),
    };
    let port = port.map_or_else(|| "(:\\d+)?".to_string(), |p| format!(":{}", lit(p)));
    Some(format!("^{scheme}://{host}{port}/{}$", lit(path)))
}

/// Whether `list` names a port WebKit can't check, so what it brings checks it (`guarded`).
fn ported(list: &[String]) -> bool {
    list.iter().any(|p| without_port(p).is_some()) && list.iter().all(|p| webkit_pattern(p).is_some())
}

/// A content script's stylesheet as a script, for a page `guarded` lets it on.
fn sheet_script(css: &str) -> String {
    format!("{{ const sheet = new CSSStyleSheet(); sheet.replaceSync({}); document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet]; }}", json!(css))
}

/// A script for the pages of `list`, which WebKit was given without their ports: run only where
/// the page's address, port and all, is one of them. As it was when no pattern names a port.
fn guarded(source: &str, list: &[String]) -> String {
    if !ported(list) {
        return source.to_string();
    }
    let regexes: Vec<String> = list.iter().filter_map(|p| href_regex(p)).collect();
    format!("if ({}.some((r) => new RegExp(r).test(location.href.split('#')[0]))) {{\n{source}\n}}", json!(regexes))
}

/// Whether a Chrome match pattern takes in `url`.
pub fn matches(pattern: &str, url: &str) -> bool {
    // Not file://: extensions stay off this computer's files, as Chrome with file access off.
    if pattern == "<all_urls>" {
        return url.starts_with("http://") || url.starts_with("https://") || url.starts_with("ws");
    }
    let Some((scheme, rest)) = pattern.split_once("://") else { return false };
    let Some((url_scheme, url_rest)) = url.split_once("://") else { return false };
    let scheme_ok = match scheme {
        "*" => url_scheme == "http" || url_scheme == "https",
        s => s == url_scheme,
    };
    if !scheme_ok {
        return false;
    }
    let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
    let (url_host, url_path) = url_rest.split_once('/').map_or((url_rest, ""), |(h, p)| (h, p));
    let url_host = url_host.rsplit('@').next().unwrap_or(url_host);
    let (url_host, url_port) = host_port(url_host);
    let (host, port) = host_port(host);
    let host_ok = match host {
        "*" => true,
        h if h.starts_with("*.") => url_host == &h[2..] || url_host.ends_with(&h[1..]),
        h => h == url_host,
    };
    // A port named is that port, the scheme's own when the address names none; a `*` host, any.
    let default = match url_scheme {
        "http" | "ws" => Some("80"),
        "https" | "wss" => Some("443"),
        _ => None,
    };
    let port_ok = host == "*" || port.is_none_or(|p| p == "*" || url_port.or(default) == Some(p));
    host_ok && port_ok && glob(path, url_path)
}

/// `*` for any run of characters, as match patterns and include_globs use it.
fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let mut rest = text;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            let Some(r) = rest.strip_prefix(part) else { return false };
            rest = r;
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            let Some(at) = rest.find(part) else { return false };
            rest = &rest[at + part.len()..];
        }
    }
    true
}

fn mime_of(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("html" | "htm") => "text/html",
        Some("js" | "mjs") => "text/javascript",
        Some("css") => "text/css",
        Some("json" | "map") => "application/json",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain",
        Some("xml") => "application/xml",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    }
}

/// An HTML page with Search's chrome.* in front of the page's own scripts.
fn with_api(html: &str) -> String {
    let tag = "<script src=\"/_search/api.js\"></script>";
    let lower = html.to_ascii_lowercase();
    let at = if lower.trim_start().starts_with("<!doctype") { lower.find('>').map_or(0, |i| i + 1) } else { 0 };
    format!("{}{tag}{}", &html[..at], &html[at..])
}

/// An icon from a manifest's icon map, the one nearest `size` and not smaller when there is one.
fn icon_path(icons: &Value, size: u32) -> Option<String> {
    if let Some(path) = icons.as_str() {
        return Some(path.to_string());
    }
    let mut sizes: Vec<(u32, String)> = icons.as_object()?.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string()))).collect();
    sizes.sort_by_key(|s| s.0);
    sizes.iter().find(|s| s.0 >= size).or(sizes.last()).map(|s| s.1.clone())
}

fn load_texture(dir: &Path, path: &str) -> Option<gdk::Texture> {
    let file = dir.join(path.trim_start_matches('/'));
    gdk::Texture::from_filename(file).ok()
}

/// A Chrome command key as GTK writes accelerators: "Ctrl+Shift+Y" → "<Control><Shift>y".
pub fn accelerator(key: &str) -> Option<String> {
    let mut out = String::new();
    let parts: Vec<&str> = key.split('+').map(str::trim).collect();
    let (last, mods) = parts.split_last()?;
    for m in mods {
        out.push_str(match *m {
            "Ctrl" | "Command" | "MacCtrl" => "<Control>",
            "Alt" | "Option" => "<Alt>",
            "Shift" => "<Shift>",
            "Search" => "<Super>",
            _ => return None,
        });
    }
    let name = match *last {
        "Comma" => "comma".to_string(),
        "Period" => "period".to_string(),
        "Space" => "space".to_string(),
        "Home" | "End" | "Insert" | "Delete" | "Up" | "Down" | "Left" | "Right" => last.to_string(),
        "PageUp" => "Page_Up".to_string(),
        "PageDown" => "Page_Down".to_string(),
        "MediaNextTrack" => "AudioNext".to_string(),
        "MediaPrevTrack" => "AudioPrev".to_string(),
        "MediaPlayPause" => "AudioPlay".to_string(),
        "MediaStop" => "AudioStop".to_string(),
        k if k.len() == 1 => k.to_ascii_lowercase(),
        k if k.starts_with('F') && k[1..].parse::<u8>().is_ok() => k.to_string(),
        _ => return None,
    };
    out.push_str(&name);
    Some(out)
}

// ---- declarativeNetRequest, as WebKit content blockers

/// A rule's urlFilter as a WebKit url-filter: `||` the domain and its subdomains, `|` an
/// end, `^` a separator, `*` anything. None when WebKit could not read it.
fn url_filter(filter: &str) -> Option<String> {
    if !filter.is_ascii() {
        return None;
    }
    let mut out = String::new();
    let mut rest = filter;
    if let Some(r) = rest.strip_prefix("||") {
        out.push_str("^[a-z][a-z0-9.+-]*:(//)?([^/?#]*\\.)?");
        rest = r;
    } else if let Some(r) = rest.strip_prefix('|') {
        out.push('^');
        rest = r;
    }
    let (body, end) = match rest.strip_suffix('|') {
        Some(b) => (b, true),
        None => (rest, false),
    };
    for c in body.chars() {
        match c {
            '*' => out.push_str(".*"),
            '^' => out.push_str("[^a-zA-Z0-9_.%-]"),
            '.' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '\\' | '$' | '|' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    if end {
        out.push('$');
    }
    if out.is_empty() {
        out.push_str(".*");
    }
    Some(out)
}

/// Whether WebKit's content-blocker regular expressions can read `re`: no alternation,
/// counted repeats, classes like \d, or lookarounds.
fn webkit_regex(re: &str) -> Option<String> {
    let unsupported = ["|", "{", "\\d", "\\w", "\\s", "\\b", "\\D", "\\W", "\\S", "(?"];
    (re.is_ascii() && !unsupported.iter().any(|u| re.contains(u))).then(|| re.to_string())
}

fn resource_type(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "main_frame" | "sub_frame" => "document",
        "stylesheet" => "style-sheet",
        "script" => "script",
        "image" => "image",
        "font" => "font",
        "media" => "media",
        "ping" | "csp_report" => "ping",
        "xmlhttprequest" | "websocket" | "object" | "other" | "webtransport" | "webbundle" => "raw",
        _ => return None,
    })
}

const ALL_TYPES: [&str; 13] = ["main_frame", "sub_frame", "stylesheet", "script", "image", "font", "object", "xmlhttprequest", "ping", "csp_report", "media", "websocket", "other"];

fn domains(list: &Value) -> Vec<String> {
    strings(list).into_iter().filter(|d| d.is_ascii()).map(|d| format!("*{}", d.to_lowercase())).collect()
}

/// declarativeNetRequest rules as WebKit content-blocker rules, lowest priority first, so
/// that a later allow undoes an earlier block as a higher priority does in Chrome.
pub fn content_rules(rules: &[Value]) -> Vec<Value> {
    let mut ordered: Vec<(i64, u8, Value)> = Vec::new();
    for rule in rules {
        let condition = &rule["condition"];
        let (action, rank) = match rule["action"]["type"].as_str() {
            Some("block") => (json!({"type": "block"}), 0),
            Some("upgradeScheme") => (json!({"type": "make-https"}), 1),
            Some("allow" | "allowAllRequests") => (json!({"type": "ignore-previous-rules"}), 2),
            _ => continue,
        };
        let mut filters: Vec<String> = Vec::new();
        if let Some(f) = condition["urlFilter"].as_str() {
            filters.extend(url_filter(f));
        } else if let Some(re) = condition["regexFilter"].as_str() {
            filters.extend(webkit_regex(re));
        } else {
            let request = strings(&condition["requestDomains"]);
            if request.is_empty() {
                filters.push(".*".into());
            }
            for d in request.iter().filter(|d| d.is_ascii()) {
                filters.extend(url_filter(&format!("||{d}^")));
            }
        }
        if filters.is_empty() {
            continue;
        }
        let mut trigger = Map::new();
        let kinds: Vec<String> = if let Some(list) = condition["resourceTypes"].as_array() {
            list.iter().filter_map(|k| k.as_str()).map(String::from).collect()
        } else {
            let excluded = strings(&condition["excludedResourceTypes"]);
            // Chrome's default leaves the page itself out, except for allowAllRequests.
            let mut all: Vec<String> = ALL_TYPES.iter().filter(|k| !excluded.iter().any(|e| e == *k)).map(|k| k.to_string()).collect();
            if rule["action"]["type"] != "allowAllRequests" && condition["excludedResourceTypes"].is_null() {
                all.retain(|k| k != "main_frame");
            }
            all
        };
        let mut types: Vec<&str> = kinds.iter().filter_map(|k| resource_type(k)).collect();
        types.sort();
        types.dedup();
        if types.is_empty() {
            continue;
        }
        if types.len() < 7 {
            trigger.insert("resource-type".into(), json!(types));
        }
        match condition["domainType"].as_str() {
            Some("firstParty") => drop(trigger.insert("load-type".into(), json!(["first-party"]))),
            Some("thirdParty") => drop(trigger.insert("load-type".into(), json!(["third-party"]))),
            _ => {}
        }
        let mut only = domains(&condition["initiatorDomains"]);
        only.extend(domains(&condition["domains"]));
        let mut except = domains(&condition["excludedInitiatorDomains"]);
        except.extend(domains(&condition["excludedDomains"]));
        if !only.is_empty() {
            trigger.insert("if-domain".into(), json!(only));
        } else if !except.is_empty() {
            trigger.insert("unless-domain".into(), json!(except));
        }
        if condition["isUrlFilterCaseSensitive"] == true {
            trigger.insert("url-filter-is-case-sensitive".into(), json!(true));
        }
        let priority = rule["priority"].as_i64().unwrap_or(1);
        for filter in filters {
            let mut t = trigger.clone();
            t.insert("url-filter".into(), json!(filter));
            ordered.push((priority, rank, json!({"trigger": t, "action": action.clone()})));
        }
    }
    ordered.sort_by_key(|r| (r.0, r.1));
    ordered.into_iter().map(|r| r.2).collect()
}

impl Ext {
    fn open(info: Installed) -> Result<Ext, String> {
        let dir = match &info.path {
            Some(path) => PathBuf::from(path),
            None => ext_dir().join(&info.id),
        };
        let manifest = read_manifest(&dir)?;
        let messages = read_messages(&dir, manifest["default_locale"].as_str());
        let name = localize(manifest["name"].as_str().unwrap_or(&info.id), &messages);
        let kept = {
            let file = ext_dir().join(format!("{}.json", info.id));
            std::fs::read(&file).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
        };
        let mut localized = manifest.clone();
        // What you agreed to, at most: a folder that asks for more waits for Reload's question.
        if let Some(agreed) = &info.agreed {
            held_to(&mut localized, agreed);
        }
        for key in ["name", "short_name", "description"] {
            if let Some(text) = manifest[key].as_str() {
                localized[key] = json!(localize(text, &messages));
            }
        }
        let action = action_of(&manifest).clone();
        let mut ext = Ext {
            info,
            dir,
            manifest: localized,
            messages,
            name,
            token: random_token(),
            kept,
            session: Map::new(),
            session_rules: Vec::new(),
            background: None,
            pages: Vec::new(),
            offscreen: None,
            action: ActionState::default(),
            menus: Vec::new(),
            alarms: HashMap::new(),
            filter: None,
            side_panel: manifest["side_panel"].clone(),
            error: None,
            waiting: None,
        };
        ext.action.title = action["default_title"].as_str().map(|t| localize(t, &ext.messages));
        ext.action.popup = action["default_popup"].as_str().filter(|p| !p.is_empty()).map(String::from);
        ext.action.icon = icon_path(&action["default_icon"], 32).or_else(|| icon_path(&ext.manifest["icons"], 32)).and_then(|p| load_texture(&ext.dir, &p));
        Ok(ext)
    }

    fn save(&self) {
        if let Ok(data) = serde_json::to_vec(&self.kept) {
            let file = ext_dir().join(format!("{}.json", self.info.id));
            let part = file.with_extension("part");
            if std::fs::write(&part, data).is_ok() {
                let _ = std::fs::rename(part, file);
            }
        }
    }

    fn version(&self) -> String {
        self.manifest["version"].as_str().unwrap_or("0").to_string()
    }

    fn background_page(&self) -> Option<String> {
        let bg = &self.manifest["background"];
        if let Some(page) = bg["page"].as_str() {
            return Some(page.trim_start_matches('/').to_string());
        }
        (bg["service_worker"].is_string() || bg["scripts"].is_array()).then(|| "_search/background.html".to_string())
    }

    fn generated_background(&self) -> String {
        let bg = &self.manifest["background"];
        let mut html = String::from("<!doctype html><meta charset=utf-8><script src=\"/_search/api.js\"></script>");
        if let Some(worker) = bg["service_worker"].as_str() {
            let kind = if bg["type"] == "module" { " type=module" } else { "" };
            html.push_str(&format!("<script{kind} src=\"/{}\"></script>", worker.trim_start_matches('/')));
        }
        for script in strings(&bg["scripts"]) {
            html.push_str(&format!("<script src=\"/{}\"></script>", script.trim_start_matches('/')));
        }
        html
    }

    fn options_page(&self) -> Option<String> {
        self.manifest["options_ui"]["page"].as_str().or(self.manifest["options_page"].as_str()).map(|p| format!("{SCHEME}://{}/{}", self.info.id, p.trim_start_matches('/')))
    }

    fn has(&self, permission: &str) -> bool {
        permissions(&self.manifest).iter().any(|p| p == permission) || self.info.granted.iter().any(|p| p == permission)
    }

    /// The sites it may reach: its host permissions and those granted since.
    fn sites(&self) -> Vec<String> {
        host_patterns(&self.manifest).into_iter().chain(self.info.granted.iter().filter(|g| g.contains("://") || *g == "<all_urls>").cloned()).collect()
    }

    /// Whether the sites it may reach take in `url`.
    fn reaches(&self, url: &str) -> bool {
        self.sites().iter().any(|h| matches(h, url))
    }

    /// Whether it may run code on `url`: a site it reaches or one its manifest's content scripts run on.
    fn may_script(&self, url: &str) -> bool {
        self.reaches(url) || self.manifest["content_scripts"].as_array().into_iter().flatten().flat_map(|s| strings(&s["matches"])).any(|m| matches(&m, url))
    }

    fn config(&self, kind: &str, handler: &str, token: &str) -> String {
        let config = json!({
            "id": self.info.id,
            "kind": kind,
            "handler": handler,
            "token": token,
            "manifest": self.manifest,
            "messages": self.messages,
            "language": ui_language(),
            "absent": absent(&self.manifest),
        });
        format!("const SEARCH_EXT = {config};\n")
    }

    fn api(&self, kind: &str, handler: &str, token: &str) -> String {
        // In a function, so that SEARCH_EXT is not left on the page's global object.
        format!("(function(){{{}{API}\n}})();\n", self.config(kind, handler, token))
    }

    /// The content scripts it declares, then those it registered.
    fn content_scripts(&self) -> Vec<Value> {
        let mut all: Vec<Value> = self.manifest["content_scripts"].as_array().cloned().unwrap_or_default();
        all.extend(self.kept.scripts.iter().cloned());
        all
    }

    fn read(&self, path: &str) -> Option<String> {
        let file = self.dir.join(path.trim_start_matches('/'));
        let real = file.canonicalize().ok()?;
        real.starts_with(self.dir.canonicalize().ok()?).then(|| std::fs::read_to_string(real).ok()).flatten()
    }

    /// Whether a web page at `page` may load `path` of the extension: what its manifest's
    /// web_accessible_resources lists (MV2 as paths, MV3 with the pages that may).
    fn web_accessible(&self, path: &str, page: &str) -> bool {
        self.manifest["web_accessible_resources"].as_array().into_iter().flatten().any(|entry| match entry {
            Value::String(glob_path) => glob(glob_path.trim_start_matches('/'), path),
            entry => {
                strings(&entry["resources"]).iter().any(|r| glob(r.trim_start_matches('/'), path))
                    && (strings(&entry["matches"]).iter().any(|m| matches(m, page) || matches(&format!("{}*", m.trim_end_matches('*')), page)) || strings(&entry["extension_ids"]).iter().any(|i| i == "*"))
            }
        })
    }

    fn all_rules(&self) -> Vec<Value> {
        let mut rules = Vec::new();
        let resources = self.manifest["declarative_net_request"]["rule_resources"].as_array().cloned().unwrap_or_default();
        for resource in resources {
            let id = resource["id"].as_str().unwrap_or("").to_string();
            let on = match &self.kept.rulesets {
                Some(enabled) => enabled.contains(&id),
                None => resource["enabled"] == true,
            };
            if !on {
                continue;
            }
            if let Some(Ok(Value::Array(list))) = resource["path"].as_str().and_then(|p| self.read(p)).map(|t| serde_json::from_str(&t)) {
                rules.extend(list);
            }
        }
        rules.extend(self.kept.rules.iter().cloned());
        rules.extend(self.session_rules.iter().cloned());
        rules
    }
}

fn action_of(manifest: &Value) -> &Value {
    ["action", "browser_action", "page_action"].iter().map(|k| &manifest[*k]).find(|v| v.is_object()).unwrap_or(&Value::Null)
}

/// What a page gave as JSON, put as the JS function call Search runs.
fn json_arg(value: &Value) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    dict.insert("m", value.to_string());
    dict.end()
}

impl Browser {
    // ---- Starting

    pub fn ext_start(self: &Rc<Self>) {
        // The badge on a toolbar button: small, over the icon's corner.
        let css = gtk::CssProvider::new();
        css.load_from_string(".search-badge { font-size: 8px; font-weight: 700; padding: 0 3px; min-height: 11px; border-radius: 6px; background: @accent_bg_color; color: @accent_fg_color; }");
        gtk::style_context_add_provider_for_display(&WidgetExt::display(&self.window), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let b = self.clone();
        self.context.register_uri_scheme(SCHEME, move |request| b.ext_serve(request));
        if let Some(security) = self.context.security_manager() {
            security.register_uri_scheme_as_secure(SCHEME);
            security.register_uri_scheme_as_cors_enabled(SCHEME);
        }
        let installed: Vec<Installed> = store::read("extensions.json");
        for info in installed {
            match Ext::open(info.clone()) {
                Ok(mut ext) => {
                    // Kept from before agreed was: what it asks for now is what you have.
                    ext.info.agreed.get_or_insert_with(|| asks(&ext.manifest));
                    self.exts.borrow_mut().push(ext);
                }
                Err(trouble) => eprintln!("search: extension {} does not open: {trouble}", info.id),
            }
        }
        crate::proxy::extension_restore(|id| self.exts.borrow().iter().any(|e| e.info.id == id && e.info.enabled && e.has("proxy")));
        let ids: Vec<String> = self.exts.borrow().iter().filter(|e| e.info.enabled).map(|e| e.info.id.clone()).collect();
        for id in ids {
            self.ext_run(&id);
        }
        self.ext_toolbar();
    }

    fn ext_save_list(&self) {
        let list: Vec<Installed> = self.exts.borrow().iter().map(|e| e.info.clone()).collect();
        store::write("extensions.json", &list);
    }

    fn ext<R>(&self, id: &str, read: impl FnOnce(&mut Ext) -> R) -> Option<R> {
        self.exts.borrow_mut().iter_mut().find(|e| e.info.id == id).map(read)
    }

    fn ext_enabled(&self, id: &str) -> bool {
        self.ext(id, |e| e.info.enabled).unwrap_or(false)
    }

    /// Its background starts, its rules compile, its scripts go on every tab.
    fn ext_run(self: &Rc<Self>, id: &str) {
        let Some((page, first, updated)) = self.ext(id, |e| {
            let version = e.version();
            let first = e.info.seen.is_empty();
            let updated = !first && e.info.seen != version;
            e.info.seen = version;
            (e.background_page(), first, updated)
        }) else {
            return;
        };
        if let Some(page) = page {
            let view = self.ext_view(id, "background");
            view.load_uri(&format!("{SCHEME}://{id}/{page}"));
            let (b, ext_id) = (self.clone(), id.to_string());
            let fired = Rc::new(Cell::new(false));
            view.connect_load_changed(move |_, event| {
                if event != webkit::LoadEvent::Finished || fired.replace(true) {
                    return;
                }
                if first || updated {
                    let reason = if first { json!({"reason": "install"}) } else { json!({"reason": "update"}) };
                    b.ext_emit(Some(&ext_id), "runtime.onInstalled", json!([reason]), false);
                } else {
                    b.ext_emit(Some(&ext_id), "runtime.onStartup", json!([]), false);
                }
                // What came while it loaded, now that its listeners are there.
                for job in b.ext(&ext_id, |e| e.waiting.take()).flatten().unwrap_or_default() {
                    job();
                }
            });
            // A background whose process went away starts again, as a worker would.
            view.connect_web_process_terminated(|view, reason| {
                eprintln!("search: an extension's background ended ({reason:?}): {}", view.uri().unwrap_or_default());
                view.reload();
            });
            self.ext(id, |e| {
                e.background = Some(view);
                e.waiting = Some(Vec::new());
            });
        }
        self.ext_save_list();
        self.ext_compile_rules(id);
        self.ext_commands(id);
        self.ext_refresh_tabs();
    }

    fn ext_stop(self: &Rc<Self>, id: &str) {
        crate::proxy::extension_clear(id);
        self.wr_forget(id);
        let old_filter = self.ext(id, |e| {
            e.background = None;
            e.offscreen = None;
            e.pages.clear();
            e.menus.clear();
            for (_, (_, source)) in e.alarms.drain() {
                source.remove();
            }
            e.filter.take()
        });
        if let Some(Some(filter)) = old_filter {
            for content in self.ext_contents() {
                content.remove_filter(&filter);
            }
        }
        self.ext_refresh_tabs();
    }

    /// Every tab's content manager.
    fn ext_contents(&self) -> Vec<webkit::UserContentManager> {
        self.state.borrow().values().filter_map(|t| t.view.as_ref().and_then(|v| v.user_content_manager())).collect()
    }

    /// A web view for one of an extension's own pages.
    fn ext_view(self: &Rc<Self>, id: &str, kind: &str) -> webkit::WebView {
        let content = webkit::UserContentManager::new();
        content.register_script_message_handler_with_reply(PAGE_HANDLER, None);
        let settings = webkit::Settings::builder().enable_developer_extras(true).javascript_can_access_clipboard(true).javascript_can_open_windows_automatically(true).enable_media_stream(true).enable_webrtc(true).enable_mock_capture_devices(cfg!(debug_assertions)).build();
        crate::framerate::watch(&settings);
        let view = webkit::WebView::builder().web_context(&self.context).network_session(&self.network).settings(&settings).user_content_manager(&content).build();
        // The screen shared with an extension that asks for desktopCapture or tabCapture, the
        // desktop's own picker saying what (ext_api.js); camera, microphone and the rest refused.
        let (b, ext) = (self.clone(), id.to_string());
        view.connect_permission_request(move |_, request| {
            let screen = request.downcast_ref::<webkit::UserMediaPermissionRequest>().is_some_and(webkit::functions::user_media_permission_is_for_display_device);
            if screen && b.ext(&ext, |e| e.has("desktopCapture") || e.has("tabCapture")).unwrap_or(false) {
                request.allow();
            } else {
                request.deny();
            }
            true
        });
        // Said at the window's foot as a site's is, with Stop (permissions.rs).
        let b = Rc::downgrade(self);
        view.connect_notify_local(Some("display-capture-state"), move |_, _| {
            if let Some(b) = b.upgrade() {
                b.show_sharing();
            }
        });
        let hosts = self.ext(id, |e| host_patterns(&e.manifest)).unwrap_or_default();
        let allow: Vec<String> = hosts.iter().map(|h| if h == "<all_urls>" { "*://*/*".into() } else { h.clone() }).collect();
        view.set_cors_allowlist(&allow.iter().map(String::as_str).collect::<Vec<_>>());
        let (b, w) = (self.clone(), view.downgrade());
        let background = kind == "background";
        content.connect_script_message_with_reply_received(Some(PAGE_HANDLER), move |_, value, reply| {
            let Some(view) = w.upgrade() else { return false };
            let ctx = if background { Ctx::Background } else { Ctx::Page(view, None) };
            b.ext_message(None, ctx, value, reply);
            true
        });
        if !background {
            self.ext(id, |e| e.pages.push(view.downgrade()));
            watch_touch(&view);
        }
        // A page's window.open, as in Chrome: a tab.
        let b = self.clone();
        view.connect_create(move |_, action| {
            if let Some(url) = action.request().and_then(|r| r.uri()).filter(|u| may_open(u).is_ok()) {
                b.open(&url);
            }
            None
        });
        view
    }

    // ---- chrome-extension://

    fn ext_serve(self: &Rc<Self>, request: &webkit::URISchemeRequest) {
        let fail = |request: &webkit::URISchemeRequest, why: &str| request.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, why));
        let uri = request.uri().unwrap_or_default().to_string();
        let rest = uri.strip_prefix(&format!("{SCHEME}://")).unwrap_or("");
        let (id, path) = rest.split_once('/').map_or((rest, ""), |(i, p)| (i, p));
        let path = path.split(['?', '#']).next().unwrap_or("");
        let path = glib::Uri::unescape_string(path, None::<&str>).map(String::from).unwrap_or_else(|| path.to_string());
        // Who asks is the page of the web view asking: WebKit sends no Referer from a
        // chrome-extension:// page, and a web page's can't be trusted to say.
        let asker = request.web_view();
        let page = asker.as_ref().and_then(|v| v.uri()).map(String::from).unwrap_or_default();
        let own = page.starts_with(&format!("{SCHEME}://{id}/"));
        let found = self.ext(id, |e| {
            if !e.info.enabled {
                return Err("This extension is turned off".to_string());
            }
            if path == "_search/api.js" {
                // Only to the extension's own pages: another page that got it would hold the token.
                if !own {
                    return Err("Not available".into());
                }
                // A devtools page and its panels' frames get chrome.devtools for the tab they inspect.
                if let Some(inspecting) = asker.as_ref().and_then(devtools::inspecting) {
                    return Ok((format!("(function(){{{}SEARCH_EXT.devtools = {inspecting};\n{API}\n}})();\n", e.config("devtools", PAGE_HANDLER, &e.token)).into_bytes(), "text/javascript", None));
                }
                let kind = if asker.is_some() && asker == e.background { "background" } else { "page" };
                return Ok((e.api(kind, PAGE_HANDLER, &e.token).into_bytes(), "text/javascript", None));
            }
            if path == "_search/background.html" {
                let worker = &e.manifest["background"];
                // shortcut: a classic worker that calls importScripts gets eval too, which ext_api.js's
                // importScripts runs its files with, a page having none; until that loads them otherwise.
                let imports = worker["type"] != "module" && worker["service_worker"].as_str().and_then(|w| e.read(w)).is_some_and(|t| t.contains("importScripts"));
                let policy = if imports { MINIMUM_POLICY.replacen("'self'", "'self' 'unsafe-eval'", 1) } else { page_policy(&e.manifest, &path) };
                return Ok((e.generated_background().into_bytes(), "text/html", Some(policy)));
            }
            if !own && !e.web_accessible(&path, &page) {
                return Err("Not a web accessible resource".into());
            }
            let file = e.dir.join(if path.is_empty() { "index.html" } else { &path });
            let real = file.canonicalize().map_err(|_| format!("{path} is not in this extension"))?;
            if !real.starts_with(e.dir.canonicalize().map_err(|e| e.to_string())?) {
                return Err("Outside the extension".into());
            }
            let mime = mime_of(&real);
            let data = std::fs::read(&real).map_err(|e| e.to_string())?;
            if mime == "text/html" {
                let policy = page_policy(&e.manifest, if path.is_empty() { "index.html" } else { &path });
                return Ok((with_api(&String::from_utf8_lossy(&data)).into_bytes(), mime, Some(policy)));
            }
            Ok((data, mime, None))
        });
        match found {
            Some(Ok((data, mime, policy))) => {
                let len = data.len() as i64;
                let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
                let response = webkit::URISchemeResponse::new(&stream, len);
                response.set_content_type(mime);
                response.set_status(200, Some("OK"));
                let headers = soup::MessageHeaders::new(soup::MessageHeadersType::Response);
                headers.append("Access-Control-Allow-Origin", "*");
                headers.append("Cache-Control", "no-cache");
                if let Some(policy) = policy {
                    headers.append("Content-Security-Policy", &policy);
                }
                response.set_http_headers(headers);
                request.finish_with_response(&response);
            }
            Some(Err(why)) => fail(request, &why),
            None => fail(request, "No such extension"),
        }
    }

    // ---- Tabs: content scripts, styles, rules

    /// What an extension puts on a tab's pages: a handler for its content scripts' calls,
    /// the scripts, and its rules. Called for each new tab and when extensions change.
    pub fn ext_attach(self: &Rc<Self>, content: &webkit::UserContentManager, page: &adw::TabPage, private: bool) {
        // A page that turns out to be an extension's own (its options in a tab) talks too.
        if self.ext_wired.borrow_mut().entry(content.clone()).or_default().insert(PAGE_HANDLER.into()) {
            content.register_script_message_handler_with_reply(PAGE_HANDLER, None);
            let (b, p) = (self.clone(), page.clone());
            content.connect_script_message_with_reply_received(Some(PAGE_HANDLER), move |_, value, reply| {
                let Some(view) = b.view(&p) else { return false };
                b.ext_message(None, Ctx::Page(view, Some(p.clone())), value, reply);
                true
            });
        }
        if private {
            return;
        }
        // Pages an extension lists in externally_connectable get chrome.runtime.sendMessage to it;
        // no other page gets a `chrome` that would tell it this is Chrome.
        let listed: Vec<String> = self.exts.borrow().iter().filter(|e| e.info.enabled).flat_map(|e| strings(&e.manifest["externally_connectable"]["matches"])).filter(|p| webkit_pattern(p).is_some()).collect();
        if !listed.is_empty() {
            let allow = patterns(&listed);
            let allow: Vec<&str> = allow.iter().map(String::as_str).collect();
            content.add_script(&webkit::UserScript::new(&guarded(&EXTERNAL.replace("HANDLER", PAGE_HANDLER), &listed), webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, &allow, &[]));
        }
        let exts: Vec<(String, Vec<Value>, String, Vec<Value>, Option<webkit::UserContentFilter>)> = self
            .exts
            .borrow()
            .iter()
            .filter(|e| e.info.enabled)
            .map(|e| (e.info.id.clone(), e.content_scripts(), e.api("content", &format!("ext{}", e.info.id), ""), e.kept.user_scripts.clone(), e.filter.clone()))
            .collect();
        for (id, scripts, api, user_scripts, filter) in exts {
            let world = format!("ext-{id}");
            let handler = format!("ext{id}");
            if self.ext_wired.borrow_mut().entry(content.clone()).or_default().insert(handler.clone()) {
                content.register_script_message_handler_with_reply(&handler, Some(&world));
                let (b, p, ext_id) = (self.clone(), page.clone(), id.clone());
                content.connect_script_message_with_reply_received(Some(&handler), move |_, value, reply| {
                    b.ext_message(Some(&ext_id), Ctx::Content(p.clone()), value, reply);
                    true
                });
                // A user script's world has its own handler too.
                let user_handler = format!("user{id}");
                content.register_script_message_handler_with_reply(&user_handler, Some(&format!("user-{id}")));
                let (b, p, ext_id) = (self.clone(), page.clone(), id.clone());
                content.connect_script_message_with_reply_received(Some(&user_handler), move |_, value, reply| {
                    b.ext_message(Some(&ext_id), Ctx::Content(p.clone()), value, reply);
                    true
                });
            }
            if let Some(filter) = &filter {
                content.add_filter(filter);
            }
            let mut every: Vec<String> = Vec::new();
            for script in &scripts {
                let matches = strings(&script["matches"]);
                every.extend(matches.iter().cloned());
            }
            if !scripts.is_empty() {
                let allow = patterns(&every);
                let allow: Vec<&str> = allow.iter().map(String::as_str).collect();
                content.add_script(&webkit::UserScript::for_world(&guarded(&api, &every), webkit::UserContentInjectedFrames::AllFrames, webkit::UserScriptInjectionTime::Start, &world, &allow, &PROTECTED));
            }
            for script in &scripts {
                let ext_id = id.clone();
                let matches = strings(&script["matches"]);
                let allow = patterns(&matches);
                let block = excluded(&script["exclude_matches"]);
                let frames = if script["all_frames"] == true { webkit::UserContentInjectedFrames::AllFrames } else { webkit::UserContentInjectedFrames::TopFrame };
                let allow: Vec<&str> = allow.iter().map(String::as_str).collect();
                let block: Vec<&str> = block.iter().map(String::as_str).collect();
                // Its stylesheet, for a port alone, put on by the same check (WebKit's sheets for the rest, ext_styles).
                let css: String = strings(&script["css"]).iter().filter_map(|path| self.ext(&ext_id, |e| e.read(path)).flatten()).collect::<Vec<_>>().join("\n");
                if ported(&matches) && !css.is_empty() {
                    content.add_script(&webkit::UserScript::for_world(&guarded(&sheet_script(&css), &matches), frames, webkit::UserScriptInjectionTime::Start, &world, &allow, &block));
                }
                let source: String = strings(&script["js"]).iter().filter_map(|path| self.ext(&ext_id, |e| e.read(path)).flatten().map(|code| format!("{code}\n;\n"))).collect();
                if source.is_empty() {
                    continue;
                }
                let source = guarded(&source, &matches);
                let time = if script["run_at"] == "document_start" { webkit::UserScriptInjectionTime::Start } else { webkit::UserScriptInjectionTime::End };
                let user = if script["world"] == "MAIN" {
                    webkit::UserScript::new(&source, frames, time, &allow, &block)
                } else {
                    webkit::UserScript::for_world(&source, frames, time, &world, &allow, &block)
                };
                content.add_script(&user);
            }
            // userScripts: each in the user-script world, with a smaller chrome.* of its own.
            if !user_scripts.is_empty() {
                let user_api = self.ext(&id, |e| e.api("user", &format!("user{id}"), "")).unwrap_or_default();
                let user_world = format!("user-{id}");
                content.add_script(&webkit::UserScript::for_world(&user_api, webkit::UserContentInjectedFrames::AllFrames, webkit::UserScriptInjectionTime::Start, &user_world, &[], &[]));
                for script in &user_scripts {
                    let source: String = script["js"].as_array().into_iter().flatten().filter_map(|part| part["code"].as_str().map(String::from).or_else(|| part["file"].as_str().and_then(|f| self.ext(&id, |e| e.read(f)).flatten()))).collect::<Vec<_>>().join("\n;\n");
                    let source = guarded(&source, &strings(&script["matches"]));
                    let allow = patterns(&strings(&script["matches"]));
                    let block = excluded(&script["excludeMatches"]);
                    let frames = if script["allFrames"] == true { webkit::UserContentInjectedFrames::AllFrames } else { webkit::UserContentInjectedFrames::TopFrame };
                    let time = match script["runAt"].as_str() {
                        Some("document_start") => webkit::UserScriptInjectionTime::Start,
                        _ => webkit::UserScriptInjectionTime::End,
                    };
                    let allow: Vec<&str> = allow.iter().map(String::as_str).collect();
                    let block: Vec<&str> = block.iter().map(String::as_str).collect();
                    let user = if script["world"] == "MAIN" { webkit::UserScript::new(&source, frames, time, &allow, &block) } else { webkit::UserScript::for_world(&source, frames, time, &user_world, &allow, &block) };
                    content.add_script(&user);
                }
            }
        }
    }

    /// The stylesheets content scripts bring, added with the hidden elements' own; one for a port
    /// alone is put on by a script instead (ext_attach), as a sheet can't check the page's port.
    pub fn ext_styles(&self, content: &webkit::UserContentManager) {
        let sheets: Vec<(String, Vec<String>, Vec<String>, bool)> = self
            .exts
            .borrow()
            .iter()
            .filter(|e| e.info.enabled)
            .flat_map(|e| {
                e.content_scripts()
                    .into_iter()
                    .filter(|script| !ported(&strings(&script["matches"])))
                    .filter_map(|script| {
                        let css: String = strings(&script["css"]).iter().filter_map(|path| e.read(path)).collect::<Vec<_>>().join("\n");
                        (!css.is_empty()).then(|| (css, patterns(&strings(&script["matches"])), excluded(&script["exclude_matches"]), script["all_frames"] == true))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        for (css, allow, block, all_frames) in sheets {
            let allow: Vec<&str> = allow.iter().map(String::as_str).collect();
            let block: Vec<&str> = block.iter().map(String::as_str).collect();
            let frames = if all_frames { webkit::UserContentInjectedFrames::AllFrames } else { webkit::UserContentInjectedFrames::TopFrame };
            content.add_style_sheet(&webkit::UserStyleSheet::new(&css, frames, webkit::UserStyleLevel::Author, &allow, &block));
        }
    }

    /// The scripts and styles of every tab again, after an extension came, went or changed them.
    pub fn ext_refresh_tabs(self: &Rc<Self>) {
        let tabs: Vec<(adw::TabPage, webkit::WebView, bool)> = self.state.borrow().iter().filter_map(|(p, t)| t.view.clone().map(|v| (p.clone(), v, t.private))).collect();
        for (page, view, private) in tabs {
            let Some(content) = view.user_content_manager() else { continue };
            content.remove_all_scripts();
            for e in self.exts.borrow().iter() {
                if let Some(filter) = &e.filter {
                    content.remove_filter(filter);
                }
            }
            self.ext_attach(&content, &page, private);
            self.add_logins(&content, private);
            self.style(&content);
        }
        self.ext_toolbar();
    }

    pub fn ext_forget(&self, content: &webkit::UserContentManager) {
        self.ext_wired.borrow_mut().remove(content);
    }

    fn ext_compile_rules(self: &Rc<Self>, id: &str) {
        let Some(rules) = self.ext(id, |e| e.has("declarativeNetRequest") || e.has("declarativeNetRequestWithHostAccess")).filter(|on| *on).and_then(|_| self.ext(id, |e| content_rules(&e.all_rules()))) else { return };
        let old = self.ext(id, |e| e.filter.take()).flatten();
        if let Some(old) = &old {
            for content in self.ext_contents() {
                content.remove_filter(old);
            }
        }
        if rules.is_empty() {
            return;
        }
        let text = Value::Array(rules).to_string();
        let mut hasher = std::hash::DefaultHasher::new();
        text.hash(&mut hasher);
        let filter_id = format!("ext-{id}-{:x}", hasher.finish());
        // Earlier versions of its rules are of no more use.
        // shortcut: read from WebKit's file names (ContentRuleList-<id>), as webkit6 has no fetch_identifiers.
        let prefix = format!("ContentRuleList-ext-{id}-");
        let stale = std::fs::read_dir(store::dir().join("filters")).into_iter().flatten().flatten().filter_map(|f| f.file_name().into_string().ok()).filter(|n| n.starts_with(&prefix));
        for old in stale.filter_map(|n| n.strip_prefix("ContentRuleList-").map(String::from)).filter(|n| *n != filter_id) {
            self.filters.remove(&old, NO_CANCEL, |_| {});
        }
        // Compiled once: the same rules are loaded as they were built.
        let (b, ext_id) = (self.clone(), id.to_string());
        self.filters.load(&filter_id.clone(), NO_CANCEL, move |found| match found {
            Ok(filter) => b.ext_use_filter(&ext_id, filter),
            Err(_) => {
                let b2 = b.clone();
                b.filters.save(&filter_id, &glib::Bytes::from_owned(text.into_bytes()), NO_CANCEL, move |made| match made {
                    Ok(filter) => b2.ext_use_filter(&ext_id, filter),
                    Err(trouble) => {
                        eprintln!("search: {ext_id}'s rules do not compile: {trouble}");
                        b2.ext(&ext_id, |e| e.error = Some(format!("Its blocking rules could not be used: {trouble}")));
                    }
                });
            }
        });
    }

    fn ext_use_filter(&self, id: &str, filter: webkit::UserContentFilter) {
        self.ext(id, |e| e.filter = Some(filter.clone()));
        let private: HashSet<webkit::UserContentManager> = self.state.borrow().values().filter(|t| t.private).filter_map(|t| t.view.as_ref().and_then(|v| v.user_content_manager())).collect();
        for content in self.ext_contents().into_iter().filter(|c| !private.contains(c)) {
            content.add_filter(&filter);
        }
    }

    fn ext_commands(self: &Rc<Self>, id: &str) {
        let Some((commands, app)) = self.ext(id, |e| e.manifest["commands"].as_object().cloned()).flatten().zip(self.window.application()) else { return };
        for (name, command) in commands {
            let key = &command["suggested_key"];
            let Some(accel) = key["linux"].as_str().or(key["default"].as_str()).and_then(accelerator) else { continue };
            if app.actions_for_accel(&accel).is_empty() {
                app.set_accels_for_action(&format!("win.ext-command(\"{id}/{name}\")"), &[&accel]);
            }
        }
    }

    pub fn ext_command(self: &Rc<Self>, target: &str) {
        let Some((id, name)) = target.split_once('/') else { return };
        if name == "_execute_action" || name == "_execute_browser_action" || name == "_execute_page_action" {
            return self.ext_click(id, None);
        }
        self.ext_invoked(id);
        let tab = self.current().and_then(|p| self.ext_tab(id, &p));
        self.ext_emit(Some(id), "commands.onCommand", json!([name, tab]), false);
    }

    /// You used extension `id`, its button, a menu item of its or its shortcut: a user gesture,
    /// and with activeTab, the tab in front while it stays on its site, as in Chrome.
    fn ext_invoked(&self, id: &str) {
        touched(id);
        let front = self.current().and_then(|p| self.tab(&p, |t| (!t.private).then(|| (t.id, t.url.clone())))).flatten();
        if let Some((tab, url)) = front.filter(|_| self.ext(id, |e| e.has("activeTab")) == Some(true)) {
            ACTIVE.with_borrow_mut(|a| a.insert(id.to_string(), (tab, site_of(&url))));
        }
    }

    /// A tab as extension `id` may have it: none of a private tab, and its address, title and
    /// icon only with "tabs", a host permission for its site, or activeTab on it, as in Chrome.
    fn ext_tab(&self, id: &str, page: &adw::TabPage) -> Option<Value> {
        if self.tab(page, |t| t.private) != Some(false) {
            return None;
        }
        let mut tab = self.tab_info(page);
        let (number, url) = (tab["id"].as_u64().unwrap_or(0) as u32, tab["url"].as_str().unwrap_or("").to_string());
        if !(self.ext(id, |e| e.has("tabs") || e.reaches(&url)).unwrap_or(false) || active_on(id, number, &url)) {
            blank_tab(&mut tab);
        }
        Some(tab)
    }

    // ---- Messages

    fn ext_message(self: &Rc<Self>, from: Option<&str>, ctx: Ctx, value: &javascriptcore::Value, reply: &webkit::ScriptMessageReply) {
        let Some(js) = value.context() else { return };
        let reply = reply.clone();
        let answer: Reply = Box::new(move |result| {
            let text = match result {
                Ok(value) => json!({ "ok": value }),
                Err(error) => json!({ "error": error }),
            }
            .to_string();
            reply.return_value(&javascriptcore::Value::new_string(&js, Some(&text)));
        });
        let Ok(said) = serde_json::from_str::<Value>(&value.to_str()) else { return answer(Err("unreadable call".into())) };
        if let (None, Ctx::Page(view, Some(page))) = (from, &ctx) {
            match said["call"].as_str().unwrap_or("") {
                "external.sendMessage" => return self.ext_external(view, page, &said["args"], answer),
                "external.connect" => return self.ext_external_connect(view, page, &said["args"], answer),
                "external.port" => return self.ext_external_port(view, &said["args"], answer),
                _ => {}
            }
        }
        // An extension's own page says who it is by its token; a content script by its world.
        let id = match from {
            Some(id) => Some(id.to_string()),
            None => {
                let token = said["token"].as_str().unwrap_or("");
                self.exts.borrow().iter().find(|e| !token.is_empty() && e.token == token).map(|e| e.info.id.clone())
            }
        };
        let Some(id) = id.filter(|id| self.ext_enabled(id)) else { return answer(Err("This extension is not running".into())) };
        let call = said["call"].as_str().unwrap_or("").to_string();
        let args = said["args"].as_array().cloned().unwrap_or_default();
        self.ext_call(&id, ctx, &call, args, answer);
    }

    /// A website's chrome.runtime.sendMessage(extensionId, message) (the Mac's ExtensionExternal):
    /// heard by the extension's runtime.onMessageExternal only if its externally_connectable lists
    /// the tab's address, which Search reads from the tab itself; anything else fails as in Chrome.
    fn ext_external(self: &Rc<Self>, view: &webkit::WebView, page: &adw::TabPage, args: &Value, answer: Reply) {
        let id = args[0].as_str().unwrap_or("").to_string();
        let Some(sender) = self.ext_listing(&id, view, page) else { return answer(Err(NO_RECEIVER.into())) };
        let message = json!({"event": "runtime.onMessage", "args": [args[1].clone(), sender], "as": "runtime.onMessageExternal"});
        self.ext_ask(self.ext_places(&id, false), message, move |reply| answer(Ok(reply.unwrap_or(Value::Null))));
    }

    /// The sender a website is to the extension, when the extension lists the tab's address.
    fn ext_listing(&self, id: &str, view: &webkit::WebView, page: &adw::TabPage) -> Option<Value> {
        let url = view.uri().map(|u| u.to_string()).unwrap_or_default();
        let listed = self.ext(id, |e| e.info.enabled && strings(&e.manifest["externally_connectable"]["matches"]).iter().any(|m| matches(m, &url))).unwrap_or(false);
        if !listed || !(url.starts_with("https://") || url.starts_with("http://")) {
            return None;
        }
        let mut sender = self.sender(id, &Ctx::Content(page.clone()));
        sender.as_object_mut().map(|s| s.remove("id"));
        Some(sender)
    }

    /// A website's chrome.runtime.connect(extensionId): a port the extension hears by
    /// runtime.onConnectExternal, kept while the tab stays on the site that made it.
    fn ext_external_connect(self: &Rc<Self>, view: &webkit::WebView, page: &adw::TabPage, args: &Value, answer: Reply) {
        let (id, port, name) = (args[0].as_str().unwrap_or("").to_string(), args[1].as_str().unwrap_or("").to_string(), args[2].clone());
        let Some(sender) = self.ext_listing(&id, view, page).filter(|_| port.starts_with("web-")) else { return answer(Err(NO_RECEIVER.into())) };
        let origin = view.uri().and_then(|u| crate::secrets::origin(&u));
        WEB_PORTS.with(|p| p.borrow_mut().insert(port.clone(), WebPort { ext: id.clone(), view: view.downgrade(), origin }));
        let message = json!({"event": "runtime.onConnect", "args": [port, name, sender], "as": "runtime.onConnectExternal"});
        self.ext_ask(self.ext_places(&id, false), message, move |heard| match heard {
            Some(_) => answer(Ok(Value::Null)),
            None => {
                WEB_PORTS.with(|p| p.borrow_mut().remove(&port));
                answer(Err(NO_RECEIVER.into()))
            }
        });
    }

    /// What a website says on its port, or its port closed, for the extension.
    fn ext_external_port(self: &Rc<Self>, view: &webkit::WebView, args: &Value, answer: Reply) {
        let port = args[0].as_str().unwrap_or("").to_string();
        let Some(id) = WEB_PORTS.with(|p| p.borrow().get(&port).filter(|w| w.view.upgrade().as_ref() == Some(view)).map(|w| w.ext.clone())) else {
            return answer(Err("Attempting to use a disconnected port object".into()));
        };
        let event = if args[1] == "post" { "port.message" } else { "port.disconnect" };
        if event == "port.disconnect" {
            WEB_PORTS.with(|p| p.borrow_mut().remove(&port));
        }
        self.ext_ask(self.ext_places(&id, false), json!({"event": event, "args": [port, args[2].clone()]}), |_| {});
        answer(Ok(Value::Null));
    }

    /// An extension's post on a website's port, into the page that made it; the port is closed for
    /// the extension when that page has gone, or the tab has left its site. False: not a website's port.
    fn ext_web_port(self: &Rc<Self>, id: &str, port: &str, call: &str, message: &Value) -> bool {
        let Some((view, origin)) = WEB_PORTS.with(|p| p.borrow().get(port).filter(|w| w.ext == id).map(|w| (w.view.upgrade(), w.origin.clone()))) else { return false };
        let live = view.filter(|v| v.uri().and_then(|u| crate::secrets::origin(&u)) == origin);
        if let Some(view) = &live {
            let kind = if call == "port.post" { "message" } else { "disconnect" };
            view.evaluate_javascript(&format!("window.__searchPort && window.__searchPort({}, {}, {})", json!(port), json!(kind), message), None, None, NO_CANCEL, |_| {});
        }
        if call == "port.disconnect" || live.is_none() {
            WEB_PORTS.with(|p| p.borrow_mut().remove(port));
        }
        if live.is_none() {
            self.ext_emit(Some(id), "port.disconnect", json!([port]), true);
        }
        true
    }

    /// An extension's own fetch to a site it may reach, sent with the site's cookies, Lax and Strict
    /// alike, as Chrome sends them for a granted host (the Mac's ExtensionFetch): WebKit counts it
    /// cross-site and leaves them out, so a signed-in site answers "Log in". The answer's head is the
    /// reply, its body follows in pieces as it arrives, so a stream of server-sent events stays one.
    /// {pass: true} for anything else, and WebKit's own fetch runs. It carries the extension's
    /// Origin, as the Mac's does; with credentials "omit" (an app on this computer, which
    /// answers without CORS) no cookie goes or is kept. An abort stops the request itself.
    fn ext_fetch(self: &Rc<Self>, id: &str, ctx: &Ctx, ask: &Value, reply: Reply) {
        let pass = || json!({"pass": true});
        let allowed: Rc<Vec<String>> = Rc::new(self.ext(id, |e| host_patterns(&e.manifest).into_iter().chain(e.info.granted.iter().cloned()).collect()).unwrap_or_default());
        let reaches = {
            let allowed = allowed.clone();
            move |u: &str| (u.starts_with("https://") || u.starts_with("http://")) && allowed.iter().any(|p| matches(p, u))
        };
        let (url, name) = (ask["url"].as_str().unwrap_or(""), ask["n"].as_str().unwrap_or(""));
        let Some((view, world)) = self.view_of_ctx(id, ctx).filter(|_| reaches(url) && name.starts_with("fetch:")) else { return reply(Ok(pass())) };
        // The cookies of the page asking, a space's own where it has them.
        let (Ok(message), Some(cookies)) = (soup::Message::new(ask["method"].as_str().unwrap_or("GET"), url), view.network_session().and_then(|n| n.cookie_manager())) else { return reply(Ok(pass())) };
        let Some(headers) = message.request_headers() else { return reply(Ok(pass())) };
        for pair in ask["headers"].as_array().into_iter().flatten() {
            if let (Some(k), Some(v)) = (pair[0].as_str(), pair[1].as_str()) {
                if !k.eq_ignore_ascii_case("cookie") && !k.eq_ignore_ascii_case("host") {
                    headers.append(k, v);
                }
            }
        }
        if let Some(agent) = WebViewExt::settings(&view).and_then(|s| s.user_agent()) {
            headers.replace("User-Agent", &agent);
        }
        headers.replace("Origin", &format!("{SCHEME}://{id}"));
        if let Some(body) = ask["body"].as_str() {
            message.set_request_body_from_bytes(None, Some(&glib::Bytes::from_owned(glib::base64_decode(body))));
        }
        // Every hop of a redirect must be one it may reach, or the fetch fails.
        let cancel = gio::Cancellable::new();
        message.connect_restarted(glib::clone!(#[strong] cancel, move |m| {
            if !m.uri().is_some_and(|u| reaches(&u.to_string())) {
                cancel.cancel();
            }
        }));
        let (b, name, omit) = (self.clone(), name.to_string(), ask["omit"] == true);
        let key = format!("{id}/{name}");
        FETCHES.with(|f| f.borrow_mut().insert(key.clone(), cancel.clone()));
        cookies.clone().cookies(url, NO_CANCEL, move |found| {
            let sent: Vec<String> = found.unwrap_or_default().iter_mut().filter_map(|c| Some(format!("{}={}", c.name()?, c.value()?))).collect();
            if !sent.is_empty() && !omit {
                headers.replace("Cookie", &sent.join("; "));
            }
            let session = crate::proxy::session();
            session.clone().send_async(&message.clone(), glib::Priority::DEFAULT, Some(&cancel.clone()), move |result| {
                let _session = session;
                let stream = match result {
                    Ok(stream) => stream,
                    Err(e) => {
                        FETCHES.with(|f| f.borrow_mut().remove(&key));
                        return reply(Err(e.message().to_string()));
                    }
                };
                let mut head = vec![];
                if let Some(answer) = message.response_headers() {
                    answer.foreach(|k, v| {
                        head.push(json!([k, v]));
                        if k.eq_ignore_ascii_case("set-cookie") && !omit {
                            if let Some(cookie) = message.uri().and_then(|u| soup::Cookie::parse(v, Some(&u))) {
                                cookies.add_cookie(&cookie, NO_CANCEL, |_| {});
                            }
                        }
                    });
                }
                let url = message.uri().map(|u| u.to_string()).unwrap_or_default();
                reply(Ok(json!({"status": glib::translate::IntoGlib::into_glib(message.status()), "statusText": message.reason_phrase().unwrap_or_default().as_str(),"headers": head, "url": url})));
                b.ext_fetch_body(stream, (view, world), name, (key, cancel));
            });
        });
    }

    /// A fetch's body, a piece at a time, to the page that asked: "chunk", then "end" or "error".
    fn ext_fetch_body(self: &Rc<Self>, stream: gio::InputStream, place: (webkit::WebView, Option<String>), name: String, (key, cancel): (String, gio::Cancellable)) {
        let b = self.clone();
        stream.clone().read_bytes_async(64 << 10, glib::Priority::DEFAULT, Some(&cancel.clone()), move |read| {
            let (kind, data) = match &read {
                Ok(bytes) if !bytes.is_empty() => ("chunk", glib::base64_encode(bytes).to_string()),
                Ok(_) => ("end", String::new()),
                Err(e) => ("error", e.message().to_string()),
            };
            b.ext_ask(vec![place.clone()], json!({"event": name, "args": [kind, data]}), |_| {});
            if kind == "chunk" {
                b.ext_fetch_body(stream, place, name, (key, cancel));
            } else {
                FETCHES.with(|f| f.borrow_mut().remove(&key));
            }
        });
    }

    /// Everything of an extension's that hears its events: background and pages, and
    /// with `content`, its content scripts on every tab.
    fn ext_places(&self, id: &str, content: bool) -> Vec<(webkit::WebView, Option<String>)> {
        let mut places: Vec<(webkit::WebView, Option<String>)> = self
            .ext(id, |e| {
                e.pages.retain(|w| w.upgrade().is_some());
                // The offscreen document is one of its pages too: heard once.
                e.background.iter().chain(e.offscreen.iter()).cloned().chain(e.pages.iter().filter_map(|w| w.upgrade()).filter(|v| e.offscreen.as_ref() != Some(v))).map(|v| (v, None)).collect()
            })
            .unwrap_or_default();
        // Its pages opened in tabs.
        let prefix = format!("{SCHEME}://{id}/");
        let tabs: Vec<webkit::WebView> = self.state.borrow().values().filter_map(|t| t.view.clone()).collect();
        for view in tabs {
            if view.uri().is_some_and(|u| u.starts_with(&prefix)) {
                places.push((view.clone(), None));
            }
            if content {
                places.push((view, Some(format!("ext-{id}"))));
            }
        }
        places
    }

    /// Sends `message` to each place, and gives the first answer, or None when nobody answers.
    fn ext_ask(&self, places: Vec<(webkit::WebView, Option<String>)>, message: Value, done: impl FnOnce(Option<Value>) + 'static) {
        if places.is_empty() {
            return done(None);
        }
        let done: Rc<RefCell<Option<Box<dyn FnOnce(Option<Value>)>>>> = Rc::new(RefCell::new(Some(Box::new(done))));
        let left = Rc::new(Cell::new(places.len()));
        let argument = json_arg(&message);
        for (view, world) in places {
            let (done, left) = (done.clone(), left.clone());
            view.call_async_javascript_function(
                "return globalThis.__searchExtDeliver ? globalThis.__searchExtDeliver(m) : '{\"none\":true}';",
                Some(&argument),
                world.as_deref(),
                None,
                NO_CANCEL,
                move |result| {
                    left.set(left.get() - 1);
                    let answer = result.ok().filter(|v| v.is_string()).and_then(|v| serde_json::from_str::<Value>(&v.to_str()).ok()).unwrap_or(json!({"none": true}));
                    if answer.get("value").is_some() {
                        if let Some(done) = done.borrow_mut().take() {
                            done(Some(answer["value"].clone()));
                        }
                    } else if left.get() == 0 {
                        if let Some(done) = done.borrow_mut().take() {
                            done(None);
                        }
                    }
                },
            );
        }
    }

    /// An event to one extension, or to all that are on.
    pub fn ext_emit(&self, id: Option<&str>, event: &str, args: Value, content: bool) {
        let ids: Vec<String> = match id {
            Some(id) => vec![id.to_string()],
            None => self.exts.borrow().iter().filter(|e| e.info.enabled).map(|e| e.info.id.clone()).collect(),
        };
        let message = json!({"event": event, "args": args});
        for id in ids {
            let places = self.ext_places(&id, content);
            self.ext_ask(places, message.clone(), |_| {});
        }
    }

    /// A tab as chrome.tabs describes it.
    pub fn tab_info(&self, page: &adw::TabPage) -> Value {
        let (id, url, private, view) = self.tab(page, |t| (t.id, t.url.clone(), t.private, t.view.clone())).unwrap_or_default();
        let active = self.current().as_ref() == Some(page);
        let loading = view.as_ref().is_some_and(|v| v.is_loading());
        json!({
            "id": id,
            "index": self.tabs.page_position(page),
            "windowId": 1,
            "openerTabId": null,
            "active": active,
            "highlighted": active,
            "selected": active,
            "pinned": page.is_pinned(),
            "incognito": private,
            "url": url,
            "pendingUrl": if loading { json!(url) } else { Value::Null },
            "title": page.title().to_string(),
            "favIconUrl": Value::Null,
            "status": if view.is_none() { "unloaded" } else if loading { "loading" } else { "complete" },
            "discarded": view.is_none(),
            "autoDiscardable": true,
            "audible": view.as_ref().is_some_and(|v| v.is_playing_audio()),
            "mutedInfo": { "muted": view.as_ref().is_some_and(|v| v.is_muted()) },
            "groupId": self.group_of(page).map_or(-1, |g| crate::groups::number(&g)),
            "width": self.tabs.width(),
            "height": self.tabs.height(),
        })
    }

    /// A tab by its id, as extensions number them: never a private one, which they don't see.
    fn page_by_id(&self, id: u32) -> Option<adw::TabPage> {
        self.state.borrow().iter().find(|(_, t)| t.id == id && !t.private).map(|(p, _)| p.clone())
    }

    /// chrome.tabGroups, tabs.group and tabs.ungroup, as the Mac's ExtensionShims answer them
    /// (groups.rs): a group is the window's, every group has a tab, its colour is grey, and
    /// tabGroups.move is refused.
    fn ext_groups(self: &Rc<Self>, call: &str, args: &[Value]) -> Result<Value, String> {
        use crate::groups::{answers, chrome, number};
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
        let find = |n: &Value| {
            let found = n.as_i64().and_then(|n| self.groups.borrow().iter().find(|g| number(&g.id) == n).cloned());
            found.ok_or_else(|| format!("No group with id: {}.", n.as_i64().map_or("none".to_string(), |n| n.to_string())))
        };
        let pages = |v: &Value| match v {
            Value::Array(list) => list.iter().filter_map(|t| t.as_u64()).filter_map(|t| self.page_by_id(t as u32)).collect::<Vec<_>>(),
            v => v.as_u64().and_then(|t| self.page_by_id(t as u32)).into_iter().collect(),
        };
        match call {
            "tabGroups.query" => Ok(Value::Array(self.groups.borrow().iter().map(chrome).filter(|g| answers(g, &arg(0))).collect())),
            "tabGroups.get" => find(&arg(0)).map(|g| chrome(&g)),
            "tabGroups.update" => {
                let group = find(&arg(0))?;
                let props = arg(1);
                if let Some(title) = props["title"].as_str() {
                    self.rename_group(&group.id, title);
                }
                match props["collapsed"].as_bool() {
                    Some(folded) if folded != group.collapsed => self.toggle_group(&group.id),
                    _ => self.groups_changed(),
                }
                find(&arg(0)).map(|g| chrome(&g))
            }
            "tabGroups.move" => Err("Search can't move a tab group for an extension".into()),
            "tabs.group" => {
                let options = arg(0);
                let tabs = pages(&options["tabIds"]);
                if tabs.is_empty() {
                    return Err("No tabs to group".into());
                }
                // Pins and private tabs are never in a group in Search.
                if tabs.iter().any(|p| p.is_pinned() || self.tab(p, |t| t.private).unwrap_or(true)) {
                    return Err("Pinned and private tabs can't be grouped".into());
                }
                let target = match options["groupId"].as_i64().filter(|n| *n != -1) {
                    Some(n) => find(&json!(n))?.id,
                    // A new group, as its menu makes one, without its name to type.
                    None => self.new_group(&tabs[..1], false).ok_or("No tabs to group")?,
                };
                for page in &tabs {
                    self.join(page, &target, None);
                }
                Ok(json!(number(&target)))
            }
            "tabs.ungroup" => {
                for page in pages(&arg(0)) {
                    self.join(&page, "", None);
                }
                Ok(Value::Null)
            }
            _ => Err(format!("{call} is not available")),
        }
    }

    /// What changed in the groups since extensions were last told, told as Chrome tells it:
    /// onCreated, onUpdated for a new title or fold, onRemoved (never onMoved, as on the Mac); to those that asked for
    /// "tabGroups", by the first window, whose tabs they see.
    pub fn ext_groups_told(&self) {
        thread_local!(static TOLD: RefCell<Option<Vec<Value>>> = RefCell::default());
        if !self.first {
            return;
        }
        let now: Vec<Value> = self.groups.borrow().iter().map(crate::groups::chrome).collect();
        let Some(known) = TOLD.replace(Some(now.clone())) else { return };
        let ids: Vec<String> = self.exts.borrow().iter().filter(|e| e.info.enabled && e.has("tabGroups")).map(|e| e.info.id.clone()).collect();
        let tell = |event: &str, group: &Value| ids.iter().for_each(|id| self.ext_emit(Some(id), event, json!([group]), false));
        for group in &now {
            match known.iter().find(|k| k["id"] == group["id"]) {
                None => tell("tabGroups.onCreated", group),
                Some(was) if was != group => tell("tabGroups.onUpdated", group),
                _ => {}
            }
        }
        for was in known.iter().filter(|k| !now.iter().any(|g| g["id"] == k["id"])) {
            tell("tabGroups.onRemoved", was);
        }
    }

    /// A proxy or a site that asks for a name and password. For a proxy an extension set, that
    /// extension's webRequest.onAuthRequired answers, blocking or asyncBlocking, as in Chrome;
    /// unanswered, the page goes on without and shows the proxy's refusal. For a site, every
    /// extension that may watch requests is asked, and unanswered, you are, in Search's own box.
    /// A wrong answer is asked again at most three times, where Chrome would go on asking.
    pub fn ext_auth(self: &Rc<Self>, view: &webkit::WebView, request: &webkit::AuthenticationRequest) -> bool {
        thread_local!(static RETRIES: Cell<u32> = const { Cell::new(0) });
        let proxy = request.is_for_proxy();
        // A private tab's: no extension is told of it, as in Chrome for one not let into private tabs.
        let private = self.page_of_view(view).and_then(|p| self.tab(&p, |t| t.private)) == Some(true);
        let url = view.uri().map(|u| u.to_string()).unwrap_or_default();
        let ids: Vec<String> = if private {
            Vec::new()
        } else if proxy {
            crate::proxy::extension_owner().filter(|id| self.ext(id, |e| e.info.enabled && e.has("webRequest")).unwrap_or(false)).into_iter().collect()
        } else {
            self.exts.borrow().iter().filter(|e| e.info.enabled && e.has("webRequest") && e.reaches(&url)).map(|e| e.info.id.clone()).collect()
        };
        // A proxy of the desktop's own: WebKit asks.
        if proxy && ids.is_empty() {
            return false;
        }
        let tries = if request.is_retry() { RETRIES.get() + 1 } else { 0 };
        RETRIES.set(tries);
        if tries > 3 {
            // The proxy's refusal (407) shown, as Chrome's page after a wrong answer.
            match proxy {
                true => request.authenticate(None),
                false => self.site_sign_in(request),
            }
            return true;
        }
        let tab =self.page_of_view(view).and_then(|p| self.tab(&p, |t| t.id)).map_or(json!(-1), |t| json!(t));
        let scheme = match request.scheme() {
            webkit::AuthenticationScheme::HttpDigest => "digest",
            webkit::AuthenticationScheme::Ntlm => "ntlm",
            webkit::AuthenticationScheme::Negotiate => "negotiate",
            _ => "basic",
        };
        let details = json!({
            "requestId": format!("auth-{}", request.as_ptr() as usize),
            "url": view.uri().map(|u| u.to_string()).unwrap_or_default(),
            "method": "GET", "frameId": 0, "parentFrameId": -1, "tabId": tab, "type": "main_frame",
            "timeStamp": glib::real_time() as f64 / 1000.0,
            "isProxy": proxy, "scheme": scheme, "realm": request.realm().map(|r| r.to_string()),
            "challenger": {"host": request.host().map(|h| h.to_string()).unwrap_or_default(), "port": request.port()},
        });
        let places = ids.iter().flat_map(|id| self.ext_places(id, false)).collect();
        let (b, request) = (self.clone(), request.clone());
        self.ext_ask(places, json!({"event": "webRequest.onAuthRequired", "args": [details]}), move |answer| {
            let given = answer.as_ref().and_then(|a| Some((a["username"].as_str()?.to_string(), a["password"].as_str().unwrap_or("").to_string())));
            match given {
                Some((user, password)) => request.authenticate(Some(&webkit::Credential::new(&user, &password, webkit::CredentialPersistence::ForSession))),
                // {cancel: true} comes as null: on without a name, so the page shows the 401 or 407, as in Chrome.
                None if answer.is_some() || proxy => request.authenticate(None),
                None => b.site_sign_in(&request),
            }
        });
        true
    }
    fn page_of_view(&self, view: &webkit::WebView) -> Option<adw::TabPage> {
        self.state.borrow().iter().find(|(_, t)| t.view.as_ref() == Some(view)).map(|(p, _)| p.clone())
    }

    /// The tab a call names, or the tab in front.
    fn target_page(&self, tab: &Value) -> Result<adw::TabPage, String> {
        match tab.as_u64() {
            Some(id) => self.page_by_id(id as u32).ok_or_else(|| format!("No tab with id: {id}.")),
            None => self.current().filter(|p| self.tab(p, |t| !t.private) == Some(true)).ok_or_else(|| "No tab".to_string()),
        }
    }

    fn sender(&self, id: &str, ctx: &Ctx) -> Value {
        match ctx {
            Ctx::Content(page) => {
                let tab = self.tab_info(page);
                let url = tab["url"].clone();
                let origin = url.as_str().and_then(|u| glib::Uri::parse(u, glib::UriFlags::NONE).ok()).map(|u| match u.port() {
                    -1 => format!("{}://{}", u.scheme(), u.host().unwrap_or_default()),
                    port => format!("{}://{}:{port}", u.scheme(), u.host().unwrap_or_default()),
                }).unwrap_or_default();
                json!({"id": id, "url": url, "tab": tab, "frameId": 0, "origin": origin, "documentId": "", "documentLifecycle": "active"})
            }
            Ctx::Page(view, page) => {
                let url = view.uri().map(|u| u.to_string()).unwrap_or_default();
                let mut sender = json!({"id": id, "url": url, "origin": format!("{SCHEME}://{id}"), "frameId": 0});
                if let Some(page) = page {
                    sender["tab"] = self.tab_info(page);
                }
                sender
            }
            Ctx::Background => json!({"id": id, "url": self.ext(id, |e| e.background_page().map(|p| format!("{SCHEME}://{id}/{p}"))).flatten(), "origin": format!("{SCHEME}://{id}")}),
        }
    }

    fn view_of_ctx(&self, id: &str, ctx: &Ctx) -> Option<(webkit::WebView, Option<String>)> {
        match ctx {
            Ctx::Content(page) => self.view(page).map(|v| (v, Some(format!("ext-{id}")))),
            Ctx::Page(view, _) => Some((view.clone(), None)),
            Ctx::Background => self.ext(id, |e| e.background.clone()).flatten().map(|v| (v, None)),
        }
    }

    // ---- The calls

    fn ext_call(self: &Rc<Self>, id: &str, ctx: Ctx, call: &str, args: Vec<Value>, reply: Reply) {
        // A message for a background still loading waits for it, as Chrome starts the worker first.
        let to_background = matches!(call, "runtime.sendMessage" | "runtime.connect" | "runtime.userScriptMessage") && !matches!(ctx, Ctx::Background);
        if to_background && self.ext(id, |e| e.waiting.is_some()) == Some(true) {
            let (b, ext_id, name) = (self.clone(), id.to_string(), call.to_string());
            let job: Box<dyn FnOnce()> = Box::new(move || b.ext_call(&ext_id, ctx, &name, args, reply));
            self.ext(id, |e| e.waiting.as_mut().map(|w| w.push(job)));
            return;
        }
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Null);
        let content = matches!(ctx, Ctx::Content(_));
        // Content scripts get what Chrome gives them: messages, storage, ports.
        let allowed_in_content = ["runtime.sendMessage", "runtime.connect", "port.post", "port.disconnect", "runtime.userScriptMessage", "runtime.openOptionsPage"];
        if content && !call.starts_with("storage.") && !allowed_in_content.contains(&call) {
            return reply(Err(format!("{call} is not available to content scripts")));
        }
        // Held here to what its manifest asked for, or was granted since: ext_api.js runs beside the
        // extension's own code, so leaving the namespace out there stops only the honest.
        if let Some(needed) = gate(call).filter(|needed| !self.ext(id, |e| needed.iter().any(|p| e.has(p))).unwrap_or(false)) {
            return reply(Err(format!("The extension never asked for “{}”", needed[0])));
        }
        match call {
            // -- runtime and messaging
            "runtime.sendMessage" | "runtime.userScriptMessage" => {
                let (message, target) = if call == "runtime.userScriptMessage" { (arg(0), Value::Null) } else { (arg(1), arg(0)) };
                if target.as_str().is_some_and(|t| t != id) {
                    return reply(Err("Could not establish connection. Receiving end does not exist.".into()));
                }
                let sender = self.sender(id, &ctx);
                let own = self.view_of_ctx(id, &ctx).map(|v| v.0);
                // A message goes to the extension's other places, never back to its sender, and
                // never to content scripts: those hear tabs.sendMessage.
                let places: Vec<_> = self.ext_places(id, false).into_iter().filter(|(v, _)| Some(v) != own.as_ref()).collect();
                let event = if call == "runtime.userScriptMessage" { "runtime.onUserScriptMessage" } else { "runtime.onMessage" };
                let message = json!({"event": "runtime.onMessage", "args": [message, sender], "as": event});
                self.ext_ask(places, message, move |answer| reply(Ok(answer.unwrap_or(Value::Null))));
            }
            "runtime.connect" | "tabs.connect" => {
                let (port, name) = (arg(0), arg(1));
                let sender = self.sender(id, &ctx);
                let own = self.view_of_ctx(id, &ctx).map(|v| v.0);
                let places: Vec<_> = if call == "tabs.connect" {
                    match self.target_page(&arg(2)).ok().and_then(|p| self.view(&p)) {
                        Some(view) => vec![(view, Some(format!("ext-{id}")))],
                        None => return reply(Err("Could not establish connection. Receiving end does not exist.".into())),
                    }
                } else {
                    self.ext_places(id, false).into_iter().filter(|(v, _)| Some(v) != own.as_ref()).collect()
                };
                // The end in a tab's page, so the other hears when that page goes (ext_ports_gone).
                let in_tab = if call == "tabs.connect" {
                    places.first().map(|(v, _)| v.clone())
                } else {
                    own.filter(|_| matches!(ctx, Ctx::Content(_) | Ctx::Page(_, Some(_))))
                };
                if let (Some(view), Some(key)) = (in_tab, port.as_str()) {
                    TAB_PORTS.with_borrow_mut(|p| p.insert(key.to_string(), (id.to_string(), view.downgrade())));
                }
                let message = json!({"event": "runtime.onConnect", "args": [port, name, sender]});
                let (b, ext_id, port_id) = (self.clone(), id.to_string(), port.clone());
                self.ext_ask(places, message, move |answer| match answer {
                    Some(_) => reply(Ok(Value::Null)),
                    None => {
                        TAB_PORTS.with_borrow_mut(|p| p.remove(port_id.as_str().unwrap_or("")));
                        b.ext_emit(Some(&ext_id), "port.disconnect", json!([port_id]), true);
                        reply(Err("Could not establish connection. Receiving end does not exist.".into()))
                    }
                });
            }
            "port.post" | "port.disconnect" => {
                let port = arg(0).as_str().unwrap_or("").to_string();
                if self.ext_native_port(&port, call, &arg(1)) || self.ext_web_port(id, &port, call, &arg(1)) {
                    return reply(Ok(Value::Null));
                }
                let event = if call == "port.post" { "port.message" } else { "port.disconnect" };
                if call == "port.disconnect" {
                    TAB_PORTS.with_borrow_mut(|p| p.remove(&port));
                }
                let own = self.view_of_ctx(id, &ctx);
                let places: Vec<_> = self.ext_places(id, true).into_iter().filter(|p| Some(p) != own.as_ref()).collect();
                self.ext_ask(places, json!({"event": event, "args": [port, arg(1)]}), |_| {});
                reply(Ok(Value::Null));
            }
            "runtime.openOptionsPage" => match self.ext(id, |e| e.options_page()).flatten() {
                Some(url) => {
                    self.new_tab(&url, false);
                    reply(Ok(Value::Null))
                }
                None => reply(Err("Could not create an options page.".into())),
            },
            "runtime.reload" => {
                let (b, ext_id) = (self.clone(), id.to_string());
                glib::idle_add_local_once(move || b.ext_reload(&ext_id));
                reply(Ok(Value::Null));
            }
            "runtime.getContexts" => {
                let background = self.ext(id, |e| e.background_page().map(|p| format!("{SCHEME}://{id}/{p}"))).flatten();
                let mut contexts = Vec::new();
                if let Some(url) = background {
                    contexts.push(json!({"contextType": "BACKGROUND", "documentUrl": url, "tabId": -1, "windowId": -1, "frameId": -1, "incognito": false}));
                }
                if let Some(url) = self.ext(id, |e| e.offscreen.as_ref().and_then(|v| v.uri()).map(String::from)).flatten() {
                    contexts.push(json!({"contextType": "OFFSCREEN_DOCUMENT", "documentUrl": url, "tabId": -1, "windowId": -1, "frameId": -1, "incognito": false}));
                }
                reply(Ok(Value::Array(contexts)));
            }
            "runtime.sendNativeMessage" => self.ext_native_once(id, arg(0).as_str().unwrap_or(""), arg(1), reply),
            "runtime.connectNative" => self.ext_native_connect(id, arg(0).as_str().unwrap_or(""), arg(1).as_str().unwrap_or(""), reply),

            c if c.starts_with("devtools.") => self.devtools_call(id, &ctx, c, &args, reply),

            // -- storage
            c if c.starts_with("storage.") => self.ext_storage(id, &c["storage.".len()..], &args, reply),

            // -- tabs and windows
            "tabs.query" => {
                let info = arg(0);
                let current = self.current();
                let tabs: Vec<Value> = self
                    .pages()
                    .iter()
                    .filter(|p| info["active"].as_bool().is_none_or(|a| a == (current.as_ref() == Some(*p))))
                    .filter(|p| info["pinned"].as_bool().is_none_or(|a| a == p.is_pinned()))
                    // Matched on what it may see: an address it may not read matches no url filter.
                    .filter_map(|p| self.ext_tab(id, p))
                    .filter(|t| {
                        let urls: Vec<String> = match &info["url"] {
                            Value::String(s) => vec![s.clone()],
                            v => strings(v),
                        };
                        urls.is_empty() || urls.iter().any(|u| matches(u, t["url"].as_str().unwrap_or("")))
                    })
                    .filter(|t| info["title"].as_str().is_none_or(|title| glob(title, t["title"].as_str().unwrap_or(""))))
                    .filter(|t| info["status"].as_str().is_none_or(|s| t["status"] == s))
                    .filter(|t| info["index"].as_u64().is_none_or(|i| t["index"] == i))
                    .filter(|t| info["groupId"].as_i64().is_none_or(|g| t["groupId"] == g))
                    .collect();
                reply(Ok(Value::Array(tabs)));
            }
            "tabs.group" | "tabs.ungroup" | "tabGroups.get" | "tabGroups.query" | "tabGroups.update" | "tabGroups.move" => reply(self.ext_groups(call, &args)),
            "tabs.get" => reply(self.target_page(&arg(0)).map(|p| self.ext_tab(id, &p).unwrap_or(Value::Null))),
            "tabs.getCurrent" => reply(Ok(match &ctx {
                Ctx::Page(_, Some(page)) => self.ext_tab(id, page).unwrap_or(Value::Null),
                Ctx::Page(view, None) => self.page_of_view(view).and_then(|p| self.ext_tab(id, &p)).unwrap_or(Value::Null),
                _ => Value::Null,
            })),
            "tabs.create" | "windows.create" => {
                let props = arg(0);
                let url = match &props["url"] {
                    Value::Array(list) => list.first().and_then(|u| u.as_str()).map(String::from),
                    v => v.as_str().map(String::from),
                }
                .map(|u| self.ext_resolve(id, &u))
                .unwrap_or_default();
                if let Err(e) = may_open(&url) {
                    return reply(Err(e));
                }
                let page = if props["active"] == false || props["focused"] == false {
                    let page = self.add_page(&url, None, false, None);
                    self.save_soon();
                    page
                } else {
                    self.new_tab(&url, false)
                };
                if props["pinned"] == true {
                    self.tabs.set_page_pinned(&page, true);
                }
                let tab = self.ext_tab(id, &page).unwrap_or(Value::Null);
                reply(Ok(if call == "windows.create" { json!({"id": 1, "focused": true, "tabs": [tab], "type": "normal", "state": "normal", "incognito": false, "alwaysOnTop": false}) } else { tab }));
            }
            "tabs.update" => {
                let props = arg(1);
                match self.target_page(&arg(0)) {
                    Ok(page) => {
                        if let Some(url) = props["url"].as_str().map(|u| self.ext_resolve(id, u)) {
                            if let Err(e) = may_open(&url) {
                                return reply(Err(e));
                            }
                            self.load(&page, &url);
                        }
                        if props["active"] == true || props["highlighted"] == true {
                            self.tabs.set_selected_page(&page);
                        }
                        if let Some(pinned) = props["pinned"].as_bool() {
                            self.tabs.set_page_pinned(&page, pinned);
                        }
                        if let Some(muted) = props["muted"].as_bool() {
                            self.tab(&page, |t| t.muted = muted);
                            if let Some(view) = self.view(&page) {
                                view.set_is_muted(muted);
                            }
                        }
                        reply(Ok(self.ext_tab(id, &page).unwrap_or(Value::Null)));
                    }
                    Err(e) => reply(Err(e)),
                }
            }
            "tabs.remove" => {
                for tab in arg(0).as_array().into_iter().flatten() {
                    if let Some(page) = tab.as_u64().and_then(|t| self.page_by_id(t as u32)) {
                        self.tabs.set_page_pinned(&page, false);
                        self.close(&page);
                    }
                }
                reply(Ok(Value::Null));
            }
            "tabs.reload" => match self.target_page(&arg(0)) {
                Ok(page) => {
                    if let Some(view) = self.view(&page) {
                        if arg(1)["bypassCache"] == true {
                            view.reload_bypass_cache();
                        } else {
                            view.reload();
                        }
                    }
                    reply(Ok(Value::Null));
                }
                Err(e) => reply(Err(e)),
            },
            "tabs.duplicate" => match self.target_page(&arg(0)) {
                Ok(page) => {
                    self.duplicate(&page);
                    reply(Ok(self.current().and_then(|p| self.ext_tab(id, &p)).unwrap_or(Value::Null)));
                }
                Err(e) => reply(Err(e)),
            },
            "tabs.goBack" | "tabs.goForward" => match self.target_page(&arg(0)).map(|p| self.view(&p)) {
                Ok(Some(view)) => {
                    if call == "tabs.goBack" {
                        view.go_back();
                    } else {
                        view.go_forward();
                    }
                    reply(Ok(Value::Null));
                }
                Ok(None) => reply(Ok(Value::Null)),
                Err(e) => reply(Err(e)),
            },
            "tabs.highlight" => {
                let first = arg(0)["tabs"].as_array().and_then(|t| t.first().cloned()).or_else(|| arg(0)["tabs"].as_u64().map(|t| json!(t)));
                let shown = |p: &adw::TabPage| self.tab(p, |t| !t.private) == Some(true);
                if let Some(page) = first.and_then(|i| i.as_u64()).and_then(|i| (i < self.tabs.n_pages() as u64).then(|| self.tabs.nth_page(i as i32))).filter(shown) {
                    self.tabs.set_selected_page(&page);
                }
                reply(Ok(json!({"id": 1, "focused": true})));
            }
            "tabs.move" => {
                let index = arg(1)["index"].as_i64().unwrap_or(-1);
                for tab in arg(0).as_array().into_iter().flatten() {
                    if let Some(page) = tab.as_u64().and_then(|t| self.page_by_id(t as u32)) {
                        let to = if index < 0 { self.tabs.n_pages() - 1 } else { (index as i32).min(self.tabs.n_pages() - 1) };
                        self.tabs.reorder_page(&page, to);
                    }
                }
                reply(Ok(Value::Null));
            }
            "tabs.discard" => reply(self.target_page(&arg(0)).map(|p| self.ext_tab(id, &p).unwrap_or(Value::Null))),
            "tabs.sendMessage" => {
                let Ok(page) = self.target_page(&arg(0)) else { return reply(Err("Could not establish connection. Receiving end does not exist.".into())) };
                let Some(view) = self.view(&page) else { return reply(Err("Could not establish connection. Receiving end does not exist.".into())) };
                let sender = self.sender(id, &ctx);
                let message = json!({"event": "runtime.onMessage", "args": [arg(1), sender]});
                self.ext_ask(vec![(view, Some(format!("ext-{id}")))], message, move |answer| reply(Ok(answer.unwrap_or(Value::Null))));
            }
            "tabs.captureVisibleTab" => {
                // The tab in front, not a private one, and only with its site or activeTab on it, as in Chrome.
                let Ok(page) = self.target_page(&Value::Null) else { return reply(Err("No tab".into())) };
                let (number, url) = self.tab(&page, |t| (t.id, t.url.clone())).unwrap_or_default();
                if !(self.ext(id, |e| e.reaches(&url)).unwrap_or(false) || active_on(id, number, &url)) {
                    return reply(Err("Either the '<all_urls>' or 'activeTab' permission is required.".into()));
                }
                let Some(view) = self.view(&page) else { return reply(Err("No tab".into())) };
                view.snapshot(webkit::SnapshotRegion::Visible, webkit::SnapshotOptions::NONE, NO_CANCEL, move |picture| match picture {
                    Ok(texture) => {
                        let png = texture.save_to_png_bytes();
                        reply(Ok(json!(format!("data:image/png;base64,{}", glib::base64_encode(&png)))));
                    }
                    Err(e) => reply(Err(e.message().to_string())),
                });
            }
            "tabs.executeScript" | "tabs.insertCSS" | "tabs.removeCSS" => {
                let details = arg(1);
                let Ok(page) = self.target_page(&arg(0)) else { return reply(Err("No tab".into())) };
                let code = details["code"].as_str().map(String::from).or_else(|| details["file"].as_str().and_then(|f| self.ext(id, |e| e.read(f)).flatten())).unwrap_or_default();
                let code = match call {
                    "tabs.executeScript" => code,
                    "tabs.insertCSS" => css_code(&code, true),
                    _ => css_code(&code, false),
                };
                let world = if call == "tabs.executeScript" { Some(format!("ext-{id}")) } else { None };
                self.ext_run_code(id, &page, &code, world, move |result| reply(result.map(|v| json!([v]))));
            }
            "tabs.getZoom" => reply(self.target_page(&arg(0)).map(|p| json!(self.view(&p).map_or(1.0, |v| v.zoom_level())))),
            "tabs.setZoom" => match self.target_page(&arg(0)) {
                Ok(page) => {
                    if let (Some(view), Some(z)) = (self.view(&page), arg(1).as_f64()) {
                        view.set_zoom_level(if z <= 0.0 { 1.0 } else { z });
                    }
                    reply(Ok(Value::Null))
                }
                Err(e) => reply(Err(e)),
            },
            "windows.get" | "windows.getAll" => {
                let populate = if call == "windows.get" { arg(1)["populate"] == true } else { arg(0)["populate"] == true };
                let tabs: Value = if populate { Value::Array(self.pages().iter().filter_map(|p| self.ext_tab(id, p)).collect()) } else { Value::Null };
                let (width, height) = self.window.default_size();
                let window = json!({"id": 1, "focused": self.window.is_active(), "top": 0, "left": 0, "width": width, "height": height, "incognito": false, "type": "normal", "state": if self.window.is_maximized() { "maximized" } else { "normal" }, "alwaysOnTop": false, "tabs": tabs});
                reply(Ok(if call == "windows.get" { window } else { json!([window]) }));
            }

            // -- scripting and user scripts
            "scripting.executeScript" | "userScripts.execute" => {
                let details = arg(0);
                let Ok(page) = self.target_page(&details["target"]["tabId"]) else { return reply(Err("No tab with that id".into())) };
                let world = match details["world"].as_str() {
                    Some("MAIN") => None,
                    _ if call == "userScripts.execute" => Some(format!("user-{id}")),
                    _ => Some(format!("ext-{id}")),
                };
                let code = if let Some(func) = details["func"].as_str().or(details["function"].as_str()) {
                    let arguments = details["args"].clone();
                    format!("({func})(...{})", if arguments.is_array() { arguments.to_string() } else { "[]".into() })
                } else {
                    let files = strings(&details["files"]);
                    let mut code: Vec<String> = files.iter().filter_map(|f| self.ext(id, |e| e.read(f)).flatten()).collect();
                    code.extend(details["js"].as_array().into_iter().flatten().filter_map(|part| part["code"].as_str().map(String::from)));
                    code.join("\n;\n")
                };
                let tab_id = self.tab(&page, |t| t.id).unwrap_or(0);
                self.ext_run_code(id, &page, &code, world, move |result| reply(result.map(|v| json!([{"frameId": 0, "result": v, "documentId": tab_id.to_string()}]))));
            }
            "scripting.insertCSS" | "scripting.removeCSS" => {
                let details = arg(0);
                let Ok(page) = self.target_page(&details["target"]["tabId"]) else { return reply(Err("No tab with that id".into())) };
                let css = details["css"].as_str().map(String::from).unwrap_or_else(|| strings(&details["files"]).iter().filter_map(|f| self.ext(id, |e| e.read(f)).flatten()).collect::<Vec<_>>().join("\n"));
                let code = css_code(&css, call == "scripting.insertCSS");
                self.ext_run_code(id, &page, &code, None, move |result| reply(result.map(|_| Value::Null)));
            }
            "scripting.register" | "scripting.update" | "userScripts.register" | "userScripts.update" => {
                let user = call.starts_with("userScripts");
                let scripts: Vec<Value> = arg(0).as_array().cloned().unwrap_or_default();
                // Only on sites it may reach: a script registered can't give it more, as in Chrome.
                let hosts = self.ext(id, |e| e.sites()).unwrap_or_default();
                if let Some(beyond) = scripts.iter().flat_map(|s| strings(&s["matches"])).find(|m| !hosts.iter().any(|h| within(h, m))) {
                    return reply(Err(format!("Permission denied to register a content script for {beyond}: the extension's manifest doesn't ask for that site.")));
                }
                self.ext(id, |e| {
                    let list = if user { &mut e.kept.user_scripts } else { &mut e.kept.scripts };
                    for script in scripts {
                        // Chrome's names for a registered script, as content_scripts names them.
                        let mut s = script.clone();
                        if !user {
                            for (from, to) in [("excludeMatches", "exclude_matches"), ("allFrames", "all_frames"), ("runAt", "run_at")] {
                                if let Some(v) = s.get(from).cloned() {
                                    s[to] = v;
                                }
                            }
                        }
                        match list.iter_mut().find(|x| x["id"] == s["id"]) {
                            Some(existing) => {
                                if let (Some(old), Some(new)) = (existing.as_object_mut(), s.as_object()) {
                                    old.extend(new.clone());
                                }
                            }
                            None => list.push(s),
                        }
                    }
                    e.save();
                });
                self.ext_refresh_tabs();
                reply(Ok(Value::Null));
            }
            "scripting.unregister" | "userScripts.unregister" => {
                let ids = strings(&arg(0)["ids"]);
                let user = call.starts_with("userScripts");
                self.ext(id, |e| {
                    let list = if user { &mut e.kept.user_scripts } else { &mut e.kept.scripts };
                    list.retain(|s| !ids.is_empty() && !ids.iter().any(|i| s["id"] == *i.as_str()));
                    e.save();
                });
                self.ext_refresh_tabs();
                reply(Ok(Value::Null));
            }
            "scripting.getRegistered" | "userScripts.getScripts" => {
                let ids = strings(&arg(0)["ids"]);
                let user = call.starts_with("userScripts");
                let list = self.ext(id, |e| if user { e.kept.user_scripts.clone() } else { e.kept.scripts.clone() }).unwrap_or_default();
                reply(Ok(Value::Array(list.into_iter().filter(|s| ids.is_empty() || ids.iter().any(|i| s["id"] == *i.as_str())).collect())));
            }

            // -- declarativeNetRequest
            "dnr.update" => {
                let (kind, options) = (arg(0), arg(1));
                let remove: Vec<i64> = options["removeRuleIds"].as_array().into_iter().flatten().filter_map(|v| v.as_i64()).collect();
                let add: Vec<Value> = options["addRules"].as_array().cloned().unwrap_or_default();
                self.ext(id, |e| {
                    let list = if kind == "session" { &mut e.session_rules } else { &mut e.kept.rules };
                    list.retain(|r| !r["id"].as_i64().is_some_and(|i| remove.contains(&i) || add.iter().any(|a| a["id"].as_i64() == Some(i))));
                    list.extend(add);
                    e.save();
                });
                self.ext_compile_rules(id);
                reply(Ok(Value::Null));
            }
            "dnr.get" => {
                let kind = arg(0);
                let only: Vec<i64> = arg(1)["ruleIds"].as_array().into_iter().flatten().filter_map(|v| v.as_i64()).collect();
                let list = self.ext(id, |e| if kind == "session" { e.session_rules.clone() } else { e.kept.rules.clone() }).unwrap_or_default();
                reply(Ok(Value::Array(list.into_iter().filter(|r| only.is_empty() || r["id"].as_i64().is_some_and(|i| only.contains(&i))).collect())));
            }
            "dnr.rulesets" => {
                let options = arg(0);
                self.ext(id, |e| {
                    let mut on = e.kept.rulesets.clone().unwrap_or_else(|| e.manifest["declarative_net_request"]["rule_resources"].as_array().into_iter().flatten().filter(|r| r["enabled"] == true).filter_map(|r| r["id"].as_str().map(String::from)).collect());
                    let off = strings(&options["disableRulesetIds"]);
                    on.retain(|r| !off.contains(r));
                    for r in strings(&options["enableRulesetIds"]) {
                        if !on.contains(&r) {
                            on.push(r);
                        }
                    }
                    e.kept.rulesets = Some(on);
                    e.save();
                });
                self.ext_compile_rules(id);
                reply(Ok(Value::Null));
            }
            "dnr.enabledRulesets" => reply(Ok(json!(self.ext(id, |e| e.kept.rulesets.clone().unwrap_or_else(|| e.manifest["declarative_net_request"]["rule_resources"].as_array().into_iter().flatten().filter(|r| r["enabled"] == true).filter_map(|r| r["id"].as_str().map(String::from)).collect())).unwrap_or_default()))),

            // -- the toolbar button
            "action.set" => {
                let (what, details) = (arg(0).as_str().unwrap_or("").to_string(), arg(1));
                let tab = details["tabId"].as_u64().map(|t| t as u32);
                let value = match what.as_str() {
                    "badge" => details["text"].clone(),
                    "title" => details["title"].clone(),
                    "popup" => details["popup"].clone(),
                    "badgeColor" | "badgeTextColor" => details["color"].clone(),
                    "enabled" => details["value"].clone(),
                    _ => Value::Null,
                };
                let icon = if what == "icon" { self.ext_icon_from(id, &details) } else { None };
                self.ext(id, |e| match tab {
                    Some(tab) if what != "icon" => drop(e.action.tab.entry(tab).or_default().insert(what.clone(), value.clone())),
                    _ => match what.as_str() {
                        "badge" => e.action.badge = value.as_str().unwrap_or("").to_string(),
                        "title" => e.action.title = value.as_str().map(String::from),
                        "popup" => e.action.popup = value.as_str().filter(|p| !p.is_empty()).map(String::from),
                        "badgeColor" => e.action.badge_color = color_of(&value),
                        "enabled" => e.action.disabled = value == false,
                        "icon" => {
                            if icon.is_some() {
                                e.action.icon = icon.clone();
                            }
                        }
                        _ => {}
                    },
                });
                self.ext_toolbar();
                reply(Ok(Value::Null));
            }
            "action.get" => {
                let (what, details) = (arg(0).as_str().unwrap_or("").to_string(), arg(1));
                let tab = details["tabId"].as_u64().map(|t| t as u32);
                let value = self.ext(id, |e| {
                    let over = tab.and_then(|t| e.action.tab.get(&t)).and_then(|m| m.get(&what)).cloned();
                    over.unwrap_or_else(|| match what.as_str() {
                        "badge" => json!(e.action.badge),
                        "title" => json!(e.action.title.clone().unwrap_or_else(|| e.name.clone())),
                        "popup" => json!(e.action.popup.as_ref().map(|p| format!("{SCHEME}://{}/{}", e.info.id, p.trim_start_matches('/'))).unwrap_or_default()),
                        "badgeColor" => json!([0, 0, 0, 255]),
                        "badgeTextColor" => json!([255, 255, 255, 255]),
                        "enabled" => json!(!e.action.disabled),
                        _ => Value::Null,
                    })
                });
                reply(Ok(value.unwrap_or(Value::Null)));
            }
            "action.openPopup" => {
                self.ext_click(id, None);
                reply(Ok(Value::Null));
            }
            "action.getUserSettings" => reply(Ok(json!({"isOnToolbar": self.ext(id, |e| e.info.pinned).unwrap_or(false)}))),

            // -- context menus
            "menus.create" => {
                let item = arg(0);
                self.ext(id, |e| {
                    e.menus.retain(|m| m["id"] != item["id"]);
                    e.menus.push(item);
                });
                reply(Ok(Value::Null));
            }
            "menus.update" => {
                let (menu, props) = (arg(0), arg(1));
                let found = self.ext(id, |e| {
                    let Some(item) = e.menus.iter_mut().find(|m| m["id"] == menu) else { return false };
                    if let (Some(item), Some(props)) = (item.as_object_mut(), props.as_object()) {
                        item.extend(props.clone());
                    }
                    true
                });
                reply(if found == Some(true) { Ok(Value::Null) } else { Err(format!("Cannot find menu item with id {menu}")) });
            }
            "menus.remove" => {
                let menu = arg(0);
                self.ext(id, |e| e.menus.retain(|m| m["id"] != menu && m["parentId"] != menu));
                reply(Ok(Value::Null));
            }
            "menus.removeAll" => {
                self.ext(id, |e| e.menus.clear());
                reply(Ok(Value::Null));
            }

            // -- alarms
            "alarms.create" => {
                let (name, info) = (arg(0).as_str().unwrap_or("").to_string(), arg(1));
                let now = glib::real_time() as f64 / 1000.0;
                let delay = info["when"].as_f64().map(|w| (w - now).max(0.0)).or_else(|| info["delayInMinutes"].as_f64().map(|m| m * 60000.0)).or_else(|| info["periodInMinutes"].as_f64().map(|m| m * 60000.0)).unwrap_or(0.0);
                let period = info["periodInMinutes"].as_f64().map(|m| (m * 60000.0).max(30000.0));
                self.ext_alarm(id, &name, delay.max(0.0), period);
                reply(Ok(Value::Null));
            }
            "alarms.get" => reply(Ok(self.ext(id, |e| e.alarms.get(arg(0).as_str().unwrap_or("")).map(|a| a.0.clone())).flatten().unwrap_or(Value::Null))),
            "alarms.getAll" => reply(Ok(Value::Array(self.ext(id, |e| e.alarms.values().map(|a| a.0.clone()).collect()).unwrap_or_default()))),
            "alarms.clear" | "alarms.clearAll" => {
                let name = arg(0).as_str().unwrap_or("").to_string();
                let cleared = self.ext(id, |e| {
                    let names: Vec<String> = if call == "alarms.clearAll" { e.alarms.keys().cloned().collect() } else { vec![name.clone()] };
                    let mut any = false;
                    for n in names {
                        if let Some((_, source)) = e.alarms.remove(&n) {
                            source.remove();
                            any = true;
                        }
                    }
                    any
                });
                reply(Ok(json!(cleared.unwrap_or(false))));
            }

            // -- notifications
            "notifications.create" | "notifications.update" => {
                let options = arg(1);
                let nid = arg(0).as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(random_token);
                let title = options["title"].as_str().filter(|t| !t.is_empty()).map(String::from).unwrap_or_else(|| self.ext(id, |e| e.name.clone()).unwrap_or_default());
                let body = [options["message"].as_str().unwrap_or(""), options["contextMessage"].as_str().unwrap_or("")].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("\n");
                let notification = gio::Notification::new(&title);
                notification.set_body(Some(&body));
                notification.set_default_action_and_target_value("app.ext-notification", Some(&format!("{id}/{nid}/-1").to_variant()));
                for (i, button) in options["buttons"].as_array().into_iter().flatten().enumerate().take(2) {
                    notification.add_button_with_target_value(button["title"].as_str().unwrap_or(""), "app.ext-notification", Some(&format!("{id}/{nid}/{i}").to_variant()));
                }
                if let Some(file) = options["iconUrl"].as_str().and_then(|u| self.ext_file(id, u)) {
                    notification.set_icon(&gio::FileIcon::new(&gio::File::for_path(file)));
                }
                if let Some(app) = self.window.application() {
                    app.send_notification(Some(&format!("ext-{id}-{nid}")), &notification);
                }
                reply(Ok(if call == "notifications.update" { json!(true) } else { json!(nid) }));
            }
            "notifications.clear" => {
                if let Some(app) = self.window.application() {
                    app.withdraw_notification(&format!("ext-{id}-{}", arg(0).as_str().unwrap_or("")));
                }
                reply(Ok(json!(true)));
            }
            "notifications.getAll" => reply(Ok(json!({}))),

            // -- permissions
            "permissions.contains" => {
                let wanted = arg(0);
                let ok = self.ext(id, |e| {
                    let hosts = host_patterns(&e.manifest);
                    strings(&wanted["permissions"]).iter().all(|p| e.has(p))
                        && strings(&wanted["origins"]).iter().all(|o| hosts.iter().any(|h| h == "<all_urls>" || h == o || matches(h, &o.replace('*', "x"))) || e.info.granted.contains(o))
                });
                reply(Ok(json!(ok.unwrap_or(false))));
            }
            "permissions.getAll" => reply(Ok(self.ext(id, |e| {
                let mut perms = permissions(&e.manifest);
                perms.extend(e.info.granted.iter().filter(|g| !g.contains("://")).cloned());
                let mut origins = host_patterns(&e.manifest);
                origins.extend(e.info.granted.iter().filter(|g| g.contains("://")).cloned());
                json!({"permissions": perms, "origins": origins})
            })
            .unwrap_or(Value::Null))),
            "permissions.request" => self.ext_ask_permissions(id, arg(0), reply),
            "permissions.remove" => {
                let wanted = arg(0);
                let all: Vec<String> = strings(&wanted["permissions"]).into_iter().chain(strings(&wanted["origins"])).collect();
                self.ext(id, |e| e.info.granted.retain(|g| !all.contains(g)));
                self.ext_save_list();
                reply(Ok(json!(true)));
            }

            // -- cookies
            c if c.starts_with("cookies.") => self.ext_cookies(id, &c["cookies.".len()..], arg(0), reply),

            // -- commands
            "commands.getAll" => reply(Ok(Value::Array(
                self.ext(id, |e| e.manifest["commands"].as_object().map(|c| c.iter().map(|(name, cmd)| json!({"name": name, "description": cmd["description"].as_str().map(|d| localize(d, &e.messages)).unwrap_or_default(), "shortcut": cmd["suggested_key"]["linux"].as_str().or(cmd["suggested_key"]["default"].as_str()).unwrap_or("")})).collect()).unwrap_or_default()).unwrap_or_default(),
            ))),

            // -- downloads, history, bookmarks, sessions, top sites
            "downloads.download" => {
                let url = arg(0)["url"].as_str().unwrap_or("").to_string();
                match self.space_network().download_uri(&url) {
                    Some(download) => {
                        // Its own, for downloads.open.
                        let ext_id = id.to_string();
                        download.connect_finished(move |d| {
                            if let Some(path) = d.destination() {
                                OWN_DOWNLOADS.with_borrow_mut(|own| own.insert((ext_id.clone(), path.to_string())));
                            }
                        });
                        reply(Ok(json!(self.downloads.borrow().len() + 1)))
                    }
                    None => reply(Err("Download could not start".into())),
                }
            }
            "downloads.search" => {
                let query = arg(0);
                let list: Vec<Value> = self.downloads.borrow().iter().enumerate().map(|(i, k)| json!({"id": i + 1, "url": k.url, "finalUrl": k.url, "filename": k.path, "state": "complete", "exists": Path::new(&k.path).exists(), "startTime": k.date, "danger": "safe", "mime": "", "paused": false, "canResume": false, "error": null, "bytesReceived": 0, "totalBytes": 0, "fileSize": 0, "incognito": false})).filter(|d| query["query"].as_array().is_none_or(|q| q.iter().filter_map(|w| w.as_str()).all(|w| d["filename"].as_str().unwrap_or("").contains(w)))).take(query["limit"].as_u64().unwrap_or(1000) as usize).collect();
                reply(Ok(Value::Array(list)));
            }
            "downloads.open" | "downloads.show" => {
                let path = arg(0).as_u64().and_then(|i| self.downloads.borrow().get((i as usize).saturating_sub(1)).map(|k| k.path.clone()));
                let Some(path) = path else { return reply(Ok(Value::Null)) };
                if call == "downloads.show" {
                    self.open_file(&Path::new(&path).parent().map_or(path.clone(), |p| p.to_string_lossy().to_string()));
                    return reply(Ok(Value::Null));
                }
                // As in Chrome and the Mac: its own permission, only just after you used the
                // extension, and only a file it downloaded itself, not any of yours.
                if !self.ext(id, |e| e.has("downloads.open")).unwrap_or(false) {
                    return reply(Err("The extension never asked for “downloads.open”".into()));
                }
                if !just_used(id, 5) {
                    return reply(Err("downloads.open() may only be called in response to a user gesture.".into()));
                }
                if !OWN_DOWNLOADS.with_borrow(|own| own.contains(&(id.to_string(), path.clone()))) {
                    return reply(Err("Only a download this extension started can be opened by it".into()));
                }
                self.open_file(&path);
                reply(Ok(Value::Null));
            }
            "downloads.showDefaultFolder" => {
                let folder = glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| glib::home_dir().join("Downloads"));
                self.open_file(&folder.to_string_lossy());
                reply(Ok(Value::Null));
            }
            "downloads.erase" => reply(Ok(json!([]))),
            "history.search" => {
                let query = arg(0);
                let text = query["text"].as_str().unwrap_or("").to_lowercase();
                let since = query["startTime"].as_f64().unwrap_or(0.0) / 1000.0;
                let list: Vec<Value> = self.history.borrow().iter().filter(|v| v.last as f64 >= since).filter(|v| text.is_empty() || v.url.to_lowercase().contains(&text) || v.title.to_lowercase().contains(&text)).take(query["maxResults"].as_u64().unwrap_or(100) as usize).map(|v| json!({"id": v.url, "url": v.url, "title": v.title, "lastVisitTime": v.last as f64 * 1000.0, "visitCount": v.count, "typedCount": 0})).collect();
                reply(Ok(Value::Array(list)));
            }
            "history.getVisits" => {
                let url = arg(0)["url"].as_str().unwrap_or("").to_string();
                let list: Vec<Value> = self.history.borrow().iter().filter(|v| v.url == url).map(|v| json!({"id": v.url, "visitId": v.url, "visitTime": v.last as f64 * 1000.0, "referringVisitId": "0", "transition": "link"})).collect();
                reply(Ok(Value::Array(list)));
            }
            "history.addUrl" => {
                let url = arg(0)["url"].as_str().unwrap_or("").to_string();
                store::visit(&mut self.history.borrow_mut(), &url, "");
                self.history_changed.set(true);
                reply(Ok(Value::Null));
            }
            "history.deleteUrl" => {
                let url = arg(0)["url"].as_str().unwrap_or("").to_string();
                self.history.borrow_mut().retain(|v| v.url != url);
                self.history_changed.set(true);
                reply(Ok(Value::Null));
            }
            "history.deleteRange" | "history.deleteAll" => {
                let (from, to) = (arg(0)["startTime"].as_f64().unwrap_or(0.0) / 1000.0, arg(0)["endTime"].as_f64().unwrap_or(f64::MAX) / 1000.0);
                self.history.borrow_mut().retain(|v| call == "history.deleteRange" && !((v.last as f64) >= from && (v.last as f64) <= to));
                self.history_changed.set(true);
                reply(Ok(Value::Null));
            }
            c if c.starts_with("bookmarks.") => self.ext_bookmarks(&c["bookmarks.".len()..], &args, reply),
            "topSites.get" => {
                let mut sites: Vec<store::Visit> = self.history.borrow().clone();
                sites.sort_by(|a, b| b.count.cmp(&a.count));
                reply(Ok(Value::Array(sites.into_iter().take(10).map(|v| json!({"url": v.url, "title": v.title})).collect())));
            }
            "sessions.getRecentlyClosed" => reply(Ok(Value::Array(self.closed.borrow().iter().rev().take(25).map(|e| json!({"lastModified": store::now(), "tab": {"url": e.url, "title": e.title, "sessionId": e.url, "index": -1, "windowId": 1, "active": false, "pinned": false, "incognito": false, "highlighted": false, "selected": false, "discarded": true, "autoDiscardable": true, "groupId": -1}})).collect()))),
            "sessions.restore" => {
                let wanted = arg(0).as_str().map(String::from);
                let entry = {
                    let mut closed = self.closed.borrow_mut();
                    let at = wanted.and_then(|w| closed.iter().rposition(|e| e.url == w)).or(closed.len().checked_sub(1));
                    at.map(|i| closed.remove(i))
                };
                match entry {
                    Some(entry) => {
                        let page = self.new_tab(&entry.url, false);
                        reply(Ok(json!({"tab": self.ext_tab(id, &page)})))
                    }
                    None => reply(Err("No recently closed tab".into())),
                }
            }

            // -- a recording started with no click (ext_api.js)
            "capture.start" => self.ext_capture(id, &ctx, arg(0)["audio"] == true, reply),
            // -- offscreen documents and the side panel
            "offscreen.create" => {
                if self.ext(id, |e| e.offscreen.is_some()).unwrap_or(false) {
                    return reply(Err("Only a single offscreen document may be created.".into()));
                }
                let url = self.ext_resolve(id, arg(0)["url"].as_str().unwrap_or(""));
                // One of its own pages, as in Chrome.
                if !url.starts_with(&format!("{SCHEME}://{id}/")) {
                    return reply(Err("The offscreen document's URL must be the extension's own.".into()));
                }
                let view = self.ext_view(id, "offscreen");
                view.load_uri(&url);
                self.ext(id, |e| e.offscreen = Some(view));
                reply(Ok(Value::Null));
            }
            "offscreen.close" => {
                self.ext(id, |e| e.offscreen = None);
                reply(Ok(Value::Null));
            }
            "offscreen.has" => reply(Ok(json!(self.ext(id, |e| e.offscreen.is_some()).unwrap_or(false)))),
            "sidePanel.setOptions" => {
                let options = arg(0);
                self.ext(id, |e| {
                    if let (Some(panel), Some(new)) = (e.side_panel.as_object_mut(), options.as_object()) {
                        panel.extend(new.clone());
                    } else {
                        e.side_panel = options.clone();
                    }
                });
                reply(Ok(Value::Null));
            }
            "sidePanel.getOptions" => reply(Ok(self.ext(id, |e| e.side_panel.clone()).unwrap_or(Value::Null))),
            "sidePanel.setBehavior" => {
                let open = arg(0)["openPanelOnActionClick"].as_bool();
                self.ext(id, |e| {
                    if let Some(open) = open {
                        if !e.side_panel.is_object() {
                            e.side_panel = json!({});
                        }
                        e.side_panel["openPanelOnActionClick"] = json!(open);
                    }
                });
                reply(Ok(Value::Null));
            }
            "sidePanel.getBehavior" => reply(Ok(json!({"openPanelOnActionClick": self.ext(id, |e| e.side_panel["openPanelOnActionClick"] == true).unwrap_or(false)}))),
            "sidePanel.open" => {
                self.ext_side_panel(id, true);
                reply(Ok(Value::Null));
            }
            "sidePanel.close" => {
                self.ext_side_panel(id, false);
                reply(Ok(Value::Null));
            }

            // -- identity
            "identity.launchWebAuthFlow" => self.ext_auth_flow(id, arg(0), reply),
            "identity.getAuthToken" => reply(Err("Search can't sign in to Google for an extension. The extension can sign in through its own page instead.".into())),

            // -- the rest
            "management.getSelf" | "management.get" | "management.getAll" => {
                let info = |e: &Ext| json!({"id": e.info.id, "name": e.name, "shortName": e.manifest["short_name"], "description": e.manifest["description"], "version": e.version(), "enabled": e.info.enabled, "mayDisable": true, "type": "extension", "installType": if e.info.path.is_some() { "development" } else { "normal" }, "offlineEnabled": false, "optionsUrl": e.options_page().unwrap_or_default(), "permissions": permissions(&e.manifest), "hostPermissions": host_patterns(&e.manifest), "isApp": false});
                let value = if call == "management.getAll" {
                    Value::Array(self.exts.borrow().iter().map(info).collect())
                } else {
                    let wanted = if call == "management.get" { arg(0).as_str().unwrap_or(id).to_string() } else { id.to_string() };
                    self.ext(&wanted, |e| info(e)).unwrap_or(Value::Null)
                };
                reply(Ok(value));
            }
            "management.uninstallSelf" => {
                let (b, ext_id) = (self.clone(), id.to_string());
                glib::idle_add_local_once(move || b.ext_remove(&ext_id));
                reply(Ok(Value::Null));
            }
            "webRequest.listen" => {
                self.wr_listen(id, self.view_of_ctx(id, &ctx).map(|v| v.0), &arg(0));
                reply(Ok(Value::Null));
            }
            "webNavigation.getFrame" | "webNavigation.getAllFrames" => {
                let page = self.target_page(&arg(0)["tabId"]);
                let frame = page.map(|p| json!({"frameId": 0, "parentFrameId": -1, "url": self.url(&p), "errorOccurred": false, "documentId": "", "documentLifecycle": "active", "frameType": "outermost_frame"}));
                reply(Ok(match (call, frame) {
                    ("webNavigation.getFrame", Ok(f)) => f,
                    (_, Ok(f)) => json!([f]),
                    _ => Value::Null,
                }));
            }
            "net.fetch" => self.ext_fetch(id, &ctx, &arg(0), reply),
            "net.abort" => {
                if let Some(cancel) = FETCHES.with(|f| f.borrow_mut().remove(&format!("{id}/{}", arg(0).as_str().unwrap_or("")))) {
                    cancel.cancel();
                }
                reply(Ok(Value::Null))
            }
            c if c.starts_with("proxy.") && !self.ext(id, |e| e.has("proxy")).unwrap_or(false) => reply(Err(format!("{c} needs the \"proxy\" permission"))),
            "proxy.get" => reply(Ok(crate::proxy::extension_get(id))),
            "proxy.set" => reply(crate::proxy::extension_set(id, &arg(0)["value"]).map(|()| Value::Null)),
            "proxy.clear" => {
                crate::proxy::extension_clear(id);
                reply(Ok(Value::Null))
            }
            "privacy.get" => reply(Ok(json!({"value": arg(0) == "on", "levelOfControl": "not_controllable"}))),
            c if c.starts_with("browsingData.") => {
                // The profile's sites: its session and each space's of its own made so far (the Mac's stores(of:)).
                for manager in self.every_network().iter().filter_map(|n| n.website_data_manager()) {
                    let since = arg(0)["since"].as_f64().unwrap_or(0.0);
                    let span = if since > 0.0 { glib::TimeSpan::from_seconds(((glib::real_time() as f64 / 1e6) - since / 1000.0).max(0.0) as i64) } else { glib::TimeSpan::from_seconds(0) };
                    let types = match c {
                        "browsingData.removeCookies" => webkit::WebsiteDataTypes::COOKIES,
                        "browsingData.removeCache" | "browsingData.removeCacheStorage" => webkit::WebsiteDataTypes::MEMORY_CACHE | webkit::WebsiteDataTypes::DISK_CACHE,
                        "browsingData.removeLocalStorage" => webkit::WebsiteDataTypes::LOCAL_STORAGE,
                        "browsingData.removeIndexedDB" => webkit::WebsiteDataTypes::INDEXEDDB_DATABASES,
                        "browsingData.removeServiceWorkers" => webkit::WebsiteDataTypes::SERVICE_WORKER_REGISTRATIONS,
                        "browsingData.removeHistory" => {
                            self.history.borrow_mut().clear();
                            self.history_changed.set(true);
                            webkit::WebsiteDataTypes::empty()
                        }
                        _ => webkit::WebsiteDataTypes::ALL,
                    };
                    if !types.is_empty() {
                        use glib::translate::{IntoGlib, ToGlibPtr};
                        // Not in webkit6's bindings; nothing waits on it.
                        unsafe { webkit::ffi::webkit_website_data_manager_clear(manager.to_glib_none().0, types.into_glib(), span.into_glib(), std::ptr::null_mut(), None, std::ptr::null_mut()) };
                    }
                }
                reply(Ok(Value::Null));
            }
            "tts.speak" => {
                let _ = gio::Subprocess::newv(&[std::ffi::OsStr::new("spd-say"), std::ffi::OsStr::new(arg(0).as_str().unwrap_or(""))], gio::SubprocessFlags::NONE);
                reply(Ok(Value::Null));
            }
            "tts.stop" => {
                let _ = gio::Subprocess::newv(&[std::ffi::OsStr::new("spd-say"), std::ffi::OsStr::new("-S")], gio::SubprocessFlags::NONE);
                reply(Ok(Value::Null));
            }
            "fontSettings.getFontList" => {
                let mut fonts: Vec<String> = self.window.pango_context().list_families().iter().map(|f| f.name().to_string()).collect();
                fonts.sort();
                reply(Ok(Value::Array(fonts.into_iter().map(|f| json!({"fontId": f, "displayName": f})).collect())));
            }
            "unsupported" => reply(Err(format!("chrome.{} is not available in Search", arg(0).as_str().unwrap_or("this API")))),
            _ => reply(Err(format!("{call} is not available in Search"))),
        }
    }

    /// An extension's relative address, made whole.
    fn ext_resolve(&self, id: &str, url: &str) -> String {
        if url.is_empty() || url.contains(':') {
            url.to_string()
        } else {
            format!("{SCHEME}://{id}/{}", url.trim_start_matches('/'))
        }
    }

    /// The file behind one of its addresses, or a relative path, when it is in the extension.
    fn ext_file(&self, id: &str, url: &str) -> Option<PathBuf> {
        let path = url.strip_prefix(&format!("{SCHEME}://{id}/")).unwrap_or(url);
        if path.contains(':') {
            return None;
        }
        self.ext(id, |e| e.dir.join(path.trim_start_matches('/'))).filter(|p| p.is_file())
    }

    fn ext_icon_from(&self, id: &str, details: &Value) -> Option<gdk::Texture> {
        if let Some(data) = details["imageData"].as_object() {
            let best = data.iter().max_by_key(|(k, _)| k.parse::<u32>().unwrap_or(0)).and_then(|(_, v)| v.as_str())?;
            let encoded = best.split_once("base64,")?.1;
            let bytes = glib::base64_decode(encoded);
            return gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok();
        }
        let path = icon_path(&details["path"], 32)?;
        self.ext_file(id, &path).and_then(|f| gdk::Texture::from_filename(f).ok())
    }

    /// Runs code where the extension's content scripts run on a tab (or in the page's own
    /// world), with its chrome.* there first, and gives what the code ended with.
    fn ext_run_code(&self, id: &str, page: &adw::TabPage, code: &str, world: Option<String>, done: impl FnOnce(Result<Value, String>) + 'static) {
        let Some(view) = self.view(page) else { return done(Err("The tab has not loaded".into())) };
        if PROTECTED.iter().any(|p| matches(p, &self.url(page))) {
            return done(Err("The extensions gallery cannot be scripted.".into()));
        }
        // Only on a site it may reach, or the tab activeTab gave it, as in Chrome.
        let (number, url) = self.tab(page, |t| (t.id, t.url.clone())).unwrap_or_default();
        if !(self.ext(id, |e| e.may_script(&url)).unwrap_or(false) || active_on(id, number, &url)) {
            return done(Err(format!("Cannot access contents of url \"{url}\". Extension manifest must request permission to access this host.")));
        }
        let api = world.as_ref().filter(|w| w.starts_with("ext-")).and_then(|_| self.ext(id, |e| e.api("content", &format!("ext{id}"), ""))).unwrap_or_default();
        let wrapped = format!("{api}\n;(async () => {{ const __r = await (async () => eval({}))(); return JSON.stringify(__r === undefined ? null : __r); }})()", json!(code));
        view.call_async_javascript_function(&format!("return {wrapped};"), None, world.as_deref(), None, NO_CANCEL, move |result| match result {
            Ok(value) => done(Ok(if value.is_string() { serde_json::from_str(&value.to_str()).unwrap_or(Value::Null) } else { Value::Null })),
            Err(e) => done(Err(e.message().to_string())),
        });
    }

    fn ext_alarm(self: &Rc<Self>, id: &str, name: &str, delay_ms: f64, period_ms: Option<f64>) {
        let scheduled = glib::real_time() as f64 / 1000.0 + delay_ms;
        let info = json!({"name": name, "scheduledTime": scheduled, "periodInMinutes": period_ms.map(|p| p / 60000.0)});
        let (b, ext_id, alarm) = (self.clone(), id.to_string(), name.to_string());
        let source = glib::timeout_add_local_once(std::time::Duration::from_millis(delay_ms as u64), move || {
            let fired = b.ext(&ext_id, |e| e.alarms.remove(&alarm).map(|a| a.0)).flatten();
            if let Some(info) = fired {
                b.ext_emit(Some(&ext_id), "alarms.onAlarm", json!([info]), false);
                if let Some(period) = period_ms {
                    b.ext_alarm(&ext_id, &alarm, period, Some(period));
                }
            }
        });
        if let Some(Some((_, old))) = self.ext(id, |e| e.alarms.insert(name.to_string(), (info, source))) {
            old.remove();
        }
    }

    fn ext_storage(self: &Rc<Self>, id: &str, op: &str, args: &[Value], reply: Reply) {
        let area = args.first().and_then(|a| a.as_str()).unwrap_or("local").to_string();
        let keys = args.get(1).cloned().unwrap_or(Value::Null);
        let mut changes = Map::new();
        let result = self.ext(id, |e| {
            let store: &mut Map<String, Value> = match area.as_str() {
                "sync" => &mut e.kept.sync,
                "session" => &mut e.session,
                "managed" => return Ok(json!({})),
                _ => &mut e.kept.local,
            };
            let names = |keys: &Value| -> Vec<String> {
                match keys {
                    Value::String(k) => vec![k.clone()],
                    Value::Array(list) => list.iter().filter_map(|k| k.as_str().map(String::from)).collect(),
                    Value::Object(map) => map.keys().cloned().collect(),
                    _ => Vec::new(),
                }
            };
            let value = match op {
                "get" => match &keys {
                    Value::Null => Value::Object(store.clone()),
                    Value::Object(defaults) => Value::Object(defaults.iter().map(|(k, d)| (k.clone(), store.get(k).cloned().unwrap_or_else(|| d.clone()))).collect()),
                    other => Value::Object(names(other).into_iter().filter_map(|k| store.get(&k).map(|v| (k, v.clone()))).collect()),
                },
                "getKeys" => json!(store.keys().collect::<Vec<_>>()),
                "set" => {
                    for (k, v) in keys.as_object().cloned().unwrap_or_default() {
                        let old = store.insert(k.clone(), v.clone());
                        if old.as_ref() != Some(&v) {
                            let mut change = json!({"newValue": v});
                            if let Some(old) = old {
                                change["oldValue"] = old;
                            }
                            changes.insert(k, change);
                        }
                    }
                    Value::Null
                }
                "remove" | "clear" => {
                    let gone: Vec<String> = if op == "clear" { store.keys().cloned().collect() } else { names(&keys) };
                    for k in gone {
                        if let Some(old) = store.remove(&k) {
                            changes.insert(k, json!({"oldValue": old}));
                        }
                    }
                    Value::Null
                }
                "bytes" => {
                    let wanted = names(&keys);
                    let size: usize = store.iter().filter(|(k, _)| keys.is_null() || wanted.contains(k)).map(|(k, v)| k.len() + v.to_string().len()).sum();
                    json!(size)
                }
                _ => return Err(format!("storage.{op} is not available")),
            };
            if !changes.is_empty() && area != "session" {
                e.save();
            }
            Ok(value)
        });
        match result {
            Some(result) => reply(result),
            None => reply(Err("No such extension".into())),
        }
        if !changes.is_empty() {
            let changes = Value::Object(changes);
            self.ext_emit(Some(id), "storage.onChanged", json!([changes, area]), true);
            self.ext_emit(Some(id), &format!("storage.{area}.onChanged"), json!([changes]), true);
        }
    }

    fn ext_cookies(self: &Rc<Self>, id: &str, op: &str, details: Value, reply: Reply) {
        // The front space's cookies, a space's own where it has them.
        let Some(manager) = self.space_network().cookie_manager() else { return reply(Err("No cookies".into())) };
        // Only of sites it may reach, as in Chrome: an address it names, or each cookie's domain.
        let sites = self.ext(id, |e| e.sites()).unwrap_or_default();
        let reaches = move |url: &str| sites.iter().any(|h| matches(h, url));
        let url = details["url"].as_str().unwrap_or("").to_string();
        if (op != "getAll" || !url.is_empty()) && !reaches(&url) {
            return reply(Err(format!("No host permissions for cookies at url: \"{url}\".")));
        }
        let describe = |c: &mut soup::Cookie| {
            json!({
                "name": c.name().map(|s| s.to_string()).unwrap_or_default(),
                "value": c.value().map(|s| s.to_string()).unwrap_or_default(),
                "domain": c.domain().map(|s| s.to_string()).unwrap_or_default(),
                "path": c.path().map(|s| s.to_string()).unwrap_or_default(),
                "secure": c.is_secure(),
                "httpOnly": c.is_http_only(),
                "hostOnly": !c.domain().is_some_and(|d| d.starts_with('.')),
                "session": c.expires().is_none(),
                "expirationDate": c.expires().map(|d| d.to_unix() as f64),
                "sameSite": "unspecified",
                "storeId": "0",
            })
        };
        let name = details["name"].as_str().map(String::from);
        match op {
            "get" | "getAll" => {
                let domain = details["domain"].as_str().map(|d| d.trim_start_matches('.').to_string());
                let path = details["path"].as_str().map(String::from);
                let filter = move |mut cookies: Vec<soup::Cookie>| -> Vec<Value> {
                    cookies
                        .iter_mut()
                        .map(describe)
                        .filter(|c| name.as_ref().is_none_or(|n| c["name"] == *n.as_str()))
                        .filter(|c| domain.as_ref().is_none_or(|d| c["domain"].as_str().unwrap_or("").trim_start_matches('.').ends_with(d.as_str())))
                        .filter(|c| path.as_ref().is_none_or(|p| c["path"] == *p.as_str()))
                        .filter(|c| {
                            let host = c["domain"].as_str().unwrap_or("").trim_start_matches('.');
                            reaches(&format!("https://{host}/")) || reaches(&format!("http://{host}/"))
                        })
                        .collect()
                };
                let single = op == "get";
                let finish = move |result: Result<Vec<soup::Cookie>, glib::Error>| match result {
                    Ok(cookies) => {
                        let found = filter(cookies);
                        reply(Ok(if single { found.into_iter().next().unwrap_or(Value::Null) } else { Value::Array(found) }));
                    }
                    Err(e) => reply(Err(e.message().to_string())),
                };
                if url.is_empty() {
                    manager.all_cookies(NO_CANCEL, finish);
                } else {
                    manager.cookies(&url, NO_CANCEL, finish);
                }
            }
            "set" => {
                let host = glib::Uri::parse(&url, glib::UriFlags::NONE).ok().and_then(|u| u.host()).map(String::from).unwrap_or_default();
                let domain = details["domain"].as_str().map(String::from).unwrap_or(host);
                let bare = domain.trim_start_matches('.');
                if !reaches(&format!("https://{bare}/")) && !reaches(&format!("http://{bare}/")) {
                    return reply(Err(format!("No host permissions for cookies at domain: \"{domain}\".")));
                }
                let max_age = details["expirationDate"].as_f64().map_or(-1, |e| ((e - glib::real_time() as f64 / 1e6).max(0.0)) as i32);
                let mut cookie = soup::Cookie::new(&name.unwrap_or_default(), details["value"].as_str().unwrap_or(""), &domain, details["path"].as_str().unwrap_or("/"), max_age);
                cookie.set_secure(details["secure"] == true || url.starts_with("https"));
                cookie.set_http_only(details["httpOnly"] == true);
                let described = describe(&mut cookie);
                manager.add_cookie(&cookie, NO_CANCEL, move |r| reply(r.map(|_| described).map_err(|e| e.message().to_string())));
            }
            "remove" => {
                let manager2 = manager.clone();
                manager.cookies(&url.clone(), NO_CANCEL, move |result| {
                    let Ok(mut cookies) = result else { return reply(Ok(Value::Null)) };
                    let mut removed = Value::Null;
                    for c in cookies.iter_mut() {
                        let cookie_name = c.name().map(|s| s.to_string()).unwrap_or_default();
                        if name.as_ref().is_some_and(|n| *n != cookie_name) {
                            continue;
                        }
                        removed = json!({"url": url, "name": cookie_name, "storeId": "0"});
                        manager2.delete_cookie(c, NO_CANCEL, |_| {});
                    }
                    reply(Ok(removed));
                });
            }
            _ => reply(Err(format!("cookies.{op} is not available"))),
        }
    }

    fn ext_bookmarks(&self, op: &str, args: &[Value], reply: Reply) {
        let node = |i: usize, b: &store::Bookmark| json!({"id": (i + 1).to_string(), "parentId": "1", "index": i, "title": b.title, "url": b.url, "dateAdded": 0, "syncing": false});
        let all = || -> Vec<Value> { self.bookmarks.borrow().iter().enumerate().map(|(i, b)| node(i, b)).collect() };
        match op {
            "getTree" => reply(Ok(json!([{"id": "0", "title": "", "children": [{"id": "1", "parentId": "0", "index": 0, "title": "Bookmarks", "children": all()}]}]))),
            "getChildren" => reply(Ok(if args.first().and_then(|a| a.as_str()) == Some("0") { json!([{"id": "1", "parentId": "0", "index": 0, "title": "Bookmarks"}]) } else { Value::Array(all()) })),
            "getRecent" => reply(Ok(Value::Array(all().into_iter().take(args.first().and_then(|a| a.as_u64()).unwrap_or(10) as usize).collect()))),
            "get" => {
                let ids = strings(args.first().unwrap_or(&Value::Null));
                reply(Ok(Value::Array(all().into_iter().filter(|b| ids.iter().any(|i| b["id"] == *i.as_str())).collect())))
            }
            "search" => {
                let query = args.first().cloned().unwrap_or(Value::Null);
                let text = query.as_str().or(query["query"].as_str()).unwrap_or("").to_lowercase();
                let url = query["url"].as_str().map(String::from);
                reply(Ok(Value::Array(all().into_iter().filter(|b| url.as_ref().is_none_or(|u| b["url"] == *u.as_str()) && (text.is_empty() || b["title"].as_str().unwrap_or("").to_lowercase().contains(&text) || b["url"].as_str().unwrap_or("").to_lowercase().contains(&text))).collect())))
            }
            "create" => {
                let b = args.first().cloned().unwrap_or(Value::Null);
                let bookmark = store::Bookmark { id: String::new(), title: b["title"].as_str().unwrap_or("").to_string(), url: b["url"].as_str().unwrap_or("").to_string(), folder: String::new() };
                if bookmark.url.is_empty() {
                    return reply(Err("Extensions can't make bookmark folders in Search".into()));
                }
                let made = node(0, &bookmark);
                self.bookmarks.borrow_mut().insert(0, bookmark);
                self.bookmarks_changed();
                reply(Ok(made));
            }
            "update" => {
                let index = args.first().and_then(|a| a.as_str()).and_then(|i| i.parse::<usize>().ok()).and_then(|i| i.checked_sub(1));
                let changes = args.get(1).cloned().unwrap_or(Value::Null);
                let updated = index.and_then(|i| {
                    let mut list = self.bookmarks.borrow_mut();
                    let b = list.get_mut(i)?;
                    if let Some(t) = changes["title"].as_str() {
                        b.title = t.into();
                    }
                    if let Some(u) = changes["url"].as_str() {
                        b.url = u.into();
                    }
                    Some(node(i, b))
                });
                self.bookmarks_changed();
                reply(updated.ok_or_else(|| "Can't find bookmark for id.".into()));
            }
            "remove" => {
                let index = args.first().and_then(|a| a.as_str()).and_then(|i| i.parse::<usize>().ok()).and_then(|i| i.checked_sub(1));
                if let Some(i) = index.filter(|i| *i < self.bookmarks.borrow().len()) {
                    self.bookmarks.borrow_mut().remove(i);
                    self.bookmarks_changed();
                }
                reply(Ok(Value::Null));
            }
            _ => reply(Err(format!("bookmarks.{op} is not available: Search keeps bookmarks in one list"))),
        }
    }

    fn ext_ask_permissions(self: &Rc<Self>, id: &str, wanted: Value, reply: Reply) {
        // Only what its manifest names, as a permission or an optional one, as in Chrome and the Mac.
        if let Some(Err(e)) = self.ext(id, |e| requestable(&e.manifest, &wanted)) {
            return reply(Err(e));
        }
        let mut asked: Vec<String> = strings(&wanted["permissions"]);
        asked.extend(strings(&wanted["origins"]));
        let new: Vec<String> = self.ext(id, |e| asked.iter().filter(|p| !e.has(p) && !host_patterns(&e.manifest).contains(p) && !e.info.granted.contains(p)).cloned().collect()).unwrap_or_default();
        if new.is_empty() {
            return reply(Ok(json!(true)));
        }
        // And only just after you clicked or typed in it, once (the Mac's afterClick).
        if !just_used(id, 10) {
            return reply(Err("Invalid call to permissions.request(). Must be called during a user gesture.".into()));
        }
        TOUCHED.with_borrow_mut(|t| t.remove(id));
        let name = self.ext(id, |e| e.name.clone()).unwrap_or_default();
        let dialog = adw::AlertDialog::builder().heading(format!("Allow “{name}” more?")).body(format!("It asks to:\n\n{}", new.iter().map(|p| format!("• {}", describe_permission(p))).collect::<Vec<_>>().join("\n"))).build();
        dialog.add_responses(&[("deny", "Deny"), ("allow", "Allow")]);
        dialog.set_response_appearance("allow", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("allow"));
        dialog.set_close_response("deny");
        let (b, ext_id) = (self.clone(), id.to_string());
        let reply = RefCell::new(Some(reply));
        dialog.connect_response(None, move |_, response| {
            let Some(reply) = reply.borrow_mut().take() else { return };
            if response == "allow" {
                b.ext(&ext_id, |e| e.info.granted.extend(new.iter().cloned()));
                b.ext_save_list();
                b.ext_emit(Some(&ext_id), "permissions.onAdded", json!([wanted]), false);
                reply(Ok(json!(true)));
            } else {
                reply(Ok(json!(false)));
            }
        });
        dialog.present(Some(&self.window));
    }

    fn ext_auth_flow(self: &Rc<Self>, id: &str, details: Value, reply: Reply) {
        let Some(url) = details["url"].as_str().map(String::from) else { return reply(Err("No url".into())) };
        if let Err(e) = may_open(&url) {
            return reply(Err(e));
        }
        if details["interactive"] == false {
            return reply(Err("User interaction required.".into()));
        }
        let redirect = format!("https://{id}.chromiumapp.org/");
        // The front space's sign-ins, as the tab an interactive flow opens would have (the Mac's).
        let view = webkit::WebView::builder().web_context(&self.context).network_session(&self.space_network()).settings(&self.web_settings).build();
        let header = adw::HeaderBar::new();
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&header);
        bars.set_content(Some(&view));
        let name = self.ext(id, |e| e.name.clone()).unwrap_or_default();
        let dialog = adw::Dialog::builder().title(format!("{name}: sign in")).content_width(520).content_height(680).child(&bars).build();
        let reply = Rc::new(RefCell::new(Some(reply)));
        let (r, d) = (reply.clone(), dialog.clone());
        view.connect_decide_policy(move |_, decision, kind| {
            if kind != webkit::PolicyDecisionType::NavigationAction {
                return false;
            }
            let Some(uri) = decision.downcast_ref::<webkit::NavigationPolicyDecision>().and_then(|d| d.navigation_action()).and_then(|a| a.request()).and_then(|r| r.uri()) else { return false };
            if uri.starts_with(&redirect) {
                decision.ignore();
                if let Some(reply) = r.borrow_mut().take() {
                    reply(Ok(json!(uri.to_string())));
                }
                d.close();
                return true;
            }
            false
        });
        let r = reply.clone();
        dialog.connect_closed(move |_| {
            if let Some(reply) = r.borrow_mut().take() {
                reply(Err("The user did not approve access.".into()));
            }
        });
        view.load_uri(&url);
        dialog.present(Some(&self.window));
    }

    // ---- Native messaging: the host programs Chrome's NativeMessagingHosts folders list

    fn native_host(&self, id: &str, name: &str) -> Result<PathBuf, String> {
        if !self.ext(id, |e| e.has("nativeMessaging")).unwrap_or(false) {
            return Err("Access to native messaging requires the nativeMessaging permission".into());
        }
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
            return Err("Invalid native messaging host name specified.".into());
        }
        let config = glib::user_config_dir();
        let folders = [
            config.join("google-chrome/NativeMessagingHosts"),
            config.join("chromium/NativeMessagingHosts"),
            config.join("BraveSoftware/Brave-Browser/NativeMessagingHosts"),
            config.join("microsoft-edge/NativeMessagingHosts"),
            config.join("vivaldi/NativeMessagingHosts"),
            PathBuf::from("/etc/opt/chrome/native-messaging-hosts"),
            PathBuf::from("/etc/chromium/native-messaging-hosts"),
        ];
        let origin = format!("{SCHEME}://{id}/");
        for folder in folders {
            let Ok(text) = std::fs::read_to_string(folder.join(format!("{name}.json"))) else { continue };
            let Ok(manifest) = serde_json::from_str::<Value>(&text) else { continue };
            if !strings(&manifest["allowed_origins"]).contains(&origin) {
                return Err("Access to the specified native messaging host is forbidden.".into());
            }
            let path = PathBuf::from(manifest["path"].as_str().unwrap_or(""));
            return Ok(if path.is_absolute() { path } else { folder.join(path) });
        }
        Err("Specified native messaging host not found.".into())
    }

    fn native_spawn(&self, id: &str, name: &str) -> Result<gio::Subprocess, String> {
        let host = self.native_host(id, name)?;
        let origin = format!("{SCHEME}://{id}/");
        gio::Subprocess::newv(&[host.as_os_str(), std::ffi::OsStr::new(&origin)], gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE).map_err(|e| e.message().to_string())
    }

    fn native_write(process: &gio::Subprocess, message: &Value) {
        let Some(input) = process.stdin_pipe() else { return };
        let body = message.to_string().into_bytes();
        let mut framed = (body.len() as u32).to_ne_bytes().to_vec();
        framed.extend(body);
        input.write_all_async(framed, glib::Priority::DEFAULT, NO_CANCEL, |_| {});
    }

    /// Reads one framed message after another until the host ends.
    fn native_read(process: &gio::Subprocess, each: Rc<dyn Fn(Option<Value>)>) {
        let Some(output) = process.stdout_pipe() else { return each(None) };
        let out = output.clone();
        output.read_all_async(vec![0u8; 4], glib::Priority::DEFAULT, NO_CANCEL, move |head| {
            let Ok((head, 4, _)) = head else { return each(None) };
            let len = u32::from_ne_bytes([head[0], head[1], head[2], head[3]]) as usize;
            if len > 64 * 1024 * 1024 {
                return each(None);
            }
            let out2 = out.clone();
            out.read_all_async(vec![0u8; len], glib::Priority::DEFAULT, NO_CANCEL, move |body| {
                let Ok((body, n, _)) = body else { return each(None) };
                if n != len {
                    return each(None);
                }
                each(Some(serde_json::from_slice(&body).unwrap_or(Value::Null)));
                let _ = out2;
            });
        });
    }

    fn ext_native_once(&self, id: &str, name: &str, message: Value, reply: Reply) {
        let process = match self.native_spawn(id, name) {
            Ok(p) => p,
            Err(e) => return reply(Err(e)),
        };
        Self::native_write(&process, &message);
        let reply = RefCell::new(Some(reply));
        let p = process.clone();
        Self::native_read(
            &process,
            Rc::new(move |answer| {
                if let Some(reply) = reply.borrow_mut().take() {
                    reply(answer.ok_or_else(|| "Native host has exited.".to_string()));
                }
                p.force_exit();
            }),
        );
    }

    fn ext_native_connect(self: &Rc<Self>, id: &str, port: &str, name: &str, reply: Reply) {
        let process = match self.native_spawn(id, name) {
            Ok(p) => p,
            Err(e) => return reply(Err(e)),
        };
        self.native_ports.borrow_mut().insert(port.to_string(), (id.to_string(), process.clone()));
        reply(Ok(Value::Null));
        let (b, ext_id, port_id) = (self.clone(), id.to_string(), port.to_string());
        let each: Rc<RefCell<Option<Rc<dyn Fn(Option<Value>)>>>> = Rc::default();
        let again = Rc::downgrade(&each);
        let p = process.clone();
        *each.borrow_mut() = Some(Rc::new(move |message| match message {
            Some(message) => {
                b.ext_emit(Some(&ext_id), "port.message", json!([port_id, message]), true);
                if let Some(each) = again.upgrade().and_then(|e| e.borrow().clone()) {
                    Self::native_read(&p, each);
                }
            }
            None => {
                if b.native_ports.borrow_mut().remove(&port_id).is_some() {
                    b.ext_emit(Some(&ext_id), "port.disconnect", json!([port_id]), true);
                }
            }
        }));
        let first = each.borrow().clone();
        if let Some(first) = first {
            Self::native_read(&process, first);
        }
        // The closure holds itself through `each` for as long as the host talks.
        std::mem::forget(each);
    }

    /// A port that is a native host's: its message goes to the program.
    fn ext_native_port(&self, port: &str, call: &str, message: &Value) -> bool {
        let Some((_, process)) = self.native_ports.borrow().get(port).cloned() else { return false };
        if call == "port.post" {
            Self::native_write(&process, message);
        } else {
            self.native_ports.borrow_mut().remove(port);
            process.force_exit();
        }
        true
    }

    // ---- Installing

    pub fn ext_install_from_store(self: &Rc<Self>, id: &str) {
        if self.ext(id, |_| ()).is_some() {
            return self.toast("That extension is already added");
        }
        self.toast("Getting the extension from the Chrome Web Store…");
        let session = crate::proxy::session();
        session.set_timeout(60);
        let Ok(message) = soup::Message::new("GET", &crx::download_url(id)) else { return };
        let (b, ext_id) = (self.clone(), id.to_string());
        session.send_and_read_async(&message, glib::Priority::DEFAULT, NO_CANCEL, move |result| {
            let data = match result {
                Ok(data) if !data.is_empty() => data,
                Ok(_) => return b.toast("The Chrome Web Store sent nothing for that extension"),
                Err(e) => return b.toast(&format!("Couldn't get the extension: {}", e.message())),
            };
            let staging = ext_dir().join(format!(".staging-{ext_id}"));
            let opened = crx::open(&data, Some(&ext_id)).and_then(|(_, zip)| crx::unzip(zip, &staging));
            if let Err(trouble) = opened {
                return b.toast(&format!("Couldn't add the extension: {trouble}"));
            }
            b.ext_confirm(&ext_id, staging, None);
        });
    }

    /// Asks before an extension is added, with what it may do.
    fn ext_confirm(self: &Rc<Self>, id: &str, staging: PathBuf, unpacked: Option<PathBuf>) {
        let manifest = match read_manifest(&staging) {
            Ok(m) => m,
            Err(e) => return self.toast(&format!("Couldn't add the extension: {e}")),
        };
        if manifest.get("theme").is_some() {
            if unpacked.is_none() {
                let _ = std::fs::remove_dir_all(&staging);
            }
            return self.toast("That is a Chrome theme, which Search doesn't use");
        }
        let messages = read_messages(&staging, manifest["default_locale"].as_str());
        let name = localize(manifest["name"].as_str().unwrap_or(id), &messages);
        let mut asks: Vec<String> = permissions(&manifest).iter().map(|p| describe_permission(p)).filter(|d| !d.is_empty()).collect();
        let hosts = host_patterns(&manifest);
        let content_hosts: Vec<String> = manifest["content_scripts"].as_array().into_iter().flatten().flat_map(|s| strings(&s["matches"])).collect();
        if hosts.iter().chain(content_hosts.iter()).any(|h| h == "<all_urls>" || h.starts_with("*://*/") || h == "http://*/*" || h == "https://*/*") {
            asks.insert(0, "Read and change everything on the sites you visit".into());
        } else {
            let mut sites: Vec<String> = hosts.iter().chain(content_hosts.iter()).map(|h| h.split("://").nth(1).unwrap_or(h).split('/').next().unwrap_or("").to_string()).collect();
            sites.sort();
            sites.dedup();
            if !sites.is_empty() {
                asks.insert(0, format!("Read and change what is on {}", sites.join(", ")));
            }
        }
        asks.dedup();
        let body = if asks.is_empty() { "It asks for no special access.".to_string() } else { format!("It will be able to:\n\n{}", asks.iter().map(|a| format!("• {a}")).collect::<Vec<_>>().join("\n")) };
        let dialog = adw::AlertDialog::builder().heading(format!("Add “{name}”?")).body(body).build();
        dialog.add_responses(&[("cancel", "Cancel"), ("add", "Add Extension")]);
        dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("add"));
        dialog.set_close_response("cancel");
        let (b, ext_id, agreed) = (self.clone(), id.to_string(), self::asks(&manifest));
        dialog.connect_response(None, move |_, response| {
            if response != "add" {
                if unpacked.is_none() {
                    let _ = std::fs::remove_dir_all(&staging);
                }
                return;
            }
            let path = match &unpacked {
                Some(dir) => Some(dir.to_string_lossy().to_string()),
                None => {
                    let target = ext_dir().join(&ext_id);
                    let _ = std::fs::remove_dir_all(&target);
                    if let Err(e) = std::fs::rename(&staging, &target) {
                        return b.toast(&format!("Couldn't add the extension: {e}"));
                    }
                    None
                }
            };
            let info = Installed { id: ext_id.clone(), path, enabled: true, pinned: false, seen: String::new(), granted: Vec::new(), agreed: Some(agreed.clone()) };
            match Ext::open(info) {
                Ok(ext) => {
                    let name = ext.name.clone();
                    b.exts.borrow_mut().push(ext);
                    b.ext_save_list();
                    b.ext_run(&ext_id);
                    b.toast(&format!("Added {name}"));
                }
                Err(e) => b.toast(&format!("Couldn't add the extension: {e}")),
            }
        });
        dialog.present(Some(&self.window));
    }

    pub fn ext_load_unpacked(self: &Rc<Self>) {
        let chooser = gtk::FileDialog::builder().title("Load Unpacked Extension").modal(true).build();
        let b = self.clone();
        chooser.select_folder(Some(&self.window), NO_CANCEL, move |chosen| {
            let Some(dir) = chosen.ok().and_then(|f| f.path()) else { return };
            let Ok(real) = dir.canonicalize() else { return };
            if !real.join("manifest.json").is_file() {
                return b.toast("That folder has no manifest.json");
            }
            let id = crx::id_of_key(real.to_string_lossy().as_bytes());
            if b.ext(&id, |_| ()).is_some() {
                b.ext_reload(&id);
                return b.toast("Reloaded");
            }
            b.ext_confirm(&id, real.clone(), Some(real));
        });
    }

    /// Its files read again. One that now asks for more than you agreed to asks first, as an update
    /// does (the Mac's); said no, the version you had stays.
    pub fn ext_reload(self: &Rc<Self>, id: &str) {
        let Some((info, dir, name)) = self.ext(id, |e| (e.info.clone(), e.dir.clone(), e.name.clone())) else { return };
        let agreed = info.agreed.clone().unwrap_or_default();
        let more: Vec<String> = read_manifest(&dir).map(|m| asks(&m)).unwrap_or_default().into_iter().filter(|p| !agreed.contains(p)).collect();
        let lines: Vec<String> = more.iter().map(|p| describe_permission(p)).filter(|d| !d.is_empty()).collect();
        // Nothing the install question would have named (storage, alarms…): no question.
        if lines.is_empty() {
            let mut info = info;
            info.agreed = Some(agreed.into_iter().chain(more).collect());
            return self.ext_reopen(id, info);
        }
        let dialog = adw::AlertDialog::builder().heading(format!("Allow “{name}” more?")).body(format!("Reloaded, it now asks to:\n\n{}", lines.iter().map(|l| format!("• {l}")).collect::<Vec<_>>().join("\n"))).build();
        dialog.add_responses(&[("keep", "Keep the Version You Had"), ("allow", "Allow")]);
        dialog.set_response_appearance("allow", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("keep"));
        dialog.set_close_response("keep");
        let (b, ext_id) = (self.clone(), id.to_string());
        dialog.connect_response(None, move |_, response| {
            if response != "allow" {
                return b.toast("Kept the version you had");
            }
            let mut info = info.clone();
            info.agreed = Some(agreed.iter().chain(&more).cloned().collect());
            b.ext_reopen(&ext_id, info);
        });
        dialog.present(Some(&self.window));
    }

    fn ext_reopen(self: &Rc<Self>, id: &str, info: Installed) {
        self.ext_stop(id);
        match Ext::open(info) {
            Ok(ext) => {
                if let Some(slot) = self.exts.borrow_mut().iter_mut().find(|e| e.info.id == id) {
                    *slot = ext;
                }
                self.ext_save_list();
                if self.ext_enabled(id) {
                    self.ext_run(id);
                }
            }
            Err(e) => {
                self.ext(id, |x| x.error = Some(e.clone()));
                self.toast(&format!("Couldn't reload: {e}"));
            }
        }
        self.ext_toolbar();
    }

    pub fn ext_set_enabled(self: &Rc<Self>, id: &str, on: bool) {
        if self.ext(id, |e| std::mem::replace(&mut e.info.enabled, on)) == Some(on) {
            return;
        }
        self.ext_save_list();
        if on {
            self.ext_run(id);
        } else {
            self.ext_stop(id);
        }
    }

    pub fn ext_remove(self: &Rc<Self>, id: &str) {
        self.ext_stop(id);
        let removed = {
            let mut exts = self.exts.borrow_mut();
            exts.iter().position(|e| e.info.id == id).map(|i| exts.remove(i))
        };
        if let Some(ext) = removed {
            if ext.info.path.is_none() {
                let _ = std::fs::remove_dir_all(&ext.dir);
            }
            let _ = std::fs::remove_file(ext_dir().join(format!("{id}.json")));
        }
        self.ext_save_list();
        self.ext_toolbar();
    }

    pub fn ext_check_updates(self: &Rc<Self>) {
        let store_ones: Vec<(String, String)> = self.exts.borrow().iter().filter(|e| e.info.path.is_none()).map(|e| (e.info.id.clone(), e.version())).collect();
        for (id, version) in store_ones {
            let session = crate::proxy::session();
            let Ok(message) = soup::Message::new("GET", &crx::update_url(&id, &version)) else { continue };
            if let Some(headers) = message.request_headers() {
                headers.append("X-Goog-Update-Interactivity", "bg");
                headers.append("X-Goog-Update-AppId", &id);
                headers.append("X-Goog-Update-Updater", &format!("chromecrx-{}", crx::CHROME_VERSION));
            }
            let b = self.clone();
            session.send_and_read_async(&message, glib::Priority::LOW, NO_CANCEL, move |result| {
                let Ok(data) = result else { return };
                let Some(newer) = crx::offered_version(&String::from_utf8_lossy(&data)).filter(|v| *v != version) else { return };
                b.ext_update(&id, &newer);
            });
        }
    }

    /// A newer version from the Web Store goes in at once, unless it asks for more.
    fn ext_update(self: &Rc<Self>, id: &str, version: &str) {
        let session = crate::proxy::session();
        session.set_timeout(60);
        let Ok(message) = soup::Message::new("GET", &crx::download_url(id)) else { return };
        let (b, ext_id, version) = (self.clone(), id.to_string(), version.to_string());
        session.send_and_read_async(&message, glib::Priority::LOW, NO_CANCEL, move |result| {
            let Ok(data) = result else { return };
            let staging = ext_dir().join(format!(".staging-{ext_id}"));
            if crx::open(&data, Some(&ext_id)).and_then(|(_, zip)| crx::unzip(zip, &staging)).is_err() {
                return;
            }
            let Ok(manifest) = read_manifest(&staging) else { return };
            let more = b.ext(&ext_id, |e| asks(&manifest).iter().any(|p| !e.info.agreed.as_ref().is_some_and(|a| a.contains(p))));
            if more != Some(false) {
                let _ = std::fs::remove_dir_all(&staging);
                eprintln!("search: {ext_id} {version} asks for more access; it waits for Load Unpacked or a new install");
                return;
            }
            let target = ext_dir().join(&ext_id);
            let _ = std::fs::remove_dir_all(&target);
            if std::fs::rename(&staging, &target).is_ok() {
                b.ext_reload(&ext_id);
            }
        });
    }

    // ---- The toolbar: pinned extensions beside the puzzle, the puzzle's list, popups

    pub fn ext_toolbar(self: &Rc<Self>) {
        // An open popup stays: it is the row's (ext_popup).
        let mut child = self.ext_box.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            if !c.is::<gtk::Popover>() {
                self.ext_box.remove(&c);
            }
        }
        let list: Vec<(String, String, Option<gdk::Texture>, String, bool, bool)> = self
            .exts
            .borrow()
            .iter()
            .filter(|e| e.info.enabled)
            .map(|e| {
                let tab = self.current().and_then(|p| self.tab(&p, |t| t.id));
                let over = tab.and_then(|t| e.action.tab.get(&t));
                let badge = over.and_then(|o| o.get("badge")).and_then(|b| b.as_str()).map(String::from).unwrap_or_else(|| e.action.badge.clone());
                let title = over.and_then(|o| o.get("title")).and_then(|b| b.as_str()).map(String::from).or(e.action.title.clone()).unwrap_or_else(|| e.name.clone());
                (e.info.id.clone(), title, e.action.icon.clone(), badge, e.info.pinned, e.action.disabled)
            })
            .collect();
        for (id, title, icon, badge, pinned, disabled) in list.iter().filter(|e| e.4) {
            let button = self.ext_button(id, title, icon.as_ref(), badge, *disabled);
            self.ext_box.append(&button);
            let _ = pinned;
        }
        // The puzzle: every running extension, with a pin, and the ways to add more.
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        for (id, title, icon, badge, pinned, _) in &list {
            let row = adw::ActionRow::builder().title(title).activatable(true).use_markup(false).build();
            let image = match icon {
                Some(texture) => gtk::Image::from_paintable(Some(texture)),
                None => gtk::Image::from_icon_name("application-x-addon-symbolic"),
            };
            image.set_pixel_size(16);
            row.add_prefix(&image);
            if !badge.is_empty() {
                row.add_suffix(&gtk::Label::builder().label(badge).css_classes(["caption", "accent"]).build());
            }
            let pin = gtk::ToggleButton::builder().icon_name("view-pin-symbolic").active(*pinned).tooltip_text(if *pinned { "Unpin from Toolbar" } else { "Pin to Toolbar" }).valign(gtk::Align::Center).css_classes(["flat"]).build();
            let (b, ext_id) = (self.clone(), id.clone());
            pin.connect_toggled(move |pin| {
                let on = pin.is_active();
                b.ext(&ext_id, |e| e.info.pinned = on);
                b.ext_save_list();
                let b = b.clone();
                glib::idle_add_local_once(move || b.ext_toolbar());
            });
            row.add_suffix(&pin);
            let (b, ext_id) = (self.clone(), id.clone());
            row.connect_activated(move |_| {
                b.ext_puzzle.popdown();
                // Once the list has gone: a popover opened while it closes was never shown.
                let (b, ext_id) = (b.clone(), ext_id.clone());
                glib::idle_add_local_once(move || b.ext_click(&ext_id, None));
            });
            rows.append(&row);
        }
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).width_request(280).build();
        if list.is_empty() {
            content.append(&gtk::Label::builder().label("No extensions yet").css_classes(["dim-label"]).build());
        } else {
            content.append(&rows);
        }
        let footer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
        for (label, action) in [("Chrome Web Store…", "win.web-store"), ("Load Unpacked…", "win.load-unpacked"), ("Manage Extensions…", "win.extensions")] {
            let button = gtk::Button::builder().label(label).action_name(action).css_classes(["flat"]).build();
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
            }
            footer.append(&button);
        }
        content.append(&footer);
        let popover = gtk::Popover::builder().child(&content).build();
        self.ext_puzzle.set_popover(Some(&popover));
        self.ext_box.append(&self.ext_puzzle);
    }

    fn ext_button(self: &Rc<Self>, id: &str, title: &str, icon: Option<&gdk::Texture>, badge: &str, disabled: bool) -> gtk::Widget {
        let image = match icon {
            Some(texture) => gtk::Image::from_paintable(Some(texture)),
            None => gtk::Image::from_icon_name("application-x-addon-symbolic"),
        };
        image.set_pixel_size(16);
        let overlay = gtk::Overlay::builder().child(&image).build();
        if !badge.is_empty() {
            let label = gtk::Label::builder().label(badge).css_classes(["search-badge"]).halign(gtk::Align::End).valign(gtk::Align::End).build();
            overlay.add_overlay(&label);
        }
        let button = gtk::Button::builder().child(&overlay).tooltip_text(title).sensitive(!disabled).css_classes(["flat"]).build();
        let (b, ext_id) = (self.clone(), id.to_string());
        button.connect_clicked(move |button| b.ext_click(&ext_id, Some(button.upcast_ref())));
        // Right-click: what to do with the extension.
        let menu = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (b, ext_id, w) = (self.clone(), id.to_string(), button.downgrade());
        menu.connect_pressed(move |_, _, _, _| {
            if let Some(button) = w.upgrade() {
                b.ext_menu(&ext_id, button.upcast_ref());
            }
        });
        button.add_controller(menu);
        button.upcast()
    }

    fn ext_menu(self: &Rc<Self>, id: &str, anchor: &gtk::Widget) {
        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some("Unpin from Toolbar"), Some(&format!("win.ext-do(\"pin/{id}\")")));
        if self.ext(id, |e| e.options_page().is_some()).unwrap_or(false) {
            section.append(Some("Options…"), Some(&format!("win.ext-do(\"options/{id}\")")));
        }
        section.append(Some("Reload"), Some(&format!("win.ext-do(\"reload/{id}\")")));
        menu.append_section(None, &section);
        let remove = gio::Menu::new();
        let name = self.ext(id, |e| e.name.clone()).unwrap_or_default();
        remove.append(Some(&format!("Remove “{name}”…")), Some(&format!("win.ext-do(\"remove/{id}\")")));
        menu.append_section(None, &remove);
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(anchor);
        popover.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        popover.popup();
    }

    pub fn ext_do(self: &Rc<Self>, target: &str) {
        let Some((what, id)) = target.split_once('/') else { return };
        match what {
            "pin" => {
                self.ext(id, |e| e.info.pinned = !e.info.pinned);
                self.ext_save_list();
                self.ext_toolbar();
            }
            "options" => {
                if let Some(url) = self.ext(id, |e| e.options_page()).flatten() {
                    self.new_tab(&url, false);
                }
            }
            "reload" => self.ext_reload(id),
            "remove" => self.ext_ask_remove(id),
            _ => {}
        }
    }

    /// A recording an extension's page starts with no click of yours, from its background or its
    /// offscreen document on a message (the Mac's ExtensionCapture): asked of you first, unless the
    /// page is in a tab, whose own question asks; then getDisplayMedia called in that page by
    /// Search, which WebKit counts as a click, the desktop's picker following. Refused once, an
    /// extension isn't asked again until Search starts afresh, so it can't wear you down.
    fn ext_capture(self: &Rc<Self>, id: &str, ctx: &Ctx, audio: bool, reply: Reply) {
        thread_local!(static REFUSED: RefCell<HashSet<String>> = RefCell::default());
        let Some((view, None)) = self.view_of_ctx(id, ctx) else { return reply(Err("Not allowed here".into())) };
        let Some(name) = self.ext(id, |e| (e.has("desktopCapture") || e.has("tabCapture")).then(|| e.name.clone())).flatten() else {
            return reply(Err("It didn't ask to record your screen".into()));
        };
        if REFUSED.with_borrow(|r| r.contains(id)) {
            return reply(Err("Permission denied".into()));
        }
        if let Ctx::Page(_, Some(tab)) = ctx {
            self.tabs.set_selected_page(tab);
            return self.ext_record(view, audio, reply);
        }
        let dialog = adw::AlertDialog::builder()
            .heading(format!("“{name}” wants to record your screen or a window."))
            .body("Your desktop asks next what to share.")
            .close_response("deny")
            .default_response("allow")
            .build();
        dialog.add_responses(&[("deny", "Don't Allow"), ("allow", "Continue")]);
        dialog.set_response_appearance("allow", adw::ResponseAppearance::Suggested);
        let (b, ext) = (self.clone(), id.to_string());
        let reply = RefCell::new(Some((view, reply)));
        dialog.connect_response(None, move |_, answer| {
            let Some((view, reply)) = reply.take() else { return };
            if answer == "allow" {
                b.ext_record(view, audio, reply);
            } else {
                REFUSED.with_borrow_mut(|r| r.insert(ext.clone()));
                reply(Err("Permission denied".into()));
            }
        });
        dialog.present(Some(&self.window));
    }

    /// getDisplayMedia called in the page by Search, which WebKit takes as a click, through the
    /// copy ext_api.js kept. WebKit starts one only in a document that has the keys: the page has
    /// them for the call, and gives them back after. One in no window (a background, an offscreen
    /// document) is lent to this one for that and for as long as it records, as the Mac's lends one
    /// to its pill: an unseen pixel in the page's corner.
    fn ext_record(self: &Rc<Self>, view: webkit::WebView, audio: bool, reply: Reply) {
        let area = self.status.parent().and_downcast::<gtk::Overlay>().filter(|_| view.parent().is_none());
        if let Some(area) = &area {
            view.set_size_request(1, 1);
            view.set_halign(gtk::Align::End);
            view.set_valign(gtk::Align::End);
            view.set_opacity(0.0);
            view.set_can_target(false);
            area.add_overlay(&view);
            let a = area.downgrade();
            view.connect_notify_local(Some("display-capture-state"), move |view, _| {
                if let Some(a) = a.upgrade().filter(|a| view.display_capture_state() == webkit::MediaCaptureState::None && view.parent().as_ref() == Some(a.upcast_ref())) {
                    a.remove_overlay(view);
                }
            });
        }
        let before = gtk::prelude::GtkWindowExt::focus(&self.window);
        // Once it is on screen.
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            view.grab_focus();
            let token = glib::uuid_string_random().to_string();
            let args = glib::VariantDict::new(None);
            args.insert("token", token.as_str());
            let v = view.clone();
            // In the source: WebKit takes no booleans as arguments.
            let source = format!("return await globalThis[Symbol.for('search.capture')](token, {audio});");
            view.call_async_javascript_function(&source, Some(&args.end()), None, None, NO_CANCEL, move |result| {
                if let Some(before) = before {
                    before.grab_focus();
                }
                let answer: Value = result.ok().and_then(|v| v.to_json(0)).and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
                if answer["ok"] == true {
                    return reply(Ok(json!({"token": token})));
                }
                if let Some(area) = area.filter(|a| v.parent().as_ref() == Some(a.upcast_ref())) {
                    area.remove_overlay(&v);
                }
                reply(Err(answer["message"].as_str().unwrap_or("The recording didn't start").to_string()));
            });
        });
    }

    fn ext_ask_remove(self: &Rc<Self>, id: &str) {
        let name = self.ext(id, |e| e.name.clone()).unwrap_or_default();
        let dialog = adw::AlertDialog::builder().heading(format!("Remove “{name}”?")).body("Its settings and data go with it.").build();
        dialog.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        let (b, ext_id) = (self.clone(), id.to_string());
        dialog.connect_response(Some("remove"), move |_, _| b.ext_remove(&ext_id));
        dialog.present(Some(&self.window));
    }

    /// The toolbar button: its popup, or its onClicked, or its side panel.
    pub fn ext_click(self: &Rc<Self>, id: &str, anchor: Option<&gtk::Widget>) {
        self.ext_invoked(id);
        let tab = self.current().and_then(|p| self.tab(&p, |t| t.id));
        let Some((popup, side)) = self.ext(id, |e| {
            let over = tab.and_then(|t| e.action.tab.get(&t)).and_then(|o| o.get("popup")).map(|p| p.as_str().map(String::from));
            (over.unwrap_or(e.action.popup.clone()).filter(|p| !p.is_empty()), e.side_panel["openPanelOnActionClick"] == true)
        }) else {
            return;
        };
        if side {
            return self.ext_side_panel(id, true);
        }
        match popup {
            Some(popup) => self.ext_popup(id, &popup, anchor.cloned().unwrap_or_else(|| self.ext_puzzle.clone().upcast())),
            None => {
                let tab = self.current().and_then(|p| self.ext_tab(id, &p));
                self.ext_emit(Some(id), "action.onClicked", json!([tab]), false);
            }
        }
    }

    fn ext_popup(self: &Rc<Self>, id: &str, popup: &str, anchor: gtk::Widget) {
        let view = self.ext_view(id, "popup");
        view.set_size_request(25, 25);
        let popover = gtk::Popover::builder().child(&view).has_arrow(true).build();
        // The toolbar row's, pointing at the button: the buttons are made again when a badge or a
        // title changes, often from the popup itself, and a popover on one went with it.
        popover.set_parent(&self.ext_box);
        if let Some(at) = anchor.compute_bounds(&self.ext_box) {
            popover.set_pointing_to(Some(&gdk::Rectangle::new(at.x() as i32, at.y() as i32, at.width() as i32, at.height() as i32)));
        }
        let w = view.downgrade();
        popover.connect_closed(move |p| {
            if let Some(view) = w.upgrade() {
                view.try_close();
            }
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        let p = popover.downgrade();
        view.connect_close(move |_| {
            if let Some(p) = p.upgrade() {
                p.popdown();
            }
        });
        // Sized to its page, as Chrome sizes popups: 25 to 800 wide, up to 600 tall.
        view.connect_load_changed(|view, event| {
            if event != webkit::LoadEvent::Finished {
                return;
            }
            let measure = |view: &webkit::WebView| {
                let v = view.clone();
                view.evaluate_javascript("JSON.stringify([Math.max(document.documentElement.scrollWidth, document.body ? document.body.scrollWidth : 0), Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0)])", None, None, NO_CANCEL, move |size| {
                    let Ok(size) = size else { return };
                    let Ok([w, h]) = serde_json::from_str::<[f64; 2]>(&size.to_str()) else { return };
                    v.set_size_request((w as i32).clamp(25, 800), (h as i32).clamp(25, 600));
                });
            };
            measure(view);
            let v = view.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || measure(&v));
        });
        view.load_uri(&format!("{SCHEME}://{id}/{}", popup.trim_start_matches('/')));
        popover.popup();
    }

    /// A side panel beside the page.
    pub fn ext_side_panel(self: &Rc<Self>, id: &str, open: bool) {
        if !open {
            self.side_panel.set_visible(false);
            self.side_panel.set_child(gtk::Widget::NONE);
            return;
        }
        // Over a private tab, which no extension is given anything of: nothing opens.
        if self.current().and_then(|p| self.tab(&p, |t| t.private)).unwrap_or(false) {
            return;
        }
        let Some(path) = self.ext(id, |e| e.side_panel["default_path"].as_str().or(e.side_panel["path"].as_str()).map(String::from)).flatten() else { return };
        let view = self.ext_view(id, "side");
        view.set_size_request(320, -1);
        view.load_uri(&self.ext_resolve(id, &path));
        let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close Side Panel").css_classes(["flat"]).build();
        let b = self.clone();
        close.connect_clicked(move |_| {
            b.side_panel.set_visible(false);
            b.side_panel.set_child(gtk::Widget::NONE);
        });
        let header = adw::HeaderBar::builder().show_end_title_buttons(false).show_start_title_buttons(false).title_widget(&gtk::Label::builder().label(self.ext(id, |e| e.name.clone()).unwrap_or_default()).css_classes(["heading"]).build()).build();
        header.pack_end(&close);
        let bars = adw::ToolbarView::new();
        bars.add_top_bar(&header);
        bars.set_content(Some(&view));
        self.side_panel.set_child(Some(&bars));
        self.side_panel.set_visible(true);
    }

    // ---- The context menu's extension items

    pub fn ext_context_menu(self: &Rc<Self>, view: &webkit::WebView, menu: &webkit::ContextMenu, hit: &webkit::HitTestResult) {
        // Not in a private tab: no extension is there.
        if self.page_of_view(view).and_then(|p| self.tab(&p, |t| t.private)) == Some(true) {
            return;
        }
        let mut contexts = vec!["all"];
        if hit.context_is_link() {
            contexts.push("link");
        }
        if hit.context_is_image() {
            contexts.push("image");
        }
        if hit.context_is_media() {
            contexts.extend(["video", "audio"]);
        }
        if hit.context_is_editable() {
            contexts.push("editable");
        }
        if hit.context_is_selection() {
            contexts.push("selection");
        }
        if !hit.context_is_link() && !hit.context_is_image() && !hit.context_is_media() && !hit.context_is_editable() && !hit.context_is_selection() {
            contexts.push("page");
        }
        let url = view.uri().map(|u| u.to_string()).unwrap_or_default();
        let info = json!({
            "pageUrl": url,
            "linkUrl": hit.link_uri().map(|u| u.to_string()),
            "srcUrl": hit.image_uri().or(hit.media_uri()).map(|u| u.to_string()),
            "mediaType": if hit.context_is_image() { json!("image") } else if hit.context_is_media() { json!("video") } else { Value::Null },
            "editable": hit.context_is_editable(),
            "frameId": 0,
        });
        let Some(action) = self.window.lookup_action("ext-menu") else { return };
        let groups: Vec<(String, String, Vec<Value>)> = self.exts.borrow().iter().filter(|e| e.info.enabled && !e.menus.is_empty()).map(|e| (e.info.id.clone(), e.name.clone(), e.menus.clone())).collect();
        let mut first = true;
        for (id, name, items) in groups {
            let shown = |item: &Value| {
                let wanted = strings(&item["contexts"]);
                let wanted: Vec<String> = if wanted.is_empty() { vec!["page".into()] } else { wanted };
                let patterns = strings(&item["documentUrlPatterns"]);
                item["visible"] != false && wanted.iter().any(|c| contexts.contains(&c.as_str())) && (patterns.is_empty() || patterns.iter().any(|p| matches(p, &url)))
            };
            let make = |item: &Value| -> webkit::ContextMenuItem {
                if item["type"] == "separator" {
                    return webkit::ContextMenuItem::new_separator();
                }
                let selection_title = item["title"].as_str().unwrap_or("").replace("%s", "…");
                let target = json!({"id": id, "item": item["id"], "info": info, "checked": item["checked"]}).to_string();
                let entry = webkit::ContextMenuItem::from_gaction(&action, &selection_title, Some(&target.to_variant()));
                entry
            };
            let top: Vec<&Value> = items.iter().filter(|i| i["parentId"].is_null() && shown(i)).collect();
            if top.is_empty() {
                continue;
            }
            if first {
                menu.append(&webkit::ContextMenuItem::new_separator());
                first = false;
            }
            let children_of = |parent: &Value| -> Vec<&Value> { items.iter().filter(|i| i["parentId"] == *parent && shown(i)).collect() };
            let build = |item: &Value| -> webkit::ContextMenuItem {
                let children = children_of(&item["id"]);
                if children.is_empty() {
                    return make(item);
                }
                let sub = webkit::ContextMenu::new();
                for child in children {
                    sub.append(&make(child));
                }
                webkit::ContextMenuItem::with_submenu(item["title"].as_str().unwrap_or(""), &sub)
            };
            if top.len() == 1 {
                menu.append(&build(top[0]));
            } else {
                // More than one: under the extension's name, as Chrome groups them.
                let sub = webkit::ContextMenu::new();
                for item in top {
                    sub.append(&build(item));
                }
                menu.append(&webkit::ContextMenuItem::with_submenu(&name, &sub));
            }
        }
    }

    pub fn ext_menu_clicked(self: &Rc<Self>, target: &str) {
        let Ok(said) = serde_json::from_str::<Value>(target) else { return };
        let id = said["id"].as_str().unwrap_or("").to_string();
        let mut info = said["info"].clone();
        info["menuItemId"] = said["item"].clone();
        let item_id = said["item"].clone();
        if let Some(checked) = said["checked"].as_bool() {
            info["wasChecked"] = json!(checked);
            info["checked"] = json!(!checked);
            self.ext(&id, |e| {
                if let Some(item) = e.menus.iter_mut().find(|m| m["id"] == item_id) {
                    item["checked"] = json!(!checked);
                }
            });
        }
        self.ext_invoked(&id);
        let tab = self.current().and_then(|p| self.ext_tab(&id, &p));
        let Some(view) = self.current_view() else {
            return self.ext_emit(Some(&id), "contextMenus.onClicked", json!([info, tab]), false);
        };
        // The selection is read from the page when the item is chosen.
        let b = self.clone();
        view.evaluate_javascript("String(window.getSelection())", None, None, NO_CANCEL, move |text| {
            if let Ok(text) = text {
                let text = text.to_str().to_string();
                if !text.is_empty() {
                    info["selectionText"] = json!(text);
                }
            }
            b.ext_emit(Some(&id), "contextMenus.onClicked", json!([info, tab]), false);
        });
    }

    pub fn ext_notification(self: &Rc<Self>, target: &str) {
        let mut parts = target.splitn(3, '/');
        let (Some(id), Some(nid), Some(button)) = (parts.next(), parts.next(), parts.next()) else { return };
        match button.parse::<i32>() {
            Ok(i) if i >= 0 => self.ext_emit(Some(id), "notifications.onButtonClicked", json!([nid, i]), false),
            _ => self.ext_emit(Some(id), "notifications.onClicked", json!([nid]), false),
        }
        self.window.present();
    }

    // ---- Events from the tabs

    pub fn ext_tab_event(&self, page: &adw::TabPage, event: &str, extra: Value) {
        if self.exts.borrow().iter().all(|e| !e.info.enabled) {
            return;
        }
        let Some((id, private)) = self.tab(page, |t| (t.id, t.private)) else { return };
        if private {
            return;
        }
        let exts: Vec<(String, bool)> = self.exts.borrow().iter().filter(|e| e.info.enabled).map(|e| (e.info.id.clone(), e.has("webNavigation"))).collect();
        for (ext, navigation) in exts {
            // Each hears what it may see (ext_tab): webNavigation with its permission, a tab's
            // address and title with "tabs" or the site, an update of nothing else not at all.
            let Some(tab) = self.ext_tab(&ext, page) else { return };
            let args = match event {
                "tabs.onUpdated" => {
                    let mut change = extra.clone();
                    if tab.get("url").is_none() {
                        blank_tab(&mut change);
                    }
                    if change.as_object().is_some_and(|c| c.is_empty()) {
                        continue;
                    }
                    json!([id, change, tab])
                }
                "tabs.onActivated" => json!([{"tabId": id, "windowId": 1}]),
                "tabs.onRemoved" => json!([id, {"windowId": 1, "isWindowClosing": false}]),
                "tabs.onCreated" => json!([tab]),
                _ if !navigation => continue,
                _ => {
                    // webNavigation: what happened to the tab's page, with the extension's details.
                    let mut details = json!({"tabId": id, "url": self.url(page), "frameId": 0, "parentFrameId": -1, "timeStamp": glib::real_time() as f64 / 1000.0, "processId": 0, "documentLifecycle": "active", "frameType": "outermost_frame"});
                    if let Some(extra) = extra.as_object() {
                        if let Some(d) = details.as_object_mut() {
                            d.extend(extra.clone());
                        }
                    }
                    json!([details])
                }
            };
            self.ext_emit(Some(&ext), event, args, false);
        }
    }

    /// A tab's page loading, as tabs.onUpdated and webNavigation tell it.
    pub fn ext_load_event(&self, page: &adw::TabPage, view: &webkit::WebView, event: webkit::LoadEvent) {
        let url = view.uri().map(|u| u.to_string()).unwrap_or_default();
        match event {
            webkit::LoadEvent::Started => self.ext_tab_event(page, "webNavigation.onBeforeNavigate", json!({"url": url})),
            webkit::LoadEvent::Committed => {
                self.ext_ports_gone(view);
                self.ext_tab_event(page, "webNavigation.onCommitted", json!({"url": url, "transitionType": "link", "transitionQualifiers": []}));
                self.ext_tab_event(page, "tabs.onUpdated", json!({"status": "loading", "url": url}));
                self.devtools_navigated(page, &url);
            }
            webkit::LoadEvent::Finished => {
                self.ext_tab_event(page, "webNavigation.onDOMContentLoaded", json!({"url": url}));
                self.ext_tab_event(page, "webNavigation.onCompleted", json!({"url": url}));
                self.ext_tab_event(page, "tabs.onUpdated", json!({"status": "complete"}));
                if self.current().as_ref() == Some(page) {
                    self.ext_store_page();
                }
            }
            _ => {}
        }
    }

    /// The page in a tab gone, left for another, closed or its process ended: the ports it held, a
    /// website's or a content script's, closed for the extension, as Chrome's port.onDisconnect.
    pub fn ext_ports_gone(&self, view: &webkit::WebView) {
        let gone = |v: &glib::WeakRef<webkit::WebView>| v.upgrade().is_none_or(|v| v == *view);
        let mut ports: Vec<(String, String)> = WEB_PORTS.with_borrow_mut(|p| p.extract_if(|_, w| gone(&w.view)).map(|(k, w)| (w.ext, k)).collect());
        ports.extend(TAB_PORTS.with_borrow_mut(|p| p.extract_if(|_, (_, v)| gone(v)).map(|(k, (ext, _))| (ext, k)).collect::<Vec<_>>()));
        for (ext, port) in ports {
            self.ext_emit(Some(&ext), "port.disconnect", json!([port]), true);
        }
    }

    /// A tab closed: its state is already gone, so only its id is told.
    pub fn ext_tab_removed(&self, id: u32, view: Option<&webkit::WebView>, private: bool) {
        if let Some(view) = view {
            self.ext_ports_gone(view);
            if let Some(content) = view.user_content_manager() {
                self.ext_forget(&content);
            }
        }
        for e in self.exts.borrow_mut().iter_mut() {
            e.action.tab.remove(&id);
        }
        // A private tab was never theirs to hear of.
        if private {
            return;
        }
        self.ext_emit(None, "tabs.onRemoved", json!([id, {"windowId": 1, "isWindowClosing": false}]), false);
    }

    /// The tab in front changed: its badges, and whether it is a Web Store page.
    pub fn ext_tab_selected(self: &Rc<Self>, page: &adw::TabPage) {
        if !self.exts.borrow().is_empty() {
            self.ext_tab_event(page, "tabs.onActivated", Value::Null);
            self.ext_toolbar();
        }
        self.ext_store_page();
        self.devtools_follow();
    }

    /// The Web Store's page for an extension says Add to Search.
    pub fn ext_store_page(&self) {
        let url = self.current_url();
        let on_store = url.starts_with("https://chromewebstore.google.com/detail/") || url.starts_with("https://chrome.google.com/webstore/detail/");
        let id = crx::store_id(&url).filter(|_| on_store);
        let added = id.as_ref().is_some_and(|id| self.ext(id, |_| ()).is_some());
        self.store_banner.set_revealed(id.is_some() && !added);
    }

    // ---- Manage Extensions

    pub fn ext_manage(self: &Rc<Self>) {
        let page = adw::PreferencesPage::new();
        let add = adw::PreferencesGroup::builder().title("Add from the Chrome Web Store").description("Paste an extension's page from the Chrome Web Store, or its id.").build();
        let entry = adw::EntryRow::builder().title("Chrome Web Store link or id").show_apply_button(true).build();
        let b = self.clone();
        entry.connect_apply(move |entry| match crx::store_id(&entry.text()) {
            Some(id) => {
                entry.set_text("");
                b.ext_install_from_store(&id);
            }
            None => b.toast("That is not a Chrome Web Store extension link"),
        });
        add.add(&entry);
        let store = adw::ActionRow::builder().title("Open the Chrome Web Store").activatable(true).build();
        store.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
        store.set_action_name(Some("win.web-store"));
        add.add(&store);
        let unpacked = adw::ActionRow::builder().title("Load Unpacked…").subtitle("An extension's folder, as Chrome's developer mode loads it").activatable(true).build();
        unpacked.set_action_name(Some("win.load-unpacked"));
        add.add(&unpacked);
        page.add(&add);

        let installed = adw::PreferencesGroup::builder().title("Installed").build();
        let list: Vec<(String, String, String, bool, bool, bool, Option<gdk::Texture>, Option<String>)> = self.exts.borrow().iter().map(|e| (e.info.id.clone(), e.name.clone(), e.version(), e.info.enabled, e.info.path.is_some(), e.options_page().is_some(), e.action.icon.clone(), e.error.clone())).collect();
        if list.is_empty() {
            installed.add(&adw::ActionRow::builder().title("No extensions yet").build());
        }
        for (id, name, version, enabled, unpacked, options, icon, error) in list {
            let subtitle = match (&error, unpacked) {
                (Some(e), _) => format!("{version} · {e}"),
                (None, true) => format!("{version} · Unpacked"),
                (None, false) => version,
            };
            let row = adw::ActionRow::builder().title(&name).subtitle(&subtitle).use_markup(false).build();
            let image = match &icon {
                Some(t) => gtk::Image::from_paintable(Some(t)),
                None => gtk::Image::from_icon_name("application-x-addon-symbolic"),
            };
            image.set_pixel_size(32);
            row.add_prefix(&image);
            let small = |icon: &str, tip: &str| gtk::Button::builder().icon_name(icon).tooltip_text(tip).valign(gtk::Align::Center).css_classes(["flat"]).build();
            if options {
                let button = small("emblem-system-symbolic", "Options");
                button.set_action_name(Some("win.ext-do"));
                button.set_action_target_value(Some(&format!("options/{id}").to_variant()));
                row.add_suffix(&button);
            }
            if unpacked {
                let button = small("view-refresh-symbolic", "Reload");
                button.set_action_name(Some("win.ext-do"));
                button.set_action_target_value(Some(&format!("reload/{id}").to_variant()));
                row.add_suffix(&button);
            }
            let remove = small("user-trash-symbolic", "Remove");
            remove.set_action_name(Some("win.ext-do"));
            remove.set_action_target_value(Some(&format!("remove/{id}").to_variant()));
            row.add_suffix(&remove);
            let switch = gtk::Switch::builder().active(enabled).valign(gtk::Align::Center).tooltip_text("On").build();
            let (b, ext_id) = (self.clone(), id.clone());
            switch.connect_active_notify(move |s| b.ext_set_enabled(&ext_id, s.is_active()));
            row.add_suffix(&switch);
            installed.add(&row);
        }
        page.add(&installed);
        let dialog = adw::PreferencesDialog::builder().title("Extensions").build();
        dialog.add(&page);
        dialog.present(Some(&self.window));
    }

    pub fn ext_open_store(self: &Rc<Self>) {
        self.open(WEB_STORE);
    }
}

/// Page code that adds a stylesheet, or takes the one with the same text away.
fn css_code(css: &str, insert: bool) -> String {
    let css = json!(css);
    if insert {
        format!("(()=>{{const s=document.createElement('style');s.dataset.searchExt={css};s.textContent={css};(document.head||document.documentElement).append(s)}})()")
    } else {
        format!("document.querySelectorAll('style').forEach(s=>{{if(s.dataset.searchExt==={css})s.remove()}})")
    }
}

fn color_of(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Array(rgba) if rgba.len() >= 3 => Some(format!("rgba({},{},{},{})", rgba[0], rgba[1], rgba[2], rgba.get(3).and_then(|a| a.as_f64()).map_or(1.0, |a| a / 255.0))),
        _ => None,
    }
}

/// What a permission lets an extension do, in words; empty for what needs no asking.
pub fn describe_permission(permission: &str) -> String {
    match permission {
        "tabs" | "webNavigation" => "Read your browsing history".into(),
        "history" | "topSites" => "Read and change your browsing history".into(),
        "bookmarks" => "Read and change your bookmarks".into(),
        "downloads" => "Manage your downloads".into(),
        "cookies" => "Read and change cookies".into(),
        "nativeMessaging" => "Talk to programs on this computer".into(),
        "notifications" => "Show notifications".into(),
        "clipboardRead" => "Read what you copy".into(),
        "clipboardWrite" => "Change what you copy".into(),
        "management" => "Manage your other extensions".into(),
        "privacy" => "Change privacy settings".into(),
        "proxy" => "Change proxy settings".into(),
        "browsingData" => "Clear your browsing data".into(),
        "declarativeNetRequest" | "declarativeNetRequestWithHostAccess" => "Block content on any page".into(),
        "webRequest" | "webRequestBlocking" => "Watch your requests to sites".into(),
        "userScripts" => "Run user scripts on pages".into(),
        "geolocation" => "Know your location".into(),
        "tts" | "ttsEngine" => "Read text aloud".into(),
        "contentSettings" => "Change site settings".into(),
        "debugger" => "Debug pages (not available in Search)".into(),
        p if p.contains("://") || p == "<all_urls>" => format!("Reach {p}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_gates() {
        assert_eq!(gate("history.search"), Some(&["history"][..]));
        assert_eq!(gate("bookmarks.getTree"), Some(&["bookmarks"][..]));
        assert_eq!(gate("downloads.open"), Some(&["downloads"][..]));
        assert_eq!(gate("sessions.getRecentlyClosed"), Some(&["sessions"][..]));
        assert_eq!(gate("topSites.get"), Some(&["topSites"][..]));
        assert_eq!(gate("browsingData.removeCookies"), Some(&["browsingData"][..]));
        assert_eq!(gate("userScripts.register"), Some(&["userScripts"][..]));
        assert_eq!(gate("scripting.executeScript"), Some(&["scripting"][..]));
        assert_eq!(gate("cookies.getAll"), Some(&["cookies"][..]));
        assert_eq!(gate("fontSettings.getFontList"), Some(&["fontSettings"][..]));
        assert_eq!(gate("menus.create"), Some(&["contextMenus", "menus"][..]));
        assert_eq!(gate("dnr.update"), Some(&["declarativeNetRequest", "declarativeNetRequestWithHostAccess"][..]));
        assert_eq!(gate("tabs.group"), Some(&["tabGroups"][..]));
        assert_eq!(gate("management.getAll"), Some(&["management"][..]));
        for free in ["tabs.query", "tabs.create", "windows.getAll", "runtime.sendMessage", "permissions.request", "action.set", "management.getSelf", "commands.getAll"] {
            assert_eq!(gate(free), None, "{free}");
        }
        // Left out of its places: what it names neither as a permission nor an optional one.
        let manifest = json!({"permissions": ["storage", "tabs", "contextMenus"], "optional_permissions": ["history"]});
        let gone = absent(&manifest);
        for name in ["bookmarks", "downloads", "cookies", "scripting", "fontSettings", "system.cpu", "idle"] {
            assert!(gone.contains(&name), "{name}");
        }
        for name in ["storage", "history", "contextMenus", "menus"] {
            assert!(!gone.contains(&name), "{name}");
        }
    }

    #[test]
    fn tabs_go_nowhere_scripted() {
        for bad in ["javascript:alert(1)", "JavaScript:alert(1)", "  javascript:void 0", "java\tscript:x", "jav\nascript:x", "\u{1}javascript:x", "file:///etc/passwd", "FILE:///home"] {
            assert!(may_open(bad).is_err(), "{bad:?}");
        }
        assert_eq!(may_open("javascript:x"), Err("Cannot navigate to a javascript: URL.".to_string()));
        for good in ["https://example.com/", "chrome-extension://abc/page.html", "about:blank", "", "data:text/html,hi", "http://localhost:8900/"] {
            assert!(may_open(good).is_ok(), "{good:?}");
        }
    }

    #[test]
    fn permission_requests() {
        let manifest = json!({"permissions": ["storage"], "optional_permissions": ["history"], "optional_host_permissions": ["https://*.example.com/*"]});
        assert!(requestable(&manifest, &json!({"permissions": ["history"]})).is_ok());
        assert!(requestable(&manifest, &json!({"origins": ["https://a.example.com/*"]})).is_ok());
        assert_eq!(requestable(&manifest, &json!({"permissions": ["bookmarks"]})), Err("Only permissions specified in the manifest may be requested.".to_string()));
        assert!(requestable(&manifest, &json!({"origins": ["https://other.org/*"]})).is_err());
        assert!(requestable(&manifest, &json!({"origins": ["<all_urls>"]})).is_err());
        // What Reload asks about, and a manifest held to what was agreed.
        let mut grown = json!({"permissions": ["storage", "history", "https://a.org/*"], "host_permissions": ["<all_urls>"], "content_scripts": [{"matches": ["https://b.org/*"]}, {"matches": ["https://c.org/*"]}]});
        assert_eq!(asks(&grown), ["<all_urls>", "history", "https://a.org/*", "https://b.org/*", "https://c.org/*", "storage"]);
        held_to(&mut grown, &["storage".into(), "https://b.org/*".into()]);
        assert_eq!(grown["permissions"], json!(["storage"]));
        assert_eq!(grown["host_permissions"], json!([]));
        assert_eq!(grown["content_scripts"], json!([{"matches": ["https://b.org/*"]}]));
    }

    #[test]
    fn hidden_tab_fields_and_page_policy() {
        let mut tab = json!({"id": 3, "url": "https://a.org/", "pendingUrl": null, "title": "A", "favIconUrl": null, "active": true});
        blank_tab(&mut tab);
        assert_eq!(tab, json!({"id": 3, "active": true}));
        assert_eq!(page_policy(&json!({"manifest_version": 3}), "popup.html"), MINIMUM_POLICY);
        assert_eq!(page_policy(&json!({"manifest_version": 3, "content_security_policy": {"extension_pages": "script-src 'self' 'unsafe-eval'"}}), "popup.html"), format!("script-src 'self' 'unsafe-eval', {MINIMUM_POLICY}"));
        assert_eq!(page_policy(&json!({"manifest_version": 2, "content_security_policy": "script-src 'self'"}), "popup.html"), "script-src 'self'");
        assert!(page_policy(&json!({"manifest_version": 3, "sandbox": {"pages": ["sandbox.html"]}}), "sandbox.html").starts_with("sandbox "));
    }

    #[test]
    fn match_patterns() {
        assert!(matches("<all_urls>", "https://example.com/x"));
        assert!(matches("*://*.example.com/*", "https://a.example.com/x"));
        assert!(matches("*://*.example.com/*", "http://example.com/"));
        assert!(!matches("*://*.example.com/*", "https://badexample.com/"));
        assert!(matches("https://example.com/a/*", "https://example.com/a/b"));
        assert!(!matches("https://example.com/a/*", "https://example.com/b"));
        assert!(!matches("*://*/*", "file:///etc/passwd"));
        assert!(matches("file:///*", "file:///etc/passwd"));
        // Every page is web pages, never this computer's files, nor an empty list WebKit takes for all.
        assert!(!matches("<all_urls>", "file:///etc/passwd"));
        let every = ["http://*/*", "https://*/*"];
        assert_eq!(patterns(&["<all_urls>".to_string()]), every);
        assert_eq!(patterns(&["*://*/*".to_string(), "https://a.org/*".to_string()]), ["https://a.org/*", every[0], every[1]]);
        // A port named is that port; none named, or a `*` host, any.
        assert!(matches("http://127.0.0.1:8894/*", "http://127.0.0.1:8894/page.html"));
        assert!(!matches("http://127.0.0.1:8894/*", "http://127.0.0.1:8895/page.html"));
        assert!(matches("http://127.0.0.1/*", "http://127.0.0.1:8895/page.html"));
        assert!(matches("http://*:8894/*", "http://127.0.0.1:8895/"));
        assert!(matches("https://example.com:443/*", "https://example.com/x"));
        assert!(matches("http://[::1]:8894/*", "http://[::1]:8894/x"));
    }

    #[test]
    fn ported_patterns() {
        // WebKit compares hosts without ports: a pattern with one is given without it...
        assert_eq!(webkit_pattern("http://127.0.0.1:8894/*").as_deref(), Some("http://127.0.0.1/*"));
        assert_eq!(webkit_pattern("https://*.example.com/a/*").as_deref(), Some("https://*.example.com/a/*"));
        assert_eq!(webkit_pattern("file:///home/*").as_deref(), Some("file:///home/*"));
        // ...and its script checks the address, port and all.
        let list = vec!["http://127.0.0.1:8894/*".to_string(), "*://*.example.com/a/*".to_string()];
        let script = guarded("go()", &list);
        assert!(script.starts_with("if (") && script.ends_with("go()\n}"));
        let re = |p: &str| href_regex(p).unwrap();
        assert_eq!(re("http://127.0.0.1:8894/*"), r"^http://127\.0\.0\.1:8894/.*$");
        assert_eq!(re("*://*.example.com/a/*"), r"^https?://([^/:]*\.)?example\.com(:\d+)?/a/.*$");
        assert_eq!(re("http://*:8894/*"), r"^http://[^/]*(:\d+)?/.*$");
        // No port named, or every page: as before.
        assert_eq!(guarded("go()", &["https://example.com/*".to_string()]), "go()");
        assert_eq!(guarded("go()", &["<all_urls>".to_string(), "http://h:1/*".to_string()]), "go()");
        // A sheet for a port is the script's to put on; one for none, WebKit's.
        assert!(ported(&list) && !ported(&["https://example.com/*".to_string()]));
        assert!(sheet_script("h1{color:\"red\"}").contains(r#"replaceSync("h1{color:\"red\"}")"#));
    }

    #[test]
    fn comments_in_manifests() {
        let text = "{\n // a comment\n \"name\": \"a // not a comment\", /* block */ \"v\": 1 }";
        let value: Value = serde_json::from_str(&strip_comments(text)).unwrap();
        assert_eq!(value["name"], "a // not a comment");
        assert_eq!(value["v"], 1);
    }

    #[test]
    fn accelerators() {
        assert_eq!(accelerator("Ctrl+Shift+Y").as_deref(), Some("<Control><Shift>y"));
        assert_eq!(accelerator("Alt+Comma").as_deref(), Some("<Alt>comma"));
        assert_eq!(accelerator("MacCtrl+F2").as_deref(), Some("<Control>F2"));
        assert_eq!(accelerator("Ctrl+Nope"), None);
    }

    #[test]
    fn rules_become_content_blockers() {
        let rules = vec![
            json!({"id": 1, "priority": 1, "action": {"type": "block"}, "condition": {"urlFilter": "||ads.example.com^", "resourceTypes": ["script", "image"]}}),
            json!({"id": 2, "priority": 2, "action": {"type": "allow"}, "condition": {"urlFilter": "||ads.example.com/ok", "initiatorDomains": ["good.com"]}}),
            json!({"id": 3, "action": {"type": "redirect"}, "condition": {"urlFilter": "x"}}),
            json!({"id": 4, "action": {"type": "block"}, "condition": {"regexFilter": "a|b"}}),
            json!({"id": 5, "action": {"type": "upgradeScheme"}, "condition": {"requestDomains": ["plain.com"]}}),
        ];
        let out = content_rules(&rules);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0]["action"]["type"], "block");
        assert_eq!(out[0]["trigger"]["resource-type"], json!(["image", "script"]));
        let filter = out[0]["trigger"]["url-filter"].as_str().unwrap();
        assert!(filter.contains("ads\\.example\\.com"));
        assert_eq!(out[1]["action"]["type"], "make-https");
        assert_eq!(out[2]["action"]["type"], "ignore-previous-rules");
        assert_eq!(out[2]["trigger"]["if-domain"], json!(["*good.com"]));
    }

    #[test]
    fn html_gets_the_api_first() {
        assert_eq!(with_api("<!DOCTYPE html><p>x"), "<!DOCTYPE html><script src=\"/_search/api.js\"></script><p>x");
        assert_eq!(with_api("<p>x"), "<script src=\"/_search/api.js\"></script><p>x");
    }

    #[test]
    fn icons_by_size() {
        let icons = json!({"16": "a.png", "48": "b.png", "128": "c.png"});
        assert_eq!(icon_path(&icons, 32).as_deref(), Some("b.png"));
        assert_eq!(icon_path(&icons, 256).as_deref(), Some("c.png"));
        assert_eq!(icon_path(&json!("x.png"), 16).as_deref(), Some("x.png"));
    }
}
