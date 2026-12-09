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
})();
