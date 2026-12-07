// Reading mode: the page stripped down to the article. Run again, the page
// comes back as it was. Answers 'on', 'off', or 'none' when there is nothing
// to read. Runs in Search's own script world.
// shortcut: a small scorer, not the Mac app's Reader.swift; port that if pages it misses matter.
(function () {
  var was = window.__searchReader;
  if (was) {
    document.documentElement.replaceChild(was.body, document.body);
    was.sheets.forEach(function (s) { s.disabled = false; });
    was.style.remove();
    window.__searchReader = null;
    window.scrollTo(0, was.scroll);
    return 'off';
  }

  // Each paragraph speaks for the element holding it, and half for the one above.
  var scores = new Map();
  document.querySelectorAll('p, pre, blockquote').forEach(function (p) {
    var length = (p.innerText || '').trim().length;
    if (length < 40 || !p.parentElement) return;
    scores.set(p.parentElement, (scores.get(p.parentElement) || 0) + length);
    var above = p.parentElement.parentElement;
    if (above) scores.set(above, (scores.get(above) || 0) + length / 2);
  });
  var best = null, top = 0;
  scores.forEach(function (score, el) { if (score > top && el !== document.body) { top = score; best = el; } });
  var article = document.querySelector('article, [itemprop="articleBody"], main, [role="main"]');
  if (article && (scores.get(article) || 0) >= top * 0.6 || (article && best && article.contains(best))) best = article;
  if (!best || top < 250) return 'none';

  var content = best.cloneNode(true);
  content.querySelectorAll('script, style, noscript, iframe, form, nav, aside, footer, button, input, select, textarea, svg, dialog, [aria-hidden="true"], [hidden], [class*="share"], [class*="related"], [class*="comment"], [class*="newsletter"], [class*="promo"]')
    .forEach(function (el) { el.remove(); });
  content.querySelectorAll('*').forEach(function (el) {
    if (el.localName === 'img' && !el.getAttribute('src') && el.dataset.src) el.setAttribute('src', el.dataset.src);
    el.removeAttribute('style'); el.removeAttribute('class'); el.removeAttribute('id');
    el.removeAttribute('width'); el.removeAttribute('height');
  });

  var heading = document.querySelector('h1');
  var title = ((heading && heading.innerText) || document.title || '').trim();
  var body = document.createElement('body');
  var main = document.createElement('main');
  var first = content.querySelector('h1');
  if (!first || first.innerText.trim() !== title) {
    var h1 = document.createElement('h1');
    h1.textContent = title;
    main.appendChild(h1);
  }
  var site = document.createElement('p');
  site.className = 'site';
  site.textContent = location.hostname.replace(/^www\./, '');
  main.appendChild(site);
  while (content.firstChild) main.appendChild(content.firstChild);
  body.appendChild(main);

  var sheets = Array.prototype.filter.call(document.styleSheets, function (s) { return !s.disabled; });
  sheets.forEach(function (s) { s.disabled = true; });
  var style = document.createElement('style');
  style.textContent =
    ':root{color-scheme:light dark}' +
    'body{margin:0;background:Canvas;color:CanvasText;font:19px/1.65 Georgia,"Noto Serif","Noto Serif CJK TC",serif}' +
    'main{max-width:680px;margin:0 auto;padding:48px 24px 96px}' +
    'h1{font-size:1.8em;line-height:1.2;margin:0 0 8px}h2{font-size:1.3em;margin:32px 0 8px}' +
    '.site{color:GrayText;font:14px system-ui,sans-serif;margin:0 0 32px}' +
    'img,video,picture{max-width:100%;height:auto}figure{margin:24px 0}figcaption{color:GrayText;font-size:.8em}' +
    'pre{overflow:auto;font-size:.8em}a{color:inherit}' +
    'blockquote{margin:16px 0;padding-left:16px;border-left:3px solid GrayText}';
  document.head.appendChild(style);
  window.__searchReader = { body: document.body, sheets: sheets, style: style, scroll: window.scrollY };
  document.documentElement.replaceChild(body, document.body);
  window.scrollTo(0, 0);
  return 'on';
})();
