// The Recorder's listening (recorder.rs), in its own world, after recorder-selectors.js: it listens
// before the page can stop an event, and posts each step the person makes (isTrusted only).
// From the Mac's Recorder.swift.
// One left from an earlier recording (a page kept for Back missed its Stop) gives way to this one.
if (window.__searchRecorder) window.__searchRecorder.stop();
const channel = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers["search-recorder"];
if (!channel) return false;
const post = (message) => { try { channel.postMessage(JSON.stringify(message)); } catch (e) {} };
const step = (fields) => post({ kind: "step", step: fields });
const listeners = [];
const listen = (type, handler) => {
  window.addEventListener(type, handler, { capture: true, passive: true });
  listeners.push([type, handler]);
};
const interactive = "a[href], button, input, select, textarea, label, summary, option, [role], [onclick], [tabindex], [contenteditable]";
const round = (value) => Math.round(value * 100) / 100;
const deepTarget = (event) => {
  const path = event.composedPath ? event.composedPath() : [];
  for (const node of path) if (node && node.nodeType === 1) return node;
  return event.target && event.target.nodeType === 1 ? event.target : null;
};
const acted = (event) => {
  let current = deepTarget(event);
  const start = current;
  for (let depth = 0; current && depth < 6; depth++) {
    try { if (current.matches(interactive)) return current; } catch (e) {}
    current = current.parentElement;
  }
  return start;
};
const editable = (el) => {
  if (!el) return false;
  const tag = el.localName;
  if (tag === "textarea" || tag === "select") return true;
  if (tag === "input") {
    const type = (el.type || "text").toLowerCase();
    return !["checkbox", "radio", "button", "submit", "reset", "image", "file", "range", "color"].includes(type);
  }
  return !!el.isContentEditable;
};
const pointer = (type, event, extra) => {
  if (event.clientX < 0 || event.clientY < 0 || event.clientX > innerWidth || event.clientY > innerHeight) return;
  const el = acted(event);
  if (!el) return;
  const rect = el.getBoundingClientRect();
  step(Object.assign({ type, target: "main", selectors: selectorsFor(el),
    offsetX: round(event.clientX - rect.left), offsetY: round(event.clientY - rect.top) }, extra || {}));
};
listen("click", (event) => {
  if (!event.isTrusted || event.detail === 0 || event.button !== 0) return;
  pointer("click", event);
});
listen("dblclick", (event) => { if (event.isTrusted && event.button === 0) pointer("doubleClick", event); });
listen("auxclick", (event) => { if (event.isTrusted && event.button === 1) pointer("click", event, { button: "auxiliary" }); });
listen("contextmenu", (event) => { if (event.isTrusted) pointer("click", event, { button: "secondary" }); });
const changed = (event) => {
  if (!event.isTrusted) return;
  let el = deepTarget(event);
  if (!editable(el)) return;
  while (el.isContentEditable && el.parentElement && el.parentElement.isContentEditable) el = el.parentElement;
  const value = el.isContentEditable && !("value" in el) ? el.textContent : el.value;
  step({ type: "change", target: "main", selectors: selectorsFor(el), value: String(value).slice(0, 100000) });
};
listen("input", changed);
listen("change", changed);
const keys = (type) => (event) => {
  if (!event.isTrusted || event.repeat || event.isComposing) return;
  if (editable(deepTarget(event))) {
    const typing = event.key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey;
    if (typing || ["Shift", "Control", "Alt", "Meta", "CapsLock", "Backspace", "Delete"].includes(event.key)) return;
  }
  step({ type, target: "main", key: String(event.key).slice(0, 32) });
};
listen("keydown", keys("keyDown"));
listen("keyup", keys("keyUp"));
const scrolls = new Map();
listen("scroll", (event) => {
  if (!event.isTrusted) return;
  const el = event.target && event.target.nodeType === 1 && event.target !== document.scrollingElement ? event.target : null;
  const key = el || window;
  clearTimeout(scrolls.get(key));
  scrolls.set(key, setTimeout(() => {
    scrolls.delete(key);
    if (el) step({ type: "scroll", target: "main", selectors: selectorsFor(el), x: round(el.scrollLeft), y: round(el.scrollTop) });
    else step({ type: "scroll", target: "main", x: round(scrollX), y: round(scrollY) });
  }, 300));
});
const loaded = () => post({ kind: "load", url: location.href, title: document.title.slice(0, 200) });
if (document.readyState === "complete") loaded(); else window.addEventListener("load", loaded, { once: true });
window.__searchRecorder = {
  stop() {
    for (const [type, handler] of listeners) window.removeEventListener(type, handler, { capture: true });
    for (const timer of scrolls.values()) clearTimeout(timer);
    window.removeEventListener("load", loaded);
    delete window.__searchRecorder;
  },
};
return true;
