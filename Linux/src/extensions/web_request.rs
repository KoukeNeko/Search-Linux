//! chrome.webRequest. WebKitGTK tells the UI process of a page's requests only once they are on
//! their way (resource-load-started), and the page's web process before they go (send-request),
//! so Search puts a small web process extension in every page's process (web_request.c, built by
//! build.rs and kept in the binary): it says each http(s) request of a tab here, and while a
//! listener may block, the request waits for the answer. onBeforeRequest, onBeforeSendHeaders and
//! onSendHeaders come from that, with the redirects; the response's events from the WebKitWebResource
//! WebKit gives the view. A listener is told only of a request its filter takes, in a tab that is
//! not private, at an address the extension was granted; never of the Web Store's or of an
//! extension's page in a tab.
//! As in Chrome, blocking is for a Manifest V2 extension with webRequestBlocking (an MV3 one would
//! need to be installed by policy); the Mac's WebKit lets none block.

use super::*;
use glib::prelude::ToVariant;

const WEB_PROCESS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/web_request.so"));

/// A listener as its page's ext_api.js says it: its event, filter and options.
#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct Listener {
    id: u64,
    event: String,
    urls: Vec<String>,
    types: Option<Vec<String>>,
    tab_id: Option<i64>,
    window_id: Option<i64>,
    spec: Vec<String>,
}

/// One of an extension's pages (its background, a popup) and its listeners.
struct Place {
    ext: String,
    view: glib::WeakRef<webkit::WebView>,
    listeners: Vec<Listener>,
    /// The extension may block: MV2 with webRequestBlocking.
    blocking: bool,
}

/// A request a tab's web process said before WebKit gave its resource, or the other way round.
enum Flying {
    Said(Value),
    Started(webkit::WebResource),
}

thread_local! {
    static PLACES: RefCell<Vec<Place>> = RefCell::default();
    /// By tab and address.
    static FLYING: RefCell<HashMap<(u32, String), Flying>> = RefCell::default();
    /// The request ids of requests under way, by tab and address, kept through their redirects.
    static IDS: RefCell<HashMap<(u32, String), String>> = RefCell::default();
    static NEXT: Cell<u64> = const { Cell::new(0) };
    /// The ids of requests a listener cancelled, for onErrorOccurred.
    static BLOCKED: RefCell<HashSet<String>> = RefCell::default();
    /// What the web processes were last told: (anyone listens, a listener may block, Sec-GPC).
    static TOLD: Cell<(bool, bool, bool)> = const { Cell::new((false, false, false)) };
    /// Where each tab the device toolbar throttles is going (devices.rs), and its throttling: a
    /// page made for it in a new process takes it from its first request.
    static NAVIGATIONS: RefCell<Vec<Going>> = const { RefCell::new(Vec::new()) };
    /// Your lists' `$removeparam` filters (filters.rs), and what the web processes were told of
    /// them: the filters while the block list is on, and the sites it is off for.
    static STRIPS: RefCell<Vec<crate::filters::Strip>> = const { RefCell::new(Vec::new()) };
    static STRIPS_TOLD: RefCell<(Vec<crate::filters::Strip>, Vec<String>)> = const { RefCell::new((Vec::new(), Vec::new())) };
}

/// A throttled tab's view, where it is going, the latency, offline.
type Going = (glib::WeakRef<webkit::WebView>, String, u32, bool);

/// What the web processes are told, as web_request.c reads it.
fn told() -> glib::Variant {
    let (watching, blocking, gpc) = TOLD.get();
    let going: Vec<(String, u32, bool)> = NAVIGATIONS.with_borrow(|all| all.iter().filter(|n| n.0.upgrade().is_some()).map(|n| (n.1.clone(), n.2, n.3)).collect());
    let (strips, paused) = STRIPS_TOLD.with_borrow(Clone::clone);
    (watching, blocking, gpc, going, strips, paused).to_variant()
}

/// Whether `l` hears `event` for a request of `kind` to `url` in tab `tab`.
fn hears(l: &Listener, event: &str, url: &str, kind: &str, tab: i64) -> bool {
    l.event == event
        && l.urls.iter().any(|p| matches(p, url))
        && l.types.as_ref().is_none_or(|t| t.iter().any(|t| t == kind))
        && l.tab_id.is_none_or(|t| t == tab)
        && l.window_id.is_none_or(|w| w == 1 || w == -2)
}

