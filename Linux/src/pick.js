// Hide something: click an element and it is gone, here and next time.
// Runs in Search's own script world, so the page can neither see it nor
// send its messages. Run again, it stops.
(function () {
  if (window.__searchPick) { window.__searchPick(); return; }
  var mark = '__search-pick', last = null;
  var style = document.createElement('style');
  style.textContent = '.' + mark + '{outline:2px solid #e5484d !important;outline-offset:-2px !important;cursor:crosshair !important}';
  document.documentElement.appendChild(style);

  function post(message) { window.webkit.messageHandlers.search.postMessage(JSON.stringify(message)); }
  function unique(selector) { try { return document.querySelectorAll(selector).length === 1; } catch (e) { return false; } }
  // Ids and classes with a run of digits in them are usually made up per visit.
  function steady(name) { return name !== mark && name.length < 40 && !/\d{3,}/.test(name); }
  function part(el) {
    return el.localName + Array.prototype.filter.call(el.classList, steady).slice(0, 3)
      .map(function (c) { return '.' + CSS.escape(c); }).join('');
  }
  function selector(el) {
    var parts = [];
    for (var n = el; n && n.nodeType === 1 && n !== document.documentElement; n = n.parentElement) {
      if (n.id && steady(n.id)) {
        parts.unshift('#' + CSS.escape(n.id));
      } else {
        var p = part(n), all = n.parentElement ? n.parentElement.children : [];
        var twin = Array.prototype.some.call(all, function (c) { return c !== n && c.matches(p); });
        parts.unshift(twin ? p + ':nth-child(' + (Array.prototype.indexOf.call(all, n) + 1) + ')' : p);
      }
      if (unique(parts.join(' > '))) break;
    }
    return parts.join(' > ');
  }

  function over(e) {
    if (last) last.classList.remove(mark);
    last = e.target.nodeType === 1 ? e.target : null;
    if (last) last.classList.add(mark);
  }
  function swallow(e) { e.preventDefault(); e.stopPropagation(); }
  function click(e) {
    swallow(e);
    var el = e.target;
    if (!el || el.nodeType !== 1 || el === document.body || el === document.documentElement) return;
    el.classList.remove(mark);
    var found = selector(el);
    var label = (el.innerText || el.getAttribute('aria-label') || el.localName).trim().replace(/\s+/g, ' ').slice(0, 60);
    el.style.setProperty('display', 'none', 'important');
    post({ hide: found, label: label || el.localName });
  }
  function key(e) { if (e.key === 'Escape') { swallow(e); stop(); post({ done: true }); } }
  function stop() {
    document.removeEventListener('mouseover', over, true);
    document.removeEventListener('click', click, true);
    document.removeEventListener('mousedown', swallow, true);
    document.removeEventListener('mouseup', swallow, true);
    document.removeEventListener('keydown', key, true);
    if (last) last.classList.remove(mark);
    style.remove();
    window.__searchPick = null;
  }
  document.addEventListener('mouseover', over, true);
  document.addEventListener('click', click, true);
  document.addEventListener('mousedown', swallow, true);
  document.addEventListener('mouseup', swallow, true);
  document.addEventListener('keydown', key, true);
  window.__searchPick = stop;
})();
