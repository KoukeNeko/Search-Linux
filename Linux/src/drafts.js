// Form entries typed by hand and not sent (the Mac's PageDrafts): __searchDrafts() says whether
// a field typed in still holds text other than what the page gave it. In Search's own world, in
// every frame: the top frame is asked; a frame inside the page, which Search can't ask, says
// itself when that changes, by an id of its own (groups.rs).
(() => {
  if (globalThis.__searchDrafts) return;
  const fields = new Set();
  const eligible = (el) => el instanceof HTMLTextAreaElement || el.isContentEditable ||
    (el instanceof HTMLInputElement && ["text", "email", "url", "tel", "number"].includes(el.type));
  globalThis.__searchDrafts = () => {
    for (const el of fields) {
      if (!el.isConnected || !eligible(el)) continue;
      if (el.isContentEditable ? el.textContent.trim() : el.value.trim() && el.value !== el.defaultValue) return true;
    }
    fields.clear();
    return false;
  };
  const inner = window !== window.top;
  const id = Math.random().toString(36).slice(2);
  let told = false;
  const tell = (now) => {
    if (!inner || now === told) return;
    told = now;
    window.webkit.messageHandlers.search.postMessage(JSON.stringify({ draftFrame: id, has: now }));
  };
  document.addEventListener("input", (event) => {
    const el = event.target;
    if (!event.isTrusted || !el || !eligible(el)) return;
    if (!fields.has(el)) {
      for (const old of fields) if (!old.isConnected) fields.delete(old);
      fields.add(el);
    }
    if (inner) tell(globalThis.__searchDrafts());
  }, true);
  // A form sent or reset, or a field the page empties when it is: looked at again after.
  if (inner) for (const type of ["submit", "reset", "change"]) {
    document.addEventListener(type, () => setTimeout(() => tell(globalThis.__searchDrafts()), 0), true);
  }
  addEventListener("pagehide", () => tell(false));
  addEventListener("pageshow", (event) => event.persisted && tell(globalThis.__searchDrafts()));
})();