/// A request's resource type, from the Sec-Fetch-Dest WebKit sends; the main frame is the address
/// the tab is loading.
fn kind_of(headers: &[(String, String)], main: bool) -> &'static str {
    let dest = headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("Sec-Fetch-Dest")).map_or("", |(_, v)| v.as_str());
    match dest {
        "document" if main => "main_frame",
        "document" | "iframe" | "frame" => "sub_frame",
        "image" => "image",
        "script" | "worker" | "sharedworker" | "serviceworker" | "audioworklet" | "paintworklet" => "script",
        "style" => "stylesheet",
        "font" => "font",
        "audio" | "video" | "track" => "media",
        "object" | "embed" => "object",
        "report" => "csp_report",
        "empty" => "xmlhttprequest",
        _ if main => "main_frame",
        _ => "other",
    }
}

/// What blocking listeners answered, together: a cancel wins, then the first redirect, then the last headers.
fn merged(answers: Vec<Value>) -> Value {
    let mut all = json!({});
    for a in answers {
        if a["cancel"] == true {
            all["cancel"] = json!(true);
        }
        if all["redirectUrl"].is_null() && a["redirectUrl"].is_string() {
            all["redirectUrl"] = a["redirectUrl"].clone();
        }
        if a["requestHeaders"].is_array() {
            all["requestHeaders"] = a["requestHeaders"].clone();
        }
    }
    all
}

/// Puts the web process extension where WebKit loads it from for the pages' context; it also
/// sends Global Privacy Control's Sec-GPC header while `gpc` is on.
pub fn install(context: &webkit::WebContext, gpc: bool) {
    if WEB_PROCESS.is_empty() {
        return;
    }
    let dir = store::cache_dir().join("web-process");
    let file = dir.join("web_request.so");
    if std::fs::read(&file).ok().as_deref() != Some(WEB_PROCESS) {
        let part = dir.join("web_request.part");
        if std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&part, WEB_PROCESS)).and_then(|_| std::fs::rename(&part, &file)).is_err() {
            eprintln!("search: the web process extension could not be written to {}", dir.display());
            return;
        }
    }
    context.set_web_process_extensions_directory(&dir.to_string_lossy());
    TOLD.set((false, false, gpc));
    context.set_web_process_extensions_initialization_user_data(&told());
}

/// A request's headers as webRequest gives them.
fn header_list(headers: &[(String, String)]) -> Value {
    Value::Array(headers.iter().map(|(n, v)| json!({"name": n, "value": v})).collect())
}

fn response_headers(response: &webkit::URIResponse) -> Value {
    let mut list = Vec::new();
    if let Some(headers) = response.http_headers() {
        headers.foreach(|n, v| list.push(json!({"name": n, "value": v})));
    }
    Value::Array(list)
}

impl Browser {
    /// An extension page's listeners, as its ext_api.js says them each time they change.
    pub(super) fn wr_listen(&self, id: &str, view: Option<webkit::WebView>, list: &Value) {
        let Some(view) = view else { return };
        let listeners: Vec<Listener> = serde_json::from_value(list.clone()).unwrap_or_default();
        let blocking = self.ext(id, |e| e.has("webRequestBlocking") && e.manifest["manifest_version"] == 2).unwrap_or(false);
        PLACES.with_borrow_mut(|all| {
            all.retain(|p| p.view.upgrade().is_some_and(|v| !(p.ext == id && v == view)));
            if !listeners.is_empty() {
                all.push(Place { ext: id.to_string(), view: view.downgrade(), listeners, blocking });
            }
        });
        self.wr_tell();
    }

    /// An extension stopped: its listeners hear nothing more.
    pub(super) fn wr_forget(&self, id: &str) {
        PLACES.with_borrow_mut(|all| all.retain(|p| p.ext != id));
        self.wr_tell();
    }

