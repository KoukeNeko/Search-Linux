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
  // A box of a form your card fills (name, email, phone, address) has your card under it the same
  // way (the Mac's MeCard): what kind of box it is, by its autocomplete or what it is called.
  let shown = false, lines = 0, at = -1, box = null;
  const signIn = (el) => el instanceof HTMLInputElement && (el.type === "password" || passwords().some((p) => userFor(p) === el));
  const KINDS = [["email", /e-?mail/], ["tel", /phone|^tel|mobile/], ["given-name", /(first|given|fore).?name|fname/],
    ["family-name", /(last|family|sur).?name|lname/], ["organization", /company|organi[sz]ation|business/],
    ["address-line2", /address.?(line)?.?2|apt|suite|unit/], ["address-line1", /street|address/],
    ["address-level2", /city|town|locality|suburb/], ["address-level1", /state|province|region|county|prefecture/],
    ["postal-code", /zip|postal|postcode/], ["country", /country/], ["name", /name/]];
  const CARD = new Set(KINDS.map((k) => k[0]).concat(["additional-name", "street-address", "country-name", "tel-national"]));
  const kind = (el) => {
    if (!(el instanceof HTMLInputElement || el instanceof HTMLSelectElement || el instanceof HTMLTextAreaElement) || el.disabled || el.readOnly) return null;
    if (/^(password|hidden|search|checkbox|radio|submit|button|reset|image|file|range|color|date|number)$/.test(el.type)) return null;
    const ac = (el.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/).filter((w) => !/^(section-|shipping|billing|home|work|mobile|fax|pager)/.test(w)).pop();
    if (ac === "off" || ac === "username" || /^(cc-|one-time|new-password|current-password)/.test(ac || "")) return null;
    if (ac && CARD.has(ac)) return ac;
    if (el.type === "email") return "email";
    if (el.type === "tel") return "tel";
    const said = [el.name, el.id, el.getAttribute("placeholder"), el.getAttribute("aria-label"), el.labels && el.labels[0] ? el.labels[0].innerText : ""].join(" ").toLowerCase();
    if (/zip|postal|postcode/.test(said)) return "postal-code"; // before "code", which is a coupon's or a check's
    if (/user|login|search|captcha|code|coupon/.test(said)) return null;
    const found = KINDS.find((k) => k[1].test(said));
    return found ? found[0] : null;
  };
  const hide = () => { lines = 0; at = -1; box = null; if (shown) { shown = false; post({ accounts: null }); } };
  window.__searchAccounts = (n) => { lines = n; at = -1; };
  // Your card's lines put into the visible, empty boxes of that box's form that take them.
  window.__searchCardFill = (fields) => {
    const root = (box && box.form) || document;
    for (const el of root.querySelectorAll("input, select, textarea")) {
      const k = kind(el), v = k && (k === "country" && el.tagName !== "SELECT" ? fields["country-name"] || fields.country : fields[k]);
      const r = el.getBoundingClientRect();
      if (!v || (el.value && el !== box) || !(r.width || r.height)) continue;
      if (el.tagName === "SELECT") {
        const want = [v, fields["country-name"] || ""].map((w) => w.toLowerCase());
        const opt = [...el.options].find((o) => want.includes(o.value.toLowerCase()) || want.includes(o.label.trim().toLowerCase()));
        if (!opt) continue;
        el.value = opt.value;
      } else {
        Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value").set.call(el, k === "street-address" || el.tagName === "TEXTAREA" ? v : v.replace(/\n/g, ", "));
      }
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    }
  };
  document.addEventListener("keydown", (e) => {
    if (!shown || !lines || e.target !== box || e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") at = (at + (e.key === "ArrowDown" ? 1 : lines - 1) + (at < 0 && e.key === "ArrowUp" ? 1 : 0)) % lines;
    else if (e.key === "Escape") return hide();
    else if (!(e.key === "Enter" && at >= 0)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    post({ accounts_pick: at, fill: e.key === "Enter" });
  }, true);
  document.addEventListener("focusin", (e) => {
    const login = signIn(e.target), k = login ? null : kind(e.target);
    if (!login && !k) return hide();
    const r = e.target.getBoundingClientRect();
    shown = true;
    lines = 0;
    box = e.target;
    const spot = { x: r.left, y: r.top, w: r.width, h: r.height };
    post(login ? { accounts: spot } : { card: Object.assign(spot, { kind: k }) });
  }, true);
  document.addEventListener("input", (e) => { if (e.target === box) hide(); }, true);
  addEventListener("scroll", hide, true);
  addEventListener("pagehide", hide);
  const ask = () => passwords().length > 0 && (post({ wants_login: true }), true);
  if (!ask()) {
    const watch = new MutationObserver(() => { if (ask()) watch.disconnect(); });
    watch.observe(document.documentElement, { childList: true, subtree: true });
    setTimeout(() => watch.disconnect(), 15000);
  }
})();
