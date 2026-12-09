// Passwords: says when a sign-in is sent, so Search can offer to save it, and
// fills one in when asked. Runs in Search's own world, top frame only.
(() => {
  if (window.__searchFill) return;
  const post = (m) => window.webkit.messageHandlers.search.postMessage(JSON.stringify(m));
  const passwords = () => [...document.querySelectorAll("input[type=password]")];
  // The text field just before the password: the user name.
  const userFor = (pass) => {
    let user = null;
    for (const f of (pass.form || document).querySelectorAll("input")) {
      if (f === pass) break;
      if (/^(text|email|tel)$/.test(f.type) || f.autocomplete === "username") user = f;
    }
    return user;
  };
  let sent = "";
  const offer = () => {
    const pass = passwords().find((p) => p.value);
    if (!pass) return;
    const user = userFor(pass);
    const key = (user ? user.value : "") + "\n" + pass.value;
    if (key === sent) return;
    sent = key;
    post({ login: { user: user ? user.value : "", password: pass.value } });
  };
  document.addEventListener("submit", offer, true);
  document.addEventListener("keydown", (e) => { if (e.key === "Enter" && e.target.type === "password") offer(); }, true);
  document.addEventListener("click", (e) => { if (e.target.closest && e.target.closest("button, input[type=submit]")) offer(); }, true);
  window.__searchFill = (user, password) => {
    const pass = passwords()[0];
    if (!pass) return false;
    // The prototype's setter, so pages that watch their fields see the change.
    const set = (el, v) => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, v);
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    };
    const field = userFor(pass);
    if (field && user) set(field, user);
    set(pass, password);
    return true;
  };
  // The accounts kept for the site hang under the sign-in box the caret is in: Search draws them,
  // so their names never enter the page. Told where the box is; typing, scrolling or a box of
  // another kind takes them away.
  // ↓ ↑ pick a line of them and Return fills it, the caret staying in the box: how many lines
  // there are is told back by Search (__searchAccounts), never what they say.
  let shown = false, lines = 0, at = -1;
  const signIn = (el) => el instanceof HTMLInputElement && (el.type === "password" || passwords().some((p) => userFor(p) === el));
  const hide = () => { lines = 0; at = -1; if (shown) { shown = false; post({ accounts: null }); } };
  window.__searchAccounts = (n) => { lines = n; at = -1; };
  document.addEventListener("keydown", (e) => {
    if (!shown || !lines || !signIn(e.target) || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") at = (at + (e.key === "ArrowDown" ? 1 : lines - 1) + (at < 0 && e.key === "ArrowUp" ? 1 : 0)) % lines;
    else if (e.key === "Escape") return hide();
    else if (!(e.key === "Enter" && at >= 0)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    post({ accounts_pick: at, fill: e.key === "Enter" });
  }, true);
  document.addEventListener("focusin", (e) => {
    if (!signIn(e.target)) return hide();
    const r = e.target.getBoundingClientRect();
    shown = true;
    post({ accounts: { x: r.left, y: r.top, w: r.width, h: r.height } });
  }, true);
  document.addEventListener("input", (e) => { if (signIn(e.target)) hide(); }, true);
  addEventListener("scroll", hide, true);
  addEventListener("pagehide", hide);
  const ask = () => passwords().length > 0 && (post({ wants_login: true }), true);
  if (!ask()) {
    const watch = new MutationObserver(() => { if (ask()) watch.disconnect(); });
    watch.observe(document.documentElement, { childList: true, subtree: true });
    setTimeout(() => watch.disconnect(), 15000);
  }
})();
