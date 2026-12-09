// Single-key shortcuts on a page, as the Mac app's ModernKeys.swift: J and K the next and the
// previous tab, D closes it, V Split View, / or Space a new search. Only a key the page lets
// through, pressed with nothing focused on it and no modifier, after the page's own handlers.
(() => {
  window.__searchKeysOff = false;
  if (window.__searchKeys) return;
  window.__searchKeys = true;
  const KEYS = ['j', 'k', 'd', 'v', '/', 'space'];
  addEventListener('keydown', (e) => {
    if (window.__searchKeysOff || !e.isTrusted || e.isComposing || e.defaultPrevented || e.metaKey ||
        e.ctrlKey || e.shiftKey || e.altKey || e.getModifierState('CapsLock')) return;
    const key = e.key === ' ' ? 'space' : e.key;
    if (!KEYS.includes(key)) return;
    const body = document.body, root = document.documentElement;
    const background = (node) => node === body || node === root;
    if (!body || !background(e.composedPath()[0]) || !background(document.activeElement) ||
        document.designMode === 'on' || body.isContentEditable || root.matches(':focus-within') ||
        body.hasAttribute('aria-activedescendant') || body.getAttribute('role') === 'textbox') return;
    const send = () => window.webkit.messageHandlers.search.postMessage(JSON.stringify({ key }));
    if (key === 'space') {
      e.preventDefault();
      if (!e.repeat) send();
      return;
    }
    setTimeout(() => { if (!e.defaultPrevented && !e.repeat) send(); }, 0);
  }, false);
})();
