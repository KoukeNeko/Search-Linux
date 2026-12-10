//! Coding agents using Search, as the Mac's AgentControl lets them (search-mcp speaks for them):
//! off until Settings says so; a socket only this user can reach; each connection asks you first,
//! with Stop in the window while it works; an agent works only in tabs of its own, which you see
//! in the list, and never sees yours. A secret field's value never leaves the page, and secrets
//! in addresses are taken out. The page scripts are the Mac's (agent.js); a click is the
//! element's own click() and keys are the page's events, as GTK hands a program no way to press.
use crate::{store, Browser, WORLD};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use webkit::prelude::*;

const SCRIPTS: &str = include_str!("agent.js");
/// Where a read's elements are kept in the page, for the handles that name them.
const KEY: &str = "__searchAgentRead";
/// An agent's key, as the page hears it: never one that is a command of Search's.
const PRESS: &str = r#"(function (key, shift, alt, ctrl) {
  var el = document.activeElement || document.body;
  var o = { key: key, shiftKey: shift, altKey: alt, ctrlKey: ctrl, bubbles: true, cancelable: true, composed: true };
  var go = el.dispatchEvent(new KeyboardEvent('keydown', o));
  if (go && key.length === 1 && !ctrl) go = el.dispatchEvent(new KeyboardEvent('keypress', o));
  if (go) {
    var field = el.isContentEditable || el.tagName === 'TEXTAREA' ||
      (el.tagName === 'INPUT' && !/^(checkbox|radio|submit|button|reset|image|file|range|color|hidden)$/i.test(el.type || 'text'));
    if (key === 'Enter' && field && el.tagName === 'INPUT' && el.form) {
      if (el.form.requestSubmit) el.form.requestSubmit(); else el.form.submit();
    } else if ((key === 'Enter' && /^(A|BUTTON|SUMMARY)$/.test(el.tagName)) || (key === ' ' && !field && /^(BUTTON|INPUT|SUMMARY)$/.test(el.tagName))) {
      el.click();
    } else if (key === 'Tab') {
      var all = Array.prototype.filter.call(document.querySelectorAll('a[href],button,input,select,textarea,summary,[tabindex],[contenteditable]'), function (e) {
        var r = e.getBoundingClientRect();
        return !e.disabled && e.tabIndex >= 0 && e.type !== 'hidden' && (r.width || r.height);
      });
      var at = all.indexOf(el), n = all.length;
      if (n) all[at < 0 ? (shift ? n - 1 : 0) : (at + (shift ? n - 1 : 1)) % n].focus();
    } else if (field && !ctrl && (key.length === 1 || key === 'Backspace' || key === 'Delete')) {
      document.execCommand(key === 'Backspace' ? 'delete' : key === 'Delete' ? 'forwardDelete' : 'insertText', false, key);
    }
  }
  el.dispatchEvent(new KeyboardEvent('keyup', o));
  return JSON.stringify({ ok: true });
})"#;

thread_local! {
    static SERVICE: RefCell<Option<gio::SocketService>> = const { RefCell::new(None) };
    /// Connections there are, asking, waiting their turn or allowed.
    static CONNECTED: Cell<usize> = const { Cell::new(0) };
    /// One question at a time, each in the order it said hello: the next turn to give, the turn
    /// whose question is up, and every turn before the third refused unasked (Don't Allow All).
    static TURNS: Cell<(u64, u64, u64)> = const { Cell::new((0, 0, 0)) };
    /// After a Don't Allow or a Stop, new connections are turned away for a minute.
    static QUIET: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Every tab an agent opened while Search runs.
    static OPENED: RefCell<Vec<glib::WeakRef<adw::TabPage>>> = const { RefCell::new(Vec::new()) };
    /// Stop for each agent at work, by its connection: its toast's button, or the setting turned off.
    static STOPS: RefCell<Vec<Stop>> = const { RefCell::new(Vec::new()) };
}

type Stop = (gio::SocketConnection, Box<dyn Fn()>);

/// At most this many connections at once (the Mac's mostAgents): each holds a socket, and anyone
/// running as you could otherwise open them until Search runs out.
const MOST_AGENTS: usize = 16;

fn stop(conn: Option<&gio::SocketConnection>) {
    let stops: Vec<_> = STOPS.with_borrow_mut(|all| {
        let (these, rest): (Vec<_>, Vec<_>) = std::mem::take(all).into_iter().partition(|(c, _)| conn.is_none_or(|conn| c == conn));
        *all = rest;
        these
    });
    for (_, stop) in stops {
        stop();
    }
}

pub fn is_agents(page: &adw::TabPage) -> bool {
    OPENED.with(|o| o.borrow().iter().any(|w| w.upgrade().as_ref() == Some(page)))
}

pub fn socket_path() -> std::path::PathBuf {
    store::dir().join("Agent").join("agent.sock")
}

fn refuse(code: &str, message: &str, hint: &str) -> Value {
    let mut out = json!({"code": code, "message": message});
    if !hint.is_empty() {
        out["hint"] = hint.into();
    }
    json!({ "error": out })
}

fn call(name: &str, args: &[Value]) -> String {
    format!("{name}({})", args.iter().map(Value::to_string).collect::<Vec<_>>().join(", "))
}

#[derive(Default)]
struct Session {
    pages: HashMap<String, adw::TabPage>,
    snaps: HashMap<String, i64>,
    made: u32,
}