    /// Tells every web process whether to say its requests, whether to wait for answers, and
    /// whether to send Sec-GPC.
    pub(crate) fn wr_tell(&self) {
        let gpc = self.settings.borrow().privacy_signal;
        let state = PLACES.with_borrow_mut(|all| {
            all.retain(|p| p.view.upgrade().is_some());
            let on: Vec<&Place> = all.iter().filter(|p| self.ext(&p.ext, |e| e.info.enabled && e.has("webRequest")).unwrap_or(false)).collect();
            (!on.is_empty(), on.iter().any(|p| p.blocking && p.listeners.iter().any(|l| l.spec.iter().any(|s| s == "blocking"))), gpc)
        });
        // A tab inspected by an extension's devtools page is watched too, for its HAR.
        let state = (state.0 || self.devtools_watching(), state.1, state.2);
        if TOLD.replace(state) == state {
            return;
        }
        self.wr_send();
    }

    /// Your `$removeparam` filters, newly read, or the block list turned on or off, for a site or
    /// all: told to the web processes when that changes what they do. None to do, nothing is looked at.
    pub(crate) fn wr_strips(&self, strips: Option<Vec<crate::filters::Strip>>) {
        if let Some(strips) = strips {
            STRIPS.replace(strips);
        }
        let s = self.settings.borrow();
        let now = (if s.shield { STRIPS.with_borrow(Clone::clone) } else { vec![] }, s.shield_paused.clone());
        drop(s);
        if STRIPS_TOLD.with_borrow(|told| *told != now) {
            STRIPS_TOLD.replace(now);
            self.wr_send();
        }
    }

    fn wr_send(&self) {
        let state = told();
        self.context.set_web_process_extensions_initialization_user_data(&state);
        self.context.send_message_to_all_extensions(&webkit::UserMessage::new("search-webrequest", Some(&state)));
    }

    /// A tab is about to load `url` with the device toolbar's throttling, (latency, offline), or
    /// with none: told to every web process before the page goes, whichever process it goes to.
    pub(crate) fn wr_navigating(&self, view: &webkit::WebView, url: &str, throttling: (u32, bool)) {
        let url = url.split('#').next().unwrap_or_default();
        let changed = NAVIGATIONS.with_borrow_mut(|all| {
            let was = all.len();
            let same = all.iter().any(|n| n.0.upgrade().as_ref() == Some(view) && n.1 == url && (n.2, n.3) == throttling);
            all.retain(|n| n.0.upgrade().is_some_and(|v| &v != view));
            if throttling != (0, false) {
                all.push((view.downgrade(), url.to_string(), throttling.0, throttling.1));
            }
            !same && (all.len() != was || throttling != (0, false))
        });
        if changed {
            self.wr_send();
        }
    }

    /// Which process a view's page is in, as (pid in its sandbox, the inode of that pid
    /// namespace, how many pages the process holds), from the page's own process
    /// (web_request.c): WebKitGTK doesn't say.
    pub(crate) fn web_process(view: &webkit::WebView, done: impl FnOnce(Option<(u32, u64, u32)>) + 'static) {
        view.send_message_to_page(&webkit::UserMessage::new("search-pid", None), crate::NO_CANCEL, move |reply| {
            done(reply.ok().and_then(|r| r.parameters()).and_then(|p| p.get::<(u32, u64, u32)>()));
        });
    }

