// Passwords: says when a sign-in is sent, so Search can offer to save it, and
// fills one in when asked. Runs in Search's own world, in every frame; in a frame (a payment
// service's) only its card boxes are looked at, said up through the frames above it.
(() => {
  if (window.__searchFill) return;
  const top = window === window.top;
  const post = top ? (m) => window.webkit.messageHandlers.search.postMessage(JSON.stringify(m)) : (m) => parent.postMessage({ searchPay: m }, "*");
  // What a frame in this one says, up a frame, its box's place made this frame's, and which site
  // the frame is: only what a card box says, and only from a frame of this page.
  addEventListener("message", (e) => {
    const m = e.data && e.data.searchPay;
    const frame = m && [...document.querySelectorAll("iframe, frame")].find((f) => f.contentWindow === e.source);
    if (!frame || !["payment", "accounts", "accounts_pick"].some((k) => k in m)) return;
    if (m.payment) {
      const r = frame.getBoundingClientRect();
      m.payment = { x: m.payment.x + r.left + frame.clientLeft, y: m.payment.y + r.top + frame.clientTop, w: m.payment.w, h: m.payment.h, origin: m.payment.origin || e.origin };
    }
    post(m);
  });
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
  // What a box is called: its name, id, placeholder, label.
  const words = (el) => [el.name, el.id, el.getAttribute("placeholder"), el.getAttribute("aria-label"), el.labels && el.labels[0] ? el.labels[0].innerText : ""].join(" ").toLowerCase();
  // A payment card's box (the Mac's Cards), by its autocomplete or what it is called. The security
  // code's box is never one: it is neither read nor filled.
  const CODE = /cvc|cvv|csc|security.?code|card.?code|verification/;
  const payKind = (el) => {
    if (!(el instanceof HTMLInputElement || el instanceof HTMLSelectElement) || el.disabled || el.readOnly || /^(hidden|password|checkbox|radio)$/.test(el.type)) return null;
    const ac = (el.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/).pop() || "";
    if (/^cc-(number|name|exp|exp-month|exp-year)$/.test(ac)) return ac;
    const said = words(el);
    if (ac.startsWith("cc-") || CODE.test(said)) return null;
    if (/card.?(no|num)|cc.?num|credit.?card/.test(said)) return "cc-number";
    if (/(card|cc).?(holder|owner|name)|name.?on.?(the.?)?card/.test(said)) return "cc-name";
    if (/mm\s*\/?\s*yy|month.*year/.test(said)) return "cc-exp";
    if (/(exp|valid).*(month|\bmm\b)|cc.?(month|mm)/.test(said)) return "cc-exp-month";
    if (/(exp|valid).*(year|\byy)|cc.?(year|yy)/.test(said)) return "cc-exp-year";
    if (/expir|exp.?date|valid.?(thru|until)/.test(said)) return "cc-exp";
    return null;
  };
  // A card number sent: Search offers to keep it, if you let it keep cards.
  let sentCard = "";
  const cardOffer = () => {
    const el = [...document.querySelectorAll("input")].find((i) => payKind(i) === "cc-number" && i.value);
    const number = el ? el.value.replace(/[\s-]/g, "") : "";
    if (!/^\d{12,19}$/.test(number) || number === sentCard) return;
    sentCard = number;
    const root = el.form || document, find = (k) => [...root.querySelectorAll("input, select")].find((i) => payKind(i) === k && i.value);
    const value = (k) => { const f = find(k); return f ? f.value : ""; };
    post({ card_sent: { number, name: value("cc-name"), exp: value("cc-exp"), month: value("cc-exp-month"), year: value("cc-exp-year") } });
  };
  // shortcut: a card sent from a frame isn't offered to keep; a frame's checkout has no form to watch.
  const out = () => { if (top) { offer(); cardOffer(); } };
  document.addEventListener("submit", out, true);
  document.addEventListener("keydown", (e) => { if (e.key === "Enter" && e.target.type === "password") offer(); }, true);
  document.addEventListener("click", (e) => { if (e.target.closest && e.target.closest("button, input[type=submit]")) out(); }, true);
  // A box you could see and type in: one kept out of sight never takes a password (the Mac's 785).
  const seen = (el) => {
    const r = el.getBoundingClientRect(), style = getComputedStyle(el);
    return r.width > 0 && r.height > 0 && style.visibility !== "hidden" && style.display !== "none" && !el.disabled && !el.readOnly;
  };
  window.__searchFill = (user, password) => {
    const visible = passwords().filter(seen);
    const pass = visible.includes(box) ? box : visible[0];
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
    if (/^(password|hidden|search|checkbox|radio|submit|button|reset|image|file|range|color|date|number)$/.test(el.type) || payKind(el)) return null;
    const ac =(el.getAttribute("autocomplete") || "").toLowerCase().split(/\s+/).filter((w) => !/^(section-|shipping|billing|home|work|mobile|fax|pager)/.test(w)).pop();
    if (ac === "off" || ac === "username" || /^(cc-|one-time|new-password|current-password)/.test(ac || "")) return null;
    if (ac && CARD.has(ac)) return ac;
    if (el.type === "email") return "email";
    if (el.type === "tel") return "tel";
    const said = words(el);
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
        // A street's lines in a one-line box joined by commas, as the Mac's (an <input> drops a newline).
        Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value").set.call(el, el.tagName === "TEXTAREA" ? v : v.replace(/\s*\n\s*/g, ", "));
      }
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    }
  };
  // A card picked: its number, name and expiry into the visible, empty card boxes of that box's
  // form, in the shape each takes; then the caret to the security code's box, for you to type.
  // The top's, for a card box in a frame: the card goes down to the frames of that site only.
  window.__searchPayFill = (card, origin) => {
    if (!origin) return payFill(card);
    const down = (w) => { for (let i = 0; i < w.length; i++) { w[i].postMessage({ searchPayFill: card }, origin); down(w[i]); } };
    hide();
    down(window);
  };
  addEventListener("message", (e) => { if (!top && e.source === window.top && e.data && e.data.searchPayFill) payFill(e.data.searchPayFill); });
  const payFill = (card) => {
    const root = (box && box.form) || document;
    const mm = String(card.month).padStart(2, "0"), yyyy = String(card.year), yy = yyyy.slice(-2);
    let code = null;
    for (const el of root.querySelectorAll("input, select")) {
      const r = el.getBoundingClientRect();
      if (!(r.width || r.height)) continue;
      if (!code && el.tagName === "INPUT" && (CODE.test(words(el)) || el.getAttribute("autocomplete") === "cc-csc")) code = el;
      const k = payKind(el);
      if (!k || (el.value && el !== box)) continue;
      // The year as the placeholder writes it (MM / YY, MM/YYYY), else as the box's length allows.
      const ph = (el.getAttribute("placeholder") || "").toLowerCase();
      const long = /yyyy|jjjj|aaaa/.test(ph) || (!/yy|jj|aa/.test(ph) && el.maxLength >= 7);
      const v = { "cc-number": card.number, "cc-name": card.name, "cc-exp": mm + "/" + (long ? yyyy : yy), "cc-exp-month": mm, "cc-exp-year": el.maxLength === 2 ? yy : yyyy }[k];
      if (!v) continue;
      if (el.tagName === "SELECT") {
        const want = k === "cc-exp-month" ? [mm, String(card.month)] : [yyyy, yy];
        const opt = [...el.options].find((o) => want.includes(o.value.trim()) || want.includes(o.label.trim()));
        if (!opt) continue;
        el.value = opt.value;
      } else {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(el, v);
      }
      el.dispatchEvent(new Event("input", { bubbles: true }));
      el.dispatchEvent(new Event("change", { bubbles: true }));
    }
    hide();
    if (code) code.focus();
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
    const login = top && signIn(e.target), pay = login ? null : payKind(e.target), k = login || pay || !top ? null : kind(e.target);
    if (!login && !pay && !k) return hide();
    const r = e.target.getBoundingClientRect();
    shown = true;
    lines = 0;
    box = e.target;
    const spot = { x: r.left, y: r.top, w: r.width, h: r.height };
    post(login ? { accounts: spot } : pay ? { payment: spot } : { card: Object.assign(spot, { kind: k }) });
  }, true);
  document.addEventListener("input", (e) => { if (e.target === box) hide(); }, true);
  addEventListener("scroll", hide, true);
  addEventListener("pagehide", hide);
  const ask = () => passwords().length > 0 && (post({ wants_login: true }), true);
  if (top && !ask()) {
    const watch = new MutationObserver(() => { if (ask()) watch.disconnect(); });
    watch.observe(document.documentElement, { childList: true, subtree: true });
    setTimeout(() => watch.disconnect(), 15000);
  }
})();