impl Session {
    fn handle(&mut self, page: &adw::TabPage) -> String {
        if let Some((h, _)) = self.pages.iter().find(|(_, p)| *p == page) {
            return h.clone();
        }
        self.made += 1;
        let h = format!("p{}", self.made);
        self.pages.insert(h.clone(), page.clone());
        h
    }
}

/// An http or https address with a host and no name or password in it, or None.
fn address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.contains(char::is_whitespace) {
        return None;
    }
    let text = if text.contains(':') { text.to_string() } else { format!("https://{text}") };
    let uri = glib::Uri::parse(&text, glib::UriFlags::NONE).ok()?;
    let ok = matches!(uri.scheme().to_ascii_lowercase().as_str(), "http" | "https") && uri.host().is_some_and(|h| !h.is_empty()) && uri.userinfo().is_none();
    ok.then_some(text)
}

/// An address with the values of anything in its query or fragment named like a password, a
/// code or a token taken out, as a sign-in sent by GET, or a link back from one, carries them.
fn scrub_url(url: &str) -> String {
    let Some(cut) = url.find(['?', '#']) else { return url.to_string() };
    let secret = |name: &str| {
        let n = name.to_ascii_lowercase();
        let pw = n.strip_prefix("pw").or_else(|| n.strip_prefix("pwd")).is_some_and(|d| d.chars().all(|c| c.is_ascii_digit()));
        pw || n == "p" || n.ends_with("pin") || ["pass", "pwd", "mdp", "kennwort", "contrase", "senha", "parol", "wachtwoord", "losen", "salasana", "haslo", "otp", "code", "token", "secret", "auth", "key", "session", "sig", "cvc", "cvv", "card"].iter().any(|w| n.contains(w))
    };
    let mut out = url[..cut].to_string();
    let mut part = String::new();
    let flush = |part: &mut String, out: &mut String| {
        match part.split_once('=') {
            Some((name, value)) if !value.is_empty() && secret(name) => {
                out.push_str(name);
                out.push_str("=redacted");
            }
            _ => out.push_str(part),
        }
        part.clear();
    };
    for c in url[cut..].chars() {
        if matches!(c, '?' | '#' | '&') {
            flush(&mut part, &mut out);
            out.push(c);
        } else {
            part.push(c);
        }
    }
    flush(&mut part, &mut out);
    out
}

/// Every address-like word in a piece of text scrubbed, relative links too.
fn scrub_text(text: &str) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|word| {
            let bare = word.trim_end();
            if bare.contains('=') && bare.contains(['?', '#']) {
                format!("{}{}", scrub_url(bare), &word[bare.len()..])
            } else {
                word.to_string()
            }
        })
        .collect()
}

/// Whether a CSS selector an agent gives can only say where something is, never what a field
/// holds (`input[value^="hun"]`, `:autofill`): tags, ids, classes, combinators, the structural
/// pseudo-classes and :not(), and attributes that name an element. The Mac's rule.
fn selector_ok(text: &str) -> bool {
    const ATTRS: [&str; 11] = ["name", "type", "role", "aria-label", "placeholder", "id", "for", "data-testid", "data-test", "data-qa", "data-cy"];
    const PSEUDO: [&str; 8] = ["first-child", "last-child", "only-child", "nth-child", "nth-of-type", "first-of-type", "last-of-type", "not"];
    if text.is_empty() || text.chars().count() > 300 || !text.chars().all(|c| c.is_ascii_alphanumeric() || "_-#. >+~,*:()[]=\"'".contains(c)) {
        return false;
    }
    let attr_ok = |inside: &str| {
        let (name, value) = match inside.split_once('=') {
            Some((n, v)) => (n.trim(), Some(v.trim())),
            None => (inside.trim(), None),
        };
        if !ATTRS.contains(&name.to_ascii_lowercase().as_str()) {
            return false;
        }
        let Some(v) = value else { return true };
        let v = v.strip_suffix(" i").or_else(|| v.strip_suffix(" s")).map_or(v, str::trim_end);
        let quoted = |q: char| v.len() >= 2 && v.starts_with(q) && v.ends_with(q) && !v[1..v.len() - 1].contains(q);
        quoted('"') || quoted('\'') || (!v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    };
    let mut pieces = text.split('[');
    let mut rest = pieces.next().unwrap_or_default().to_string();
    for piece in pieces {
        let Some((inside, after)) = piece.split_once(']') else { return false };
        if !attr_ok(inside) {
            return false;
        }
        rest.push_str(after);
    }
    if rest.contains(['[', ']', '=', '"', '\'']) || rest.contains("::") {
        return false;
    }
    let mut opened = 0;
    for piece in rest.split(':').skip(1) {
        let name: String = piece.chars().take_while(|c| c.is_ascii_alphabetic() || *c == '-').collect();
        let n = name.to_ascii_lowercase();
        let called = piece[name.len()..].starts_with('(');
        if !PSEUDO.contains(&n.as_str()) || called != (n.starts_with("nth") || n == "not") {
            return false;
        }
        if called {
            opened += 1;
            let arg = piece[name.len() + 1..].split(')').next().unwrap_or_default().trim();
            if n.starts_with("nth") && !(arg == "odd" || arg == "even" || (!arg.is_empty() && arg.chars().all(|c| c.is_ascii_digit() || "n+- ".contains(c)))) {
                return false;
            }
        }
    }
    rest.matches('(').count() == opened && rest.matches(')').count() == opened
}

const BAD_SELECTOR: &str = "Tags, #id, .class, combinators, :nth-child(), :not(), and [name], [type], [role], [aria-label], [placeholder], [id], [for] or [data-testid]; or name the element by the words it says.";

/// A key as the page will hear it, with shift, alt and ctrl: Enter, Tab, Escape, Backspace,
/// Delete, the arrows, Home, End, PageUp, PageDown, Space, or one character. Never ctrl and a
/// character, and never the Super key.
fn key_of(spec: &str) -> Option<(String, bool, bool, bool)> {
    let mut parts: Vec<&str> = spec.split('+').collect();
    if spec.ends_with("++") {
        parts.truncate(parts.len() - 2);
        parts.push("+");
    }
    let last = parts.pop().filter(|l| !l.is_empty())?;
    let (mut shift, mut alt, mut ctrl) = (false, false, false);
    for part in parts {
        match part.to_ascii_lowercase().as_str() {
            "shift" => shift = true,
            "alt" | "opt" | "option" => alt = true,
            "ctrl" | "control" => ctrl = true,
            _ => return None,
        }
    }
    let named = match last.to_ascii_lowercase().as_str() {
        "enter" | "return" => "Enter",
        "tab" => "Tab",
        "escape" | "esc" => "Escape",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "arrowup" => "ArrowUp",
        "arrowdown" => "ArrowDown",
        "arrowleft" => "ArrowLeft",
        "arrowright" => "ArrowRight",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "space" => " ",
        _ => "",
    };
    if !named.is_empty() {
        return Some((named.into(), shift, alt, ctrl));
    }
    let mut chars = last.chars();
    let c = chars.next()?;
    (chars.next().is_none() && !c.is_control() && !ctrl).then(|| (last.to_string(), shift, alt, ctrl))
}

/// The program at the other end and the one that started it, from /proc.
fn program(pid: i32) -> String {
    let name = |pid: i32| std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().to_string();
    let parent = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit_once(')').and_then(|(_, r)| r.split_whitespace().nth(1)?.parse::<i32>().ok())).unwrap_or(0);
    let (me, up) = (name(pid), if parent > 1 { name(parent) } else { String::new() });
    if up.is_empty() || up == me { me } else { format!("{me}, started by {up}") }
}