    /// Tells the listeners of `event` whose filters take the request in `details`, and gives what
    /// the blocking ones answered together, or null when none may block.
    fn wr_fire(&self, event: &str, details: &Value, done: impl FnOnce(Value) + 'static) {
        let url = details["url"].as_str().unwrap_or("").to_string();
        let kind = details["type"].as_str().unwrap_or("other").to_string();
        let tab = details["tabId"].as_i64().unwrap_or(-1);
        let mut told: Vec<(webkit::WebView, Vec<u64>, bool)> = Vec::new();
        PLACES.with_borrow(|all| {
            for p in all {
                let Some(view) = p.view.upgrade() else { continue };
                let heard: Vec<&Listener> = p.listeners.iter().filter(|l| hears(l, event, &url, &kind, tab)).collect();
                if heard.is_empty() {
                    continue;
                }
                let allowed = self.ext(&p.ext, |e| e.info.enabled && e.has("webRequest") && host_patterns(&e.manifest).iter().chain(&e.info.granted).any(|h| matches(h, &url))).unwrap_or(false);
                if allowed {
                    let blocking = p.blocking && heard.iter().any(|l| l.spec.iter().any(|s| s == "blocking"));
                    told.push((view, heard.iter().map(|l| l.id).collect(), blocking));
                }
            }
        });
        let name = format!("webRequest.{event}");
        let waiting = told.iter().filter(|t| t.2).count();
        if waiting == 0 {
            // Said first, so that the next event comes after it.
            for (view, to, _) in told {
                self.ext_ask(vec![(view, None)], json!({"event": name, "args": [details], "to": to}), |_| {});
            }
            return done(Value::Null);
        }
        type Answers = (Vec<Value>, usize, Option<Box<dyn FnOnce(Value)>>);
        let answers: Rc<RefCell<Answers>> = Rc::new(RefCell::new((Vec::new(), waiting, Some(Box::new(done)))));
        for (view, to, blocking) in told {
            let answers = answers.clone();
            self.ext_ask(vec![(view, None)], json!({"event": name, "args": [details], "to": to}), move |answer| {
                if !blocking {
                    return;
                }
                let mut a = answers.borrow_mut();
                a.0.extend(answer);
                a.1 -= 1;
                if a.1 == 0 {
                    let all = merged(std::mem::take(&mut a.0));
                    if let Some(done) = a.2.take() {
                        drop(a);
                        done(all);
                    }
                }
            });
        }
    }

    /// A tab's web process said a request it is about to send (web_request.c): its listeners are
    /// told, and the answer goes back, (cancel, redirect, headers given, headers).
    pub fn wr_request(self: &Rc<Self>, view: &webkit::WebView, message: &webkit::UserMessage) -> bool {
        if message.name().as_deref() != Some("search-request") {
            return false;
        }
        let reply = {
            let message = message.clone();
            move |cancel: bool, redirect: &str, headers: Option<Vec<(String, String)>>| {
                let given = headers.is_some();
                message.send_reply(&webkit::UserMessage::new("search-answer", Some(&(cancel, redirect, given, headers.unwrap_or_default()).to_variant())));
            }
        };
        let said = message.parameters().and_then(|p| p.get::<(String, String, Vec<(String, String)>, String, u32)>());
        let page = self.page_of_view(view);
        let (Some((url, method, headers, from, status)), Some(page)) = (said, page) else {
            reply(false, "", None);
            return true;
        };
        let Some((tab, top, private)) = self.tab(&page, |t| (t.id, t.url.clone(), t.private)) else {
            reply(false, "", None);
            return true;
        };
        // A private tab, an extension's page in a tab, the Web Store: no extension is told of their requests.
        if private || top.starts_with(SCHEME) || PROTECTED.iter().any(|p| matches(p, &url) || matches(p, &top)) {
            reply(false, "", None);
            return true;
        }
        let main = view.uri().as_deref() == Some(url.as_str()) || (!from.is_empty() && view.uri().as_deref() == Some(from.as_str()));
        let kind = kind_of(&headers, main);
        let id = IDS.with_borrow_mut(|ids| {
            if ids.len() > 1000 {
                // shortcut: ids of requests that never finished are dropped all at once, past a thousand.
                ids.clear();
            }
            let id = ids.remove(&(tab, from.clone())).filter(|_| !from.is_empty()).unwrap_or_else(|| {
                NEXT.set(NEXT.get() + 1);
                NEXT.get().to_string()
            });
            ids.insert((tab, url.clone()), id.clone());
            id
        });
        let origin = glib::Uri::parse(&top, glib::UriFlags::NONE).ok().map(|u| match u.port() {
            -1 => format!("{}://{}", u.scheme(), u.host().unwrap_or_default()),
            port => format!("{}://{}:{port}", u.scheme(), u.host().unwrap_or_default()),
        });
        let mut details = json!({
            "requestId": id, "url": url, "method": method, "frameId": 0, "parentFrameId": if kind == "main_frame" { -1 } else { 0 },
            "tabId": tab, "type": kind, "timeStamp": glib::real_time() as f64 / 1000.0, "documentLifecycle": "active", "frameType": "outermost_frame",
        });
        if kind != "main_frame" {
            details["initiator"] = json!(origin);
        }
        if !from.is_empty() {
            let mut redirect = details.clone();
            redirect["url"] = json!(from);
            redirect["redirectUrl"] = json!(url);
            redirect["statusCode"] = json!(status);
            redirect["statusLine"] = json!(format!("HTTP/1.1 {status}"));
            redirect["fromCache"] = json!(false);
            self.wr_fire("onBeforeRedirect", &redirect, |_| {});
            redirect["requestHeaders"] = header_list(&headers);
            self.devtools_redirected(tab, &redirect);
        } else {
            // With the headers it is sent with, for DevTools' HAR; the response's events leave them out.
            let mut said = details.clone();
            said["requestHeaders"] = header_list(&headers);
            self.wr_started(tab, &url, Flying::Said(said));
        }
        let b = self.clone();
        self.wr_fire("onBeforeRequest", &details.clone(), move |answer| {
            if answer["cancel"] == true {
                BLOCKED.with_borrow_mut(|all| all.insert(id));
                return reply(true, "", None);
            }
            if let Some(to) = answer["redirectUrl"].as_str() {
                // As Chrome tells it: a redirect of its own, the same request going on.
                let mut redirect = details.clone();
                redirect["redirectUrl"] = json!(to);
                redirect["statusCode"] = json!(307);
                redirect["statusLine"] = json!("HTTP/1.1 307 Internal Redirect");
                redirect["fromCache"] = json!(false);
                b.wr_fire("onBeforeRedirect", &redirect, |_| {});
                redirect["requestHeaders"] = header_list(&headers);
                b.devtools_redirected(tab, &redirect);
                IDS.with_borrow_mut(|ids| ids.insert((tab, to.to_string()), id));
                return reply(false, to, None);
            }
            details["requestHeaders"] = header_list(&headers);
            let b2 = b.clone();
            b.wr_fire("onBeforeSendHeaders", &details.clone(), move |answer| {
                if answer["cancel"] == true {
                    BLOCKED.with_borrow_mut(|all| all.insert(id));
                    return reply(true, "", None);
                }
                let given: Option<Vec<(String, String)>> = answer["requestHeaders"].as_array().map(|list| list.iter().filter_map(|h| Some((h["name"].as_str()?.to_string(), h["value"].as_str().unwrap_or("").to_string()))).collect());
                if let Some(list) = &given {
                    details["requestHeaders"] = header_list(list);
                }
                b2.wr_fire("onSendHeaders", &details, |_| {});
                reply(false, "", given);
            });
        });
        true
    }

