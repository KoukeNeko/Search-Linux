// What is selected, told on a right-click before WebKit's menu is made, so the menu can offer
// Go to and Search for it (the Mac's SelectionRelay). Every frame, in Search's world. The words in a
// text field are the field's; a password field gives nothing.
(function () {
  if (window.__searchSelection) return;
  window.__searchSelection = true;
  function read() {
    var el = document.activeElement;
    if (el && el.tagName === 'INPUT' && el.type === 'password') return '';
    if (el && (el.tagName === 'TEXTAREA' || el.tagName === 'INPUT')) {
      try {
        var from = el.selectionStart, to = el.selectionEnd;
        if (typeof from === 'number' && typeof to === 'number' && to > from) return el.value.slice(from, to);
      } catch (e) {}
    }
    var s = document.getSelection();
    return s ? s.toString() : '';
  }
  document.addEventListener('contextmenu', function (e) {
    // A right-click of yours only: a page can dispatch one itself.
    if (!e.isTrusted) return;
    var text = read();
    // An address is short; a page selected whole is not one.
    window.webkit.messageHandlers.search.postMessage(JSON.stringify({ selected: text.length > 2048 ? '' : text }));
  }, true);
  // A press of the mouse and the link it was on, or then a key: what a new tab the page asks for
  // just after came of (popunders.rs, the Mac's PopupGestureRelay). A key is told only after the
  // mouse, so typing sends nothing.
  var mouse = false;
  function press(e) {
    if (!e.isTrusted || (e.type === 'keydown' && !mouse)) return;
    mouse = e.type === 'mousedown';
    var link = '';
    if (mouse) {
      var path = typeof e.composedPath === 'function' ? e.composedPath() : [];
      for (var i = 0; i < path.length; i++) {
        var tag = path[i].tagName ? path[i].tagName.toLowerCase() : '';
        if (tag !== 'a' && tag !== 'area') continue;
        try { link = typeof path[i].href === 'string' ? path[i].href : new URL(path[i].href.baseVal, path[i].baseURI).href; } catch (x) {}
        break;
      }
    }
    window.webkit.messageHandlers.search.postMessage(JSON.stringify({ press: mouse ? 'mouse' : 'key', link: link.slice(0, 2000) }));
  }
  addEventListener('mousedown', press, true);
  addEventListener('keydown', press, true);
})();