impl Browser {
    /// Listening on agent.sock, or not, as the setting says.
    pub fn agents_listen(self: &Rc<Self>, on: bool) {
        if on && SERVICE.with(|s| s.borrow().is_some()) {
            return;
        }
        if let Some(old) = SERVICE.with(|s| s.borrow_mut().take()) {
            old.stop();
            old.close();
        }
        stop(None);
        let path = socket_path();
        let _ = std::fs::remove_file(&path);
        if !on {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let room = path.parent().expect("agent.sock has a folder");
        // The folder only this user can open, so nobody else's program stands in for Search.
        if std::fs::create_dir_all(room).and_then(|_| std::fs::set_permissions(room, std::fs::Permissions::from_mode(0o700))).is_err() {
            return self.toast("Couldn't make the folder coding agents connect through");
        }
        let service = gio::SocketService::new();
        // Room for several agents starting at once (SOMAXCONN; the kernel caps it at
        // net.core.somaxconn): past the backlog it refuses a connection before Search can accept it.
        service.set_backlog(4096);
        if let Err(trouble) = service.add_address(&gio::UnixSocketAddress::new(&path), gio::SocketType::Stream, gio::SocketProtocol::Default, None::<&glib::Object>) {
            eprintln!("search: agent.sock: {trouble}");
            return self.toast("Couldn't open Search to coding agents");
        }
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        let b = Rc::downgrade(self);
        service.connect_incoming(move |_, conn, _| {
            if let Some(b) = b.upgrade() {
                glib::spawn_future_local(b.serve(conn.clone()));
            }
            true
        });
        service.start();
        SERVICE.with(|s| s.replace(Some(service)));
    }

    async fn serve(self: Rc<Self>, conn: gio::SocketConnection) {
        let out = conn.output_stream();
        let say = |answer: Value| {
            let out = out.clone();
            async move {
                let line = format!("{answer}\n").into_bytes();
                let _ = out.write_all_future(line, glib::Priority::DEFAULT).await;
            }
        };
        // This user's programs only.
        let creds = conn.socket().credentials().ok();
        if creds.as_ref().and_then(|c| c.unix_user().ok()) != gio::Credentials::new().unix_user().ok() {
            let _ = conn.close_future(glib::Priority::DEFAULT).await;
            return;
        }
        let quiet = QUIET.get().is_some_and(|t| t > Instant::now());
        if quiet || CONNECTED.get() >= MOST_AGENTS {
            let why = if quiet { refuse("not_allowed", "You were just turned away; ask again in a minute", "Don't ask again unless the person says so.") } else { refuse("busy", "Too many agents are using Search", "Wait for one to finish.") };
            say(why).await;
            let _ = conn.close_future(glib::Priority::DEFAULT).await;
            return;
        }
        CONNECTED.set(CONNECTED.get() + 1);
        let program = creds.and_then(|c| c.unix_pid().ok()).map(program).unwrap_or_default();
        let input = gio::DataInputStream::new(&conn.input_stream());
        let stopped = Rc::new(Cell::new(false));
        let mut toast: Option<adw::Toast> = None;
        let mut session = Session::default();
        let mut allowed = false;
        loop {
            let line = match glib::future_with_timeout(Duration::from_secs(300), input.read_line_utf8_future(glib::Priority::DEFAULT)).await {
                Err(_) => {
                    say(refuse("idle", "Let go after 5 minutes with nothing asked", "Call again to carry on.")).await;
                    break;
                }
                Ok(Ok(Some(line))) => line,
                Ok(_) => break,
            };
            if stopped.get() {
                break;
            }
            let Ok(request) = serde_json::from_str::<Value>(&line) else {
                say(refuse("bad_request", "Not a JSON object", "")).await;
                continue;
            };
            let verb = request["do"].as_str().unwrap_or("").to_string();
            let mut answer = if !allowed {
                if verb != "hello" {
                    refuse("hello_first", "Say hello first", "")
                } else if self.ask(&request, &program).await {
                    allowed = true;
                    toast = Some(self.agent_toast(&request, &conn, &stopped));
                    json!({"allowed": true, "seesTabs": false, "client": client_name(&request)})
                } else {
                    QUIET.set(Some(Instant::now() + Duration::from_secs(60)));
                    refuse("not_allowed", "You were not allowed to use Search", "Don't ask again unless the person says so.")
                }
            } else if verb == "hello" {
                refuse("said_hello", "Already said", "")
            } else {
                // One answer, always: a page that never replies doesn't hold the agent for ever.
                let patience = (request["timeout"].as_f64().unwrap_or(20.0) + 15.0).clamp(1.0, 60.0);
                match glib::future_with_timeout(Duration::from_secs_f64(patience), self.act(&mut session, &verb, &request)).await {
                    Ok(Ok(answer)) | Ok(Err(answer)) => answer,
                    Err(_) => refuse("no_answer", &format!("No answer within {patience:.0} s"), ""),
                }
            };
            if stopped.get() {
                answer = refuse("stopped", "Stopped in Search", "Don't ask again unless the person says so.");
            }
            if let Some(n) = request.get("n") {
                answer["n"] = n.clone();
            }
            say(answer).await;
            if verb == "bye" || stopped.get() || (verb == "hello" && !allowed) {
                break;
            }
        }
        if let Some(toast) = toast {
            toast.dismiss();
        }
        STOPS.with_borrow_mut(|all| all.retain(|(c, _)| c != &conn));
        let _ = conn.close_future(glib::Priority::DEFAULT).await;
        CONNECTED.set(CONNECTED.get() - 1);
    }

    /// Several agents at once, but one question at a time: the next waits its turn until the one
    /// up is answered. Don't Allow refuses that one alone; Don't Allow All every one waiting too.
    async fn ask(self: &Rc<Self>, hello: &Value, program: &str) -> bool {
        let (turn, _, _) = TURNS.get();
        TURNS.set((turn + 1, TURNS.get().1, TURNS.get().2));
        while TURNS.get().1 != turn {
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        let off = SERVICE.with(|s| s.borrow().is_none());
        let answer = if off || turn < TURNS.get().2 {
            glib::GString::from("deny")
        } else {
            let from = if program.is_empty() { String::new() } else { format!(" It is {program}.") };
            let dialog = adw::AlertDialog::builder()
                .heading(format!("“{}” wants to use Search", client_name(hello)))
                .body(format!("It would work in tabs of its own, which you’ll see in the list, and could read and use the pages in them. It can’t see your other tabs, another agent’s, your passwords or your files.{from}"))
                .close_response("deny")
                .default_response("deny")
                .build();
            dialog.add_responses(&[("deny_all", "Don’t Allow All"), ("deny", "Don’t Allow"), ("allow", "Allow")]);
            dialog.set_response_appearance("allow", adw::ResponseAppearance::Suggested);
            self.window.present();
            dialog.choose_future(Some(&self.window)).await
        };
        let (next, _, refused) = TURNS.get();
        TURNS.set((next, turn + 1, if answer == "deny_all" { next } else { refused }));
        answer == "allow"
    }

    /// The agent at work, said in the window until it stops, with Stop.
    fn agent_toast(&self, hello: &Value, conn: &gio::SocketConnection, stopped: &Rc<Cell<bool>>) -> adw::Toast {
        let toast = adw::Toast::builder().title(format!("{} is using Search", client_name(hello))).button_label("Stop").timeout(0).priority(adw::ToastPriority::High).build();
        let (socket, stopped) = (conn.socket(), stopped.clone());
        let stop_it: Box<dyn Fn()> = Box::new(move || {
            eprintln!("search: agent stopped");
            stopped.set(true);
            QUIET.set(Some(Instant::now() + Duration::from_secs(60)));
            // Whatever it is waiting on ends now.
            let _ = socket.shutdown(true, false);
        });
        STOPS.with_borrow_mut(|all| all.push((conn.clone(), stop_it)));
        let conn = conn.clone();
        toast.connect_button_clicked(move |_| stop(Some(&conn)));
        self.toasts.add_toast(toast.clone());
        toast
    }

    fn describe(&self, handle: &str, view: &webkit::WebView) -> Value {
        json!({"page": handle, "url": scrub_url(&view.uri().unwrap_or_default()), "title": view.title().unwrap_or_default().to_string(), "loading": view.is_loading()})
    }

    /// The agent's own tab a request names, and its page.
    fn own(&self, s: &Session, r: &Value) -> Result<(String, adw::TabPage, webkit::WebView), Value> {
        let handle = r["page"].as_str().unwrap_or("");
        let page = s.pages.get(handle).filter(|p| self.state.borrow().contains_key(*p)).cloned().ok_or_else(|| refuse("stale_page", &format!("No page “{handle}”"), "Use list_tabs or open_tab."))?;
        let view = self.view(&page).ok_or_else(|| refuse("asleep", "That tab is asleep", "Open the address again with open_tab."))?;
        Ok((handle.to_string(), page, view))
    }

    /// The tab, read and element a handle like p1.s3.e12 names, while that read is the last.
    fn element(&self, s: &Session, text: &str) -> Result<(String, webkit::WebView, i64, i64), Value> {
        let bad = || refuse("bad_handle", "An element handle looks like p1.s3.e12, from read_page", "");
        let mut parts = text.split('.');
        let (Some(page), Some(snap), Some(index), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return Err(bad()) };
        let snap: i64 = snap.strip_prefix('s').and_then(|n| n.parse().ok()).ok_or_else(bad)?;
        let index: i64 = index.strip_prefix('e').and_then(|n| n.parse().ok()).ok_or_else(bad)?;
        let (handle, _, view) = self.own(s, &json!({ "page": page }))?;
        if s.snaps.get(&handle) != Some(&snap) {
            return Err(refuse("stale_element", "That handle is from an earlier read_page", "Call read_page again."));
        }
        Ok((handle, view, snap, index))
    }

    /// A page script of agent.js, in Search's world, and what it said.
    async fn run(&self, view: &webkit::WebView, call: &str) -> Result<Value, Value> {
        let said = view.evaluate_javascript_future(&format!("{SCRIPTS}\n;{call}"), Some(WORLD), None).await.map_err(|e| refuse("page", &e.to_string(), ""))?;
        let out: Value = serde_json::from_str(&said.to_str()).map_err(|_| refuse("page", "The page gave nothing back", ""))?;
        if let Some(code) = out["error"].as_str() {
            let hint = if matches!(code, "stale_element" | "detached") { "Call read_page again." } else { "" };
            return Err(refuse(code, &scrub_text(out["message"].as_str().unwrap_or("")), hint));
        }
        Ok(out)
    }

    async fn touch(&self, s: &Session, element: &str, how: &str, text: Value, replace: bool) -> Result<Value, Value> {
        let (_, view, snap, index) = self.element(s, element)?;
        self.run(&view, &call("TOUCH", &[KEY.into(), snap.into(), index.into(), how.into(), text, replace.into(), true.into()])).await
    }

    /// The element a request names: its handle, or found by `find` ({"text": …} or {"css": …})
    /// as a read would, and added to the last read.
    async fn located(&self, s: &mut Session, r: &Value) -> Result<String, Value> {
        let Some(find) = r.get("find") else { return Ok(r["element"].as_str().unwrap_or("").to_string()) };
        let how = if find.get("css").is_some() { "css" } else { "text" };
        let want = find[how].as_str().map(str::trim).filter(|w| !w.is_empty()).ok_or_else(|| refuse("bad_request", "find is {\"text\": words it says} or {\"css\": a selector}", ""))?;
        if how == "css" && !selector_ok(want) {
            return Err(refuse("bad_selector", "That selector isn't one an agent may use", BAD_SELECTOR));
        }
        let (handle, _, view) = self.own(s, r)?;
        let snap = s.snaps.get(&handle).copied().unwrap_or(0);
        let want: String = want.chars().take(500).collect();
        let out = self.run(&view, &call("LOCATE", &[KEY.into(), snap.into(), (snap + 1).into(), how.into(), want.into()])).await.map_err(|mut e| {
            if e["error"]["code"] == "not_found" {
                e["error"]["hint"] = "outline_page or find_in_page to see what the page says.".into();
            }
            e
        })?;
        let made = out["snap"].as_i64().unwrap_or(snap + 1);
        s.snaps.insert(handle.clone(), made);
        Ok(format!("{handle}.s{made}.e{}", out["index"].as_i64().unwrap_or(0)))
    }

    /// Once an action's effect has come: a navigation it started loaded (or `going`, as open and
    /// go are), then a beat for the page's own scripts; or at once if nothing moved.
    async fn settled(&self, handle: &str, view: &webkit::WebView, before: &str, timeout: f64, going: bool) -> Value {
        let began = Instant::now();
        let limit = Duration::from_secs_f64(timeout.clamp(0.0, 30.0));
        let moved = |v: &webkit::WebView| v.is_loading() || v.uri().unwrap_or_default() != before;
        let mut saw = going || moved(view);
        while !saw && began.elapsed() < Duration::from_millis(400) {
            glib::timeout_future(Duration::from_millis(20)).await;
            saw = moved(view);
        }
        let mut late = false;
        if saw {
            let mut loading_seen = view.is_loading();
            loop {
                loading_seen |= view.is_loading();
                // A page from the back-forward cache never loads: it has come once its address has.
                let arrived = !view.is_loading() && (loading_seen || view.uri().unwrap_or_default() != before) && began.elapsed() > Duration::from_millis(50);
                if arrived {
                    break;
                }
                if began.elapsed() >= limit {
                    late = true;
                    break;
                }
                glib::timeout_future(Duration::from_millis(25)).await;
            }
            glib::timeout_future(Duration::from_millis(250)).await;
        }
        let mut out = self.describe(handle, view);
        if late {
            out["timeout"] = true.into();
        }
        out
    }

    async fn act(self: &Rc<Self>, s: &mut Session, verb: &str, r: &Value) -> Result<Value, Value> {
        let timeout = |otherwise: f64| r["timeout"].as_f64().unwrap_or(otherwise);
        let bad_address = || refuse("refused_address", "Only http and https addresses", "Search's own pages, settings, extensions and files are not for agents.");
        match verb {
            "status" => Ok(json!({"allowed": true, "seesTabs": false})),
            "tabs" => {
                let live: Vec<_> = s.pages.iter().filter(|(_, p)| self.state.borrow().contains_key(*p)).map(|(h, p)| (h.clone(), p.clone())).collect();
                s.pages.retain(|_, p| self.state.borrow().contains_key(p));
                let mut tabs: Vec<Value> = live.iter().filter_map(|(h, p)| self.view(p).map(|v| self.describe(h, &v))).collect();
                tabs.iter_mut().for_each(|t| t["mine"] = true.into());
                tabs.sort_by_key(|t| t["page"].as_str().and_then(|p| p[1..].parse::<u32>().ok()));
                Ok(json!({ "tabs": tabs }))
            }
            "open" => {
                let url = address(r["url"].as_str().unwrap_or("")).ok_or_else(bad_address)?;
                let page = self.add_page(&url, None, false, None);
                page.set_indicator_icon(Some(&gio::ThemedIcon::new("system-run-symbolic")));
                page.set_indicator_tooltip("Opened by a coding agent");
                OPENED.with(|o| o.borrow_mut().push(page.downgrade()));
                let view = self.ensure_view(&page).ok_or_else(|| refuse("internal", "No page was made", ""))?;
                let handle = s.handle(&page);
                Ok(self.settled(&handle, &view, "", timeout(20.0), true).await)
            }
            "go" => {
                let (handle, page, view) = self.own(s, r)?;
                let url = address(r["url"].as_str().unwrap_or("")).ok_or_else(bad_address)?;
                let before = view.uri().unwrap_or_default().to_string();
                self.tab(&page, |t| t.url = url.clone());
                self.load_view(&page, &view, &url);
                Ok(self.settled(&handle, &view, &before, timeout(20.0), true).await)
            }
            "back" | "forward" => {
                let (handle, _, view) = self.own(s, r)?;
                let before = view.uri().unwrap_or_default().to_string();
                if !(if verb == "back" { view.can_go_back() } else { view.can_go_forward() }) {
                    let mut out = self.describe(&handle, &view);
                    out["moved"] = false.into();
                    return Ok(out);
                }
                if verb == "back" { view.go_back() } else { view.go_forward() }
                Ok(self.settled(&handle, &view, &before, timeout(20.0), true).await)
            }
            "close" => {
                let (handle, page, _) = self.own(s, r)?;
                self.close(&page);
                s.pages.remove(&handle);
                s.snaps.remove(&handle);
                Ok(json!({ "closed": handle }))
            }
            "read" => {
                let (handle, _, view) = self.own(s, r)?;
                let snap = s.snaps.get(&handle).copied().unwrap_or(0) + 1;
                let most = r["max_nodes"].as_i64().unwrap_or(300).clamp(1, 2000);
                let longest = r["max_text"].as_i64().unwrap_or(20000).clamp(0, 200_000);
                let mut out = self.run(&view, &call("READ", &[KEY.into(), snap.into(), most.into(), longest.into(), r["text"].as_bool().unwrap_or(true).into()])).await?;
                s.snaps.insert(handle.clone(), snap);
                if let Some(nodes) = out["nodes"].as_array_mut() {
                    for node in nodes {
                        let index = node.as_object_mut().and_then(|o| o.remove("e")).and_then(|e| e.as_i64()).unwrap_or(-1);
                        node["element"] = format!("{handle}.s{snap}.e{index}").into();
                        if let Some(href) = node["href"].as_str() {
                            node["href"] = scrub_url(href).into();
                        }
                        if node["role"] == "iframe" {
                            node["name"] = scrub_text(node["name"].as_str().unwrap_or("")).into();
                        }
                    }
                }
                out["page"] = handle.into();
                out["url"] = scrub_url(out["url"].as_str().unwrap_or("")).into();
                Ok(out)
            }
            "outline" => {
                let (handle, _, view) = self.own(s, r)?;
                let mode = r["mode"].as_str().filter(|m| ["see", "read", "seek"].contains(m)).unwrap_or("see");
                let numbered = mode != "read";
                let snap = s.snaps.get(&handle).copied().unwrap_or(0) + i64::from(numbered);
                let int = |key: &str, otherwise: i64, lo: i64, hi: i64| r[key].as_i64().unwrap_or(otherwise).clamp(lo, hi);
                let open: Vec<String> = r["open"].as_array().map(|a| a.iter().filter_map(|v| v.as_str()).take(20).map(|v| v.chars().take(80).collect()).collect()).unwrap_or_default();
                // What brackets an element's number: made here, so no words of the page pass for a handle.
                let mark = format!("{}:", &glib::uuid_string_random()[..8]);
                let options = json!({"mode": mode, "open": open, "want": r["want"].as_str().unwrap_or("").chars().take(200).collect::<String>(),
                    "most": int("most", 60, 1, 400), "depth": int("depth", 1, 1, 6), "chars": int("chars", 4000, 200, 100_000), "mark": mark});
                let out = self.run(&view, &call("OUTLINE", &[KEY.into(), snap.into(), options])).await?;
                if numbered {
                    s.snaps.insert(handle.clone(), snap);
                }
                let text = out["text"].as_str().unwrap_or("");
                let open_mark = format!("[\u{1}{mark}");
                let mut made = String::new();
                let mut rest = text;
                while let Some(at) = rest.find(&open_mark) {
                    let after = &rest[at + open_mark.len()..];
                    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
                    let Some(tail) = after[digits.len()..].strip_prefix("\u{2}]") else {
                        made.push_str(&rest[..at + open_mark.len()]);
                        rest = after;
                        continue;
                    };
                    made.push_str(&rest[..at]);
                    made.push_str(&format!("[{handle}.s{snap}.e{digits}] "));
                    rest = tail.strip_prefix(' ').unwrap_or(tail);
                }
                made.push_str(rest);
                let key = match mode { "see" => "outline", "read" => "text", _ => "found" };
                let mut said = json!({ "page": handle });
                said[key] = scrub_text(&made).into();
                if numbered {
                    said["elements"] = out["elements"].clone();
                }
                Ok(said)
            }
            "text" => {
                let (handle, _, view) = self.own(s, r)?;
                let css = r["css"].as_str().filter(|c| !c.is_empty());
                if css.is_some_and(|c| !selector_ok(c)) {
                    return Err(refuse("bad_selector", "That selector isn't one an agent may use", BAD_SELECTOR));
                }
                let longest = r["chars"].as_i64().unwrap_or(2000).clamp(1, 200_000);
                let out = self.run(&view, &call("TEXT", &[css.map_or(Value::Null, Into::into), longest.into()])).await?;
                let mut said = json!({"page": handle, "text": scrub_text(out["text"].as_str().unwrap_or("")), "url": scrub_url(out["url"].as_str().unwrap_or("")), "title": out["title"]});
                if let Some(cut) = out.get("cut") {
                    said["cut"] = cut.clone();
                }
                Ok(said)
            }
            "click" => {
                let element = self.located(s, r).await?;
                self.click(s, &element, timeout(10.0)).await
            }
            "check" => {
                let element = self.located(s, r).await?;
                let want = r["on"].as_bool().unwrap_or(true);
                let seen = self.touch(s, &element, "state", Value::Null, true).await?;
                if seen["on"].as_bool() == Some(want) {
                    return Ok(json!({"on": want, "changed": false}));
                }
                let mut clicked = self.click(s, &element, timeout(10.0)).await?;
                if clicked["navigated"] == true {
                    clicked["changed"] = true.into();
                    return Ok(clicked);
                }
                let on = self.touch(s, &element, "state", Value::Null, true).await.ok().and_then(|a| a["on"].as_bool());
                Ok(json!({"on": on.unwrap_or(!want), "changed": true, "verified": on == Some(want)}))
            }
            "type" => {
                let element = self.located(s, r).await?;
                let text: String = r["text"].as_str().unwrap_or("").chars().take(10000).collect();
                if text.chars().any(|c| c.is_control() && !"\t\n\r".contains(c)) {
                    return Err(refuse("bad_text", "No control characters but tab and newline", "Use press for Enter, Tab or Escape."));
                }
                let replace = r["replace"].as_bool().unwrap_or(true);
                let mut out = if r["keys"] == true {
                    // Typed into the field once focused, as input events, then checked.
                    let focused = self.touch(s, &element, "focus", text.clone().into(), replace).await?;
                    let (_, view, ..) = self.element(s, &element)?;
                    let insert = format!("document.execCommand('insertText', false, {}); 'ok'", Value::from(text.clone()));
                    view.evaluate_javascript_future(&insert, Some(WORLD), None).await.map_err(|e| refuse("page", &e.to_string(), ""))?;
                    self.touch(s, &element, "verify", focused["want"].clone(), replace).await?
                } else {
                    self.touch(s, &element, "set", text.into(), replace).await?
                };
                if r["submit"] == true {
                    let (handle, view, ..) = self.element(s, &element)?;
                    let before = view.uri().unwrap_or_default().to_string();
                    self.touch(s, &element, "submit", "".into(), replace).await?;
                    let state = self.settled(&handle, &view, &before, timeout(10.0), false).await;
                    for (k, v) in state.as_object().into_iter().flatten() {
                        out.as_object_mut().map(|o| o.entry(k.clone()).or_insert(v.clone()));
                    }
                }
                if let Some(holds) = out["holds"].as_str().map(scrub_text) {
                    out["holds"] = holds.into();
                }
                Ok(out)
            }
            "press" => {
                let (handle, _, view) = self.own(s, r)?;
                let (key, shift, alt, ctrl) = key_of(r["key"].as_str().unwrap_or("")).ok_or_else(|| refuse("bad_key", "Not a key this can press", "Enter, Tab, Escape, Backspace, an arrow, or one character, after shift+, alt+ or ctrl+. Never super."))?;
                let before = view.uri().unwrap_or_default().to_string();
                self.run(&view, &call(PRESS, &[key.into(), shift.into(), alt.into(), ctrl.into()])).await?;
                Ok(self.settled(&handle, &view, &before, 10.0, false).await)
            }
            "scroll" => {
                if r.get("element").is_some() || r.get("find").is_some() {
                    let element = self.located(s, r).await?;
                    return self.touch(s, &element, "scroll", Value::Null, true).await;
                }
                let (_, _, view) = self.own(s, r)?;
                self.run(&view, &call("SCROLL", &[r["dx"].as_f64().unwrap_or(0.0).into(), r["dy"].as_f64().unwrap_or(0.0).into(), r.get("to").cloned().unwrap_or(Value::Null)])).await
            }
            "wait_for" => {
                let (handle, _, view) = self.own(s, r)?;
                if r.get("selector").is_some() {
                    return Err(refuse("bad_condition", "wait_for takes no selector", "Wait for text, a role and name, the url or the title."));
                }
                let limit = Duration::from_secs_f64(timeout(10.0).clamp(0.0, 30.0));
                let mut asked = serde_json::Map::new();
                for key in ["text", "role", "name"] {
                    if let Some(v) = r[key].as_str() {
                        asked.insert(key.into(), v.into());
                    }
                }
                let (url, title, gone) = (r["url"].as_str(), r["title"].as_str(), r["gone"] == true);
                if asked.is_empty() && url.is_none() && title.is_none() {
                    let out = self.settled(&handle, &view, "", limit.as_secs_f64(), true).await;
                    return if out["timeout"] == true { Err(refuse("timeout", &format!("Still loading after {} s", limit.as_secs()), "")) } else { Ok(out) };
                }
                let began = Instant::now();
                loop {
                    let page_ok = if asked.is_empty() { true } else {
                        match self.run(&view, &call("CHECK", &[Value::Object(asked.clone())])).await {
                            Ok(out) => out["met"] == true,
                            Err(e) if e["error"]["code"] == "bad_condition" => return Err(e),
                            Err(_) => false,
                        }
                    };
                    let here = scrub_url(&view.uri().unwrap_or_default());
                    let said = view.title().unwrap_or_default();
                    let all = page_ok && url.is_none_or(|u| here.contains(u)) && title.is_none_or(|t| said.contains(t));
                    if all != gone {
                        return Ok(json!({"met": true, "page": handle, "url": here, "title": said.as_str(), "waitedMs": began.elapsed().as_millis() as u64}));
                    }
                    if began.elapsed() >= limit {
                        return Err(refuse("timeout", &format!("Not met within {} s", limit.as_secs()), "Nothing was repeated. read_page to see where the page is."));
                    }
                    glib::timeout_future(Duration::from_millis(250)).await;
                }
            }
            "shot" => {
                let (handle, _, view) = self.own(s, r)?;
                // Every secret field and every frame made invisible for the time of the picture.
                let key = format!("{KEY}Hidden");
                let found = self.run(&view, &call("HIDDEN", &[key.clone().into()])).await;
                let taken = match found {
                    Ok(_) => view.snapshot_future(webkit::SnapshotRegion::Visible, webkit::SnapshotOptions::NONE).await,
                    Err(e) => return Err(e),
                };
                let _ = self.run(&view, &call("SHOWN", &[key.into()])).await;
                let texture = taken.map_err(|e| refuse("no_picture", &e.to_string(), ""))?;
                let png = texture.save_to_png_bytes();
                Ok(json!({"png": glib::base64_encode(&png).as_str(), "width": texture.width(), "height": texture.height(), "page": handle}))
            }
            "bye" => Ok(json!({ "bye": true })),
            _ => Err(refuse("no_verb", &format!("Search doesn't do “{verb}” for an agent"), "")),
        }
    }

    async fn click(&self, s: &Session, element: &str, timeout: f64) -> Result<Value, Value> {
        let (handle, view, ..) = self.element(s, element)?;
        let before = view.uri().unwrap_or_default().to_string();
        // Scrolled into view and checked as a person could press it, then pressed.
        self.touch(s, element, "click", Value::Null, true).await?;
        self.touch(s, element, "press", Value::Null, true).await?;
        let mut out = self.settled(&handle, &view, &before, timeout, false).await;
        out["navigated"] = (view.uri().unwrap_or_default() != before).into();
        Ok(out)
    }
}

/// The name a client gives itself, as it may be shown: printable, short, never empty.
fn client_name(hello: &Value) -> String {
    let name: String = hello["client"].as_str().unwrap_or("").chars().filter(|c| !c.is_control() && !"“”\"".contains(*c)).take(40).collect();
    let name = name.trim();
    if name.is_empty() { "A program".into() } else { name.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        assert_eq!(scrub_url("https://a.com/x?q=cats&password=hunter2#access_token=abc"), "https://a.com/x?q=cats&password=redacted#access_token=redacted");
        assert_eq!(scrub_url("https://a.com/done"), "https://a.com/done");
        assert_eq!(scrub_text("go → /done?pw=1 now"), "go → /done?pw=redacted now");
        assert!(selector_ok("form#login > input[name=\"user\"]:nth-child(2n+1)"));
        assert!(selector_ok("button:not([type=submit])"));
        assert!(!selector_ok("input[value^=\"hun\"]"));
        assert!(!selector_ok("input:autofill"));
        assert!(!selector_ok("a[href*=token]"));
        assert!(!selector_ok("p::before"));
        assert_eq!(key_of("shift+Tab"), Some(("Tab".into(), true, false, false)));
        assert_eq!(key_of("ctrl+k"), None);
        assert_eq!(key_of("super+a"), None);
        assert_eq!(key_of("shift++").map(|k| k.0), Some("+".into()));
        assert_eq!(address("example.com").as_deref(), Some("https://example.com"));
        assert_eq!(address("file:///etc/passwd"), None);
        assert_eq!(address("https://me:pw@example.com"), None);
    }
}