    /// WebKit gave the resource of a tab's request (resource-load-started).
    pub fn wr_resource(self: &Rc<Self>, page: &adw::TabPage, resource: &webkit::WebResource, request: &webkit::URIRequest) {
        if !TOLD.get().0 {
            return;
        }
        // Not a private tab's (wr_request).
        let (Some(tab), Some(url)) = (self.tab(page, |t| (!t.private).then_some(t.id)).flatten(), request.uri()) else { return };
        self.wr_started(tab, &url, Flying::Started(resource.clone()));
    }

    /// The two halves of a request, met: its response's events are told from its resource.
    fn wr_started(self: &Rc<Self>, tab: u32, url: &str, half: Flying) {
        let other = FLYING.with_borrow_mut(|all| {
            if all.len() > 500 {
                // shortcut: halves that never met are dropped all at once, past five hundred.
                all.clear();
            }
            match (all.remove(&(tab, url.to_string())), half) {
                (Some(Flying::Said(d)), Flying::Started(r)) | (Some(Flying::Started(r)), Flying::Said(d)) => Some((d, r)),
                (_, half) => {
                    all.insert((tab, url.to_string()), half);
                    None
                }
            }
        });
        let Some((details, resource)) = other else { return };
        let (b, ended, answered) = (Rc::downgrade(self), Cell::new(false), Cell::new(0.0));
        let tell = move |resource: &webkit::WebResource, events: &[&str], error: Option<&glib::Error>| {
            // WebKit says a failed resource finished too.
            let Some(b) = b.upgrade().filter(|_| !ended.get()) else { return };
            let mut d = details.clone();
            let sent = d.as_object_mut().and_then(|d| d.remove("requestHeaders"));
            let url = resource.uri().map(|u| u.to_string()).unwrap_or_default();
            if let Some(id) = IDS.with_borrow(|ids| ids.get(&(tab, url.clone())).cloned()) {
                d["requestId"] = json!(id);
            }
            let now = glib::real_time() as f64 / 1000.0;
            d["url"] = json!(url);
            d["timeStamp"] = json!(now);
            d["fromCache"] = json!(false);
            if let Some(response) = resource.response() {
                d["statusCode"] = json!(response.status_code());
                d["statusLine"] = json!(format!("HTTP/1.1 {}", response.status_code()));
                d["responseHeaders"] = response_headers(&response);
            } else if error.is_none() && events.contains(&"onCompleted") {
                // WebKit gives no response for a request an extension sent elsewhere when the page
                // loads again, its answer coming from the cache: loaded, as Chrome says a cached one.
                d["statusCode"] = json!(200);
                d["statusLine"] = json!("HTTP/1.1 200 OK");
                d["fromCache"] = json!(true);
            }
            if let Some(error) = error {
                let blocked = BLOCKED.with_borrow_mut(|all| all.remove(d["requestId"].as_str().unwrap_or("")));
                let aborted = error.matches(webkit::NetworkError::Cancelled);
                d["error"] = json!(if blocked { "net::ERR_BLOCKED_BY_CLIENT" } else if aborted { "net::ERR_ABORTED" } else { "net::ERR_FAILED" });
            }
            ended.set(!events.contains(&"onResponseStarted"));
            for event in events {
                b.wr_fire(event, &d, |_| {});
            }
            if events.contains(&"onResponseStarted") {
                answered.set(now);
            } else {
                IDS.with_borrow_mut(|ids| ids.remove(&(tab, url)));
                d["requestHeaders"] = sent.unwrap_or(json!([]));
                b.devtools_finished(tab, &d, [details["timeStamp"].as_f64().unwrap_or(now), answered.get(), now], resource);
            }
        };
        let tell = Rc::new(tell);
        let t = tell.clone();
        resource.connect_response_notify(move |r| t(r, &["onHeadersReceived", "onResponseStarted"], None));
        let t = tell.clone();
        resource.connect_finished(move |r| t(r, &["onCompleted"], None));
        resource.connect_failed(move |r, error| tell(r, &["onErrorOccurred"], Some(error)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listeners_hear_what_their_filters_take() {
        let l = Listener { id: 1, event: "onBeforeRequest".into(), urls: vec!["*://127.0.0.1/*block.png".into()], types: Some(vec!["image".into()]), ..Default::default() };
        assert!(hears(&l, "onBeforeRequest", "http://127.0.0.1:8771/a/block.png", "image", 3));
        assert!(!hears(&l, "onBeforeRequest", "http://127.0.0.1:8771/a/allow.png", "image", 3));
        assert!(!hears(&l, "onBeforeRequest", "http://127.0.0.1:8771/a/block.png", "script", 3));
        assert!(!hears(&l, "onCompleted", "http://127.0.0.1:8771/a/block.png", "image", 3));
        let l = Listener { event: "onCompleted".into(), urls: vec!["<all_urls>".into()], tab_id: Some(2), ..Default::default() };
        assert!(hears(&l, "onCompleted", "https://example.com/", "main_frame", 2));
        assert!(!hears(&l, "onCompleted", "https://example.com/", "main_frame", 3));
        assert_eq!(kind_of(&[("Sec-Fetch-Dest".into(), "image".into())], false), "image");
        assert_eq!(kind_of(&[("Sec-Fetch-Dest".into(), "document".into())], true), "main_frame");
        assert_eq!(kind_of(&[("Sec-Fetch-Dest".into(), "iframe".into())], false), "sub_frame");
        assert_eq!(kind_of(&[], false), "other");
        let all = merged(vec![json!({"redirectUrl": "a"}), json!({"redirectUrl": "b", "requestHeaders": []}), json!({"cancel": true})]);
        assert_eq!(all, json!({"cancel": true, "redirectUrl": "a", "requestHeaders": []}));
    }
}
