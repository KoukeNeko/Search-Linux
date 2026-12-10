// Form entries typed by hand and not sent (the Mac's PageDrafts): __searchDrafts() says whether
// a field typed in still holds text other than what the page gave it. In Search's own world.
(() => {
  if (globalThis.__searchDrafts) return;
  const fields = new Set();
  const eligible = (el) => el instanceof HTMLTextAreaElement || el.isContentEditable ||
    (el instanceof HTMLInputElement && ["text", "email", "url", "tel", "number"].includes(el.type));
  document.addEventListener("input", (event) => {
    const el = event.target;
    if (!event.isTrusted || !el || fields.has(el) || !eligible(el)) return;
    for (const old of fields) if (!old.isConnected) fields.delete(old);
    fields.add(el);
  }, true);
  globalThis.__searchDrafts = () => {
    for (const el of fields) {
      if (!el.isConnected || !eligible(el)) continue;
      if (el.isContentEditable ? el.textContent.trim() : el.value.trim() && el.value !== el.defaultValue) return true;
    }
    fields.clear();
    return false;
  };
})();
