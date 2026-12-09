// The page scripts of the Mac's PageHands.swift and PageOutline.swift,
// as they are there. Run whole in Search's own world, then one of them
// called with its arguments as JSON (agent.rs).

    var ROLES = {button:1, link:1, checkbox:1, radio:1, switch:1, tab:1, menuitem:1, menuitemcheckbox:1,
      menuitemradio:1, option:1, combobox:1, textbox:1, searchbox:1, slider:1, spinbutton:1, listbox:1,
      heading:1, dialog:1, alertdialog:1, alert:1, treeitem:1, gridcell:1, iframe:1};
    var SEL = 'a[href],area[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable],' +
      '[role],[tabindex],h1,h2,h3,h4,h5,h6,iframe';
    // Fields once seen as secret stay secret: a "show password" button
    // turning one into a text field doesn't hand its value over.
    var SECRETS = globalThis.__searchSecrets || (globalThis.__searchSecrets = new WeakSet());
    function squash(s) { return String(s == null ? '' : s).replace(/\s+/g, ' ').trim().slice(0, 160); }
    function visible(el) {
      var r = el.getBoundingClientRect();
      if (r.width === 0 && r.height === 0) return false;
      if (el.checkVisibility && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
      return !el.closest('[aria-hidden=true],[inert]');
    }
    function role(el) {
      var r = (el.getAttribute('role') || '').trim().split(/\s+/)[0];
      if (r && r !== 'none' && r !== 'presentation') return r;
      var t = el.tagName.toLowerCase();
      if (t === 'a' || t === 'area') return el.hasAttribute('href') ? 'link' : 'generic';
      if (t === 'button' || t === 'summary') return 'button';
      if (t === 'select') return el.multiple || el.size > 1 ? 'listbox' : 'combobox';
      if (t === 'textarea') return 'textbox';
      if (/^h[1-6]$/.test(t)) return 'heading';
      if (t === 'iframe') return 'iframe';
      if (t === 'input') {
        return {checkbox: 'checkbox', radio: 'radio', range: 'slider', number: 'spinbutton', search: 'searchbox',
          submit: 'button', button: 'button', reset: 'button', image: 'button', file: 'button',
          color: 'button'}[(el.type || 'text').toLowerCase()] || 'textbox';
      }
      if (el.isContentEditable) return 'textbox';
      return 'generic';
    }
    function name(el) {
      var by = el.getAttribute('aria-labelledby'), t = el.tagName.toLowerCase(), s;
      if (by) {
        s = squash(by.split(/\s+/).map(function (id) {
          var n = document.getElementById(id); return n ? n.innerText || n.textContent : '';
        }).join(' '));
        if (s) return s;
      }
      if ((s = squash(el.getAttribute('aria-label')))) return s;
      if (/^(input|textarea|select)$/.test(t) && el.labels && el.labels.length &&
          (s = squash(Array.prototype.map.call(el.labels, function (l) { return l.innerText; }).join(' ')))) return s;
      if (t === 'input' && /^(submit|button|reset)$/i.test(el.type)) return squash(el.value || el.type);
      if (t === 'input' && /^image$/i.test(el.type)) return squash(el.alt || el.value);
      if (t === 'area') return squash(el.alt);
      if (t === 'iframe') return squash(el.title || el.src);
      if (!/^(input|textarea|select)$/.test(t)) {
        if ((s = squash(el.innerText))) return s;
        var img = el.querySelector('img[alt]');
        if (img && (s = squash(img.alt))) return s;
      }
      return squash(el.getAttribute('placeholder') || el.getAttribute('title'));
    }
    // A password, a card's number or code, a one-time code: by its type,
    // its autocomplete, or what its name and label say it is. Wrong the
    // safe way: a "passport" field is kept back too.
    function secret(el) {
      if (el.tagName !== 'INPUT' && el.tagName !== 'TEXTAREA') return false;
      if (SECRETS.has(el)) return true;
      var ac = (el.getAttribute('autocomplete') || '').toLowerCase();
      var said = [el.name, el.id, el.getAttribute('aria-label'), el.getAttribute('placeholder'),
        el.labels && el.labels.length ? el.labels[0].innerText : ''].join(' ');
      var yes = (el.type || '').toLowerCase() === 'password' ||
        /(^|\s)(cc-|one-time-code|current-password|new-password)/.test(ac) ||
        /pass|pwd|otp|one.?time|2fa|totp|verification.?code|security.?code|cvc|cvv|csc|card.?(number|num|no)|cc.?num|\bpin\b/i.test(said);
      // Forms' script watches for a "show password" swap from the first
      // secret on (FormRelay.script, watchSwaps).
      if (yes) { SECRETS.add(el); if (typeof globalThis.__searchWatchSwaps === 'function') globalThis.__searchWatchSwaps(); }
      return yes;
    }
    function editable(el) {
      if (el.isContentEditable) return true;
      if (el.tagName === 'TEXTAREA') return true;
      return el.tagName === 'INPUT' &&
        !/^(checkbox|radio|submit|button|reset|image|file|range|color|hidden)$/i.test(el.type || 'text');
    }
    function wanted(el) {
      var r = role(el);
      if (ROLES[r]) return r;
      var ti = el.getAttribute('tabindex');
      return ti !== null && +ti >= 0 ? r : null;
    }
    function candidates() {
      // The document's, then each open shadow root's: a closed one is the
      // page's own business.
      var out = [], roots = [document];
      while (roots.length) {
        var root = roots.shift();
        Array.prototype.push.apply(out, root.querySelectorAll(SEL));
        var all = root.querySelectorAll('*');
        for (var i = 0; i < all.length; i++) if (all[i].shadowRoot) roots.push(all[i].shadowRoot);
      }
      return out;
    }
    function described(el) {
      var s = el.tagName.toLowerCase();
      if (el.id) s += '#' + el.id;
      if (typeof el.className === 'string' && el.className.trim()) s += '.' + el.className.trim().split(/\s+/).slice(0, 2).join('.');
      return s;
    }

var READ = (function (key, snap, most, longest, withText) {
      var found = candidates(), els = [], nodes = [], cut = false, vw = innerWidth, vh = innerHeight;
      for (var i = 0; i < found.length; i++) {
        var el = found[i], r0 = wanted(el);
        if (!r0 || !visible(el)) continue;
        if (nodes.length >= most) { cut = true; break; }
        var r = el.getBoundingClientRect(), n = { e: els.length, role: r0, name: name(el) };
        if (r0 === 'heading') n.level = +(el.getAttribute('aria-level') || el.tagName.slice(1)) || 2;
        if (/^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName) && !/^(submit|button|reset|image|checkbox|radio)$/i.test(el.type || '')) {
          if (secret(el)) { n.redacted = true; n.filled = !!el.value; } else n.value = String(el.value).slice(0, 500);
        } else if (el.isContentEditable) n.value = String(el.innerText).slice(0, 500);
        if (/^(checkbox|radio)$/i.test(el.type || '') && el.tagName === 'INPUT') n.checked = el.checked;
        ['checked', 'expanded', 'selected', 'pressed'].forEach(function (k) {
          var v = el.getAttribute('aria-' + k); if (v === 'true' || v === 'false') n[k] = v === 'true';
        });
        if (el.disabled || el.getAttribute('aria-disabled') === 'true') n.disabled = true;
        if (el.readOnly) n.readonly = true;
        if (el.tagName === 'A' && el.href) n.href = String(el.href).slice(0, 300);
        if (el.getRootNode() !== document) n.shadow = true;
        n.box = [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
        n.inView = r.bottom > 0 && r.right > 0 && r.top < vh && r.left < vw;
        els.push(el); nodes.push(n);
      }
      globalThis[key] = { snap: snap, els: els };
      var out = { url: location.href, title: document.title, nodes: nodes, nodesTruncated: cut,
        viewport: { width: vw, height: vh, scrollY: Math.round(scrollY),
          scrollHeight: document.documentElement ? document.documentElement.scrollHeight : 0 } };
      if (withText) {
        var text = document.body ? document.body.innerText : '';
        out.textTruncated = text.length > longest;
        out.text = text.slice(0, longest);
      }
      return JSON.stringify(out);
    });

var TOUCH = (function (key, snap, i, how, text, replace, strict) {
      function no(code, message) { return JSON.stringify({ error: code, message: message }); }
      // The press about to come takes the focus from the field that has it,
      // and a page may draw the element again as the field lets go: Apple's
      // contact form puts a new text node in its button's label on every
      // blur. WebKit, Safari's too, gives no click to a press whose text
      // node is gone when it ends, so Send message did nothing; Chrome and
      // Firefox click (w3c/pointerevents#576). For an agent's click only, a
      // press and release that both land on the element, while the element
      // itself was drawn again, and bring no click get the element's click.
      // Only then: a page that merely hides the click from us must not see
      // its button pressed twice. The watch ends at the first release, or
      // after a second if the press never comes (a stopped agent).
      function watchPress(el) {
        var pressed = false, clicked = false, redrawn = false, seen = null;
        function on(e) { return e.composedPath ? e.composedPath().indexOf(el) >= 0 : el.contains(e.target); }
        function down(e) {
          pressed = on(e);
          if (pressed && !seen) {
            seen = new MutationObserver(function () { redrawn = true; });
            seen.observe(el, { childList: true, characterData: true, subtree: true });
          }
        }
        function click(e) { if (on(e)) clicked = true; }
        function up(e) {
          if (seen && seen.takeRecords().length) redrawn = true;
          var landed = pressed && redrawn && on(e);
          setTimeout(function () {
            done();
            if (landed && !clicked && el.isConnected && !el.disabled) el.click();
          }, 0);
        }
        function done() {
          removeEventListener('mousedown', down, true);
          removeEventListener('mouseup', up, true);
          removeEventListener('click', click, true);
          if (seen) seen.disconnect();
          clearTimeout(late);
        }
        addEventListener('mousedown', down, true);
        addEventListener('mouseup', up, true);
        addEventListener('click', click, true);
        var late = setTimeout(done, 1000);
      }
      var kept = globalThis[key];
      if (!kept || kept.snap !== snap) return no('stale_element', 'The page has changed since that read_page');
      var el = kept.els[i];
      if (!el || !el.isConnected) return no('detached', 'That element is no longer in the page');
      // Choosing a file is a person's to do: never from here.
      if (strict && el.tagName === 'INPUT' && /^file$/i.test(el.type || '')) return no('file_input', 'Choosing files is left to you');
      if (how === 'click') {
        if (el.disabled) return no('disabled', 'That element is disabled');
        el.scrollIntoView({ block: 'center', inline: 'center' });
        var r = el.getBoundingClientRect();
        if (!r.width || !r.height || !visible(el)) return no('not_visible', 'That element is hidden');
        var x = r.left + r.width / 2, y = r.top + r.height / 2;
        if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) return no('out_of_view', 'That element cannot be scrolled into view');
        var hit = document.elementFromPoint(x, y);
        while (hit && hit.shadowRoot) {
          var deeper = hit.shadowRoot.elementFromPoint(x, y);
          if (!deeper || deeper === hit) break;
          hit = deeper;
        }
        var label = hit && hit.closest ? hit.closest('label') : null;
        if (!hit || !(hit === el || el.contains(hit) || (label && label.control === el)))
          return no('obscured', 'Covered by ' + (hit ? described(hit) : 'nothing at its middle'));
        if (strict && label && label.control && label.control.tagName === 'INPUT' && /^file$/i.test(label.control.type || ''))
          return no('file_input', 'Choosing files is left to you');
        // A selector naming exactly this element, for the bench's real click;
        // none inside a shadow root, which a selector can't reach.
        var q = null;
        if (el.getRootNode() === document) {
          var parts = [];
          for (var n = el; n && n !== document.documentElement; n = n.parentElement) {
            var k = 1;
            for (var p = n.previousElementSibling; p; p = p.previousElementSibling) if (p.tagName === n.tagName) k++;
            parts.unshift(n.tagName.toLowerCase() + ':nth-of-type(' + k + ')');
          }
          parts.unshift('html');
          q = parts.join(' > ');
          if (document.querySelector(q) !== el) q = null;
        }
        watchPress(el);
        return JSON.stringify({ ok: true, selector: q, at: [Math.round(x), Math.round(y)] });
      }
      if (how === 'press') { el.click(); return JSON.stringify({ ok: true }); }
      if (how === 'scroll') {
        el.scrollIntoView({ block: 'center', inline: 'nearest' });
        return JSON.stringify({ ok: true, scrollY: Math.round(scrollY) });
      }
      // Whether a checkbox, radio or switch is on: for fill, which clicks
      // one only when it isn't already as asked.
      if (how === 'state') {
        var on = el.tagName === 'INPUT' && /^(checkbox|radio)$/i.test(el.type || '') ? el.checked
          : el.getAttribute('aria-checked') === 'true' || el.getAttribute('aria-pressed') === 'true' ||
            el.getAttribute('aria-selected') === 'true';
        return JSON.stringify({ ok: true, on: !!on });
      }
      // A list to choose from: the option whose label (or value) is the text,
      // chosen as a person's pick is, with the events that follow one.
      if (el.tagName === 'SELECT' && (how === 'set' || how === 'verify')) {
        if (el.disabled) return no('not_editable', 'That list is disabled');
        var wantOpt = String(text == null ? '' : text).replace(/\s+/g, ' ').trim().toLowerCase();
        var opts = Array.prototype.slice.call(el.options);
        var opt = opts.filter(function (o) { return o.label.replace(/\s+/g, ' ').trim().toLowerCase() === wantOpt; })[0] ||
          opts.filter(function (o) { return o.value.toLowerCase() === wantOpt; })[0];
        if (!opt) return no('no_option', 'No option says that: ' + opts.slice(0, 12).map(function (o) { return o.label.trim(); }).join(', ') +
          (opts.length > 12 ? ', … (' + opts.length + ' in all)' : ''));
        if (opt.disabled) return no('not_editable', 'That option is disabled');
        if (how === 'set' && !opt.selected) {
          el.focus();
          opt.selected = true;
          el.dispatchEvent(new Event('input', { bubbles: true }));
          el.dispatchEvent(new Event('change', { bubbles: true }));
        }
        return JSON.stringify({ ok: true, verified: opt.selected, chose: opt.label.trim().slice(0, 80) });
      }
      if (!editable(el) && !(how === 'submit' && el.tagName === 'SELECT')) return no('not_editable', 'That element is not a text field');
      if (el.disabled || el.readOnly) return no('not_editable', 'That field is disabled or read-only');
      var before = el.isContentEditable ? el.textContent : el.value;
      var want = replace ? text : before + text;
      if (how === 'focus') {
        el.scrollIntoView({ block: 'center', inline: 'nearest' });
        el.focus();
        if (replace) {
          if (el.isContentEditable) getSelection().selectAllChildren(el);
          else if (el.select) el.select();
        } else if (!el.isContentEditable && el.setSelectionRange) {
          try { el.setSelectionRange(el.value.length, el.value.length); } catch (e) {}
        }
        // What the field should hold once typed into, kept here when it is
        // secret: what it held before is not for whoever asked.
        if (secret(el)) { kept.want = want; return JSON.stringify({ ok: true, want: null }); }
        return JSON.stringify({ ok: true, want: want });
      }
      if (how === 'set') {
        el.focus();
        // Through the field's own setter, with the events a keystroke fires,
        // as ./bench type does, so frameworks notice.
        if (el.isContentEditable) {
          el.textContent = want;
          el.dispatchEvent(new InputEvent('input', { bubbles: true, data: text, inputType: 'insertText' }));
        } else {
          var proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
          var setter = Object.getOwnPropertyDescriptor(proto, 'value');
          if (setter && setter.set) setter.set.call(el, want); else el.value = want;
          el.dispatchEvent(new Event('input', { bubbles: true }));
          el.dispatchEvent(new Event('change', { bubbles: true }));
        }
      }
      if (how === 'submit') {
        var form = el.form || el.closest('form');
        if (!form) return no('no_form', 'That field is in no form');
        if (form.requestSubmit) form.requestSubmit(); else form.submit();
        return JSON.stringify({ ok: true });
      }
      var got = el.isContentEditable ? el.textContent : el.value;
      var expected = how === 'verify' ? (text === null ? kept.want : text) : want;
      var out = { ok: true, verified: got === expected };
      if (!out.verified && !secret(el)) out.holds = String(got).slice(0, 500);
      return JSON.stringify(out);
    });

var CHECK = (function (c) {
      var ok = true;
      try {
        if (c.text != null) ok = ok && !!document.body && document.body.innerText.indexOf(c.text) !== -1;
        if (c.url != null) ok = ok && location.href.indexOf(c.url) !== -1;
        if (c.selector != null) { var e = document.querySelector(c.selector); ok = ok && !!e && visible(e); }
        if (c.role != null || c.name != null) {
          var want = c.name == null ? null : String(c.name).toLowerCase();
          ok = ok && candidates().some(function (el) {
            var r = wanted(el);
            return r && (c.role == null || r === c.role) &&
              (want == null || name(el).toLowerCase().indexOf(want) !== -1) && visible(el);
          });
        }
      } catch (e) {
        return JSON.stringify({ error: 'bad_condition', message: String(e && e.message || e) });
      }
      return JSON.stringify({ met: c.gone ? !ok : ok, url: location.href, title: document.title });
    });

    function masked() {
      var out = [], roots = [document];
      var hosts = /^(ARTICLE|ASIDE|BLOCKQUOTE|DIV|FOOTER|H[1-6]|HEADER|MAIN|NAV|P|SECTION|SPAN)$/;
      while (roots.length) {
        var root = roots.shift(), all = root.querySelectorAll('*');
        for (var i = 0; i < all.length; i++) {
          var el = all[i], t = el.tagName;
          if (el.shadowRoot) roots.push(el.shadowRoot);
          if (/^(IFRAME|FRAME|EMBED|OBJECT|PORTAL|FENCEDFRAME)$/.test(t)) { out.push(el); continue; }
          if ((t === 'INPUT' || t === 'TEXTAREA') && secret(el)) { out.push(el); continue; }
          if (el.shadowRoot || el.children.length || (el.textContent || '').trim()) continue;
          var r = el.getBoundingClientRect();
          if (!r.width || !r.height) continue;
          if (t.indexOf('-') > 0 || (hosts.test(t) && r.width <= 800 && r.height <= 300)) out.push(el);
        }
      }
      return out;
    }
    function boxes(els) {
      var out = [];
      els.forEach(function (el) {
        var r = el.getBoundingClientRect();
        if (r.width && r.height) out.push([r.left - 2, r.top - 2, r.width + 4, r.height + 4]);
      });
      return out;
    }

var HIDDEN = (function (key) {
          var els = masked(), kept = [];
          els.forEach(function (el) {
            kept.push([el, el.style.getPropertyValue('opacity'), el.style.getPropertyPriority('opacity')]);
            el.style.setProperty('opacity', '0', 'important');
          });
          globalThis[key] = kept;
          return JSON.stringify({ boxes: boxes(els), width: innerWidth, height: innerHeight });
        });

var SHOWN = (function (key) {
          var kept = globalThis[key] || [];
          kept.forEach(function (k) {
            if (k[1]) k[0].style.setProperty('opacity', k[1], k[2]); else k[0].style.removeProperty('opacity');
          });
          globalThis[key] = null;
          return JSON.stringify({ shown: kept.length });
        });

var LOCATE = (function (key, snap, next, how, want) {
          function no(code, message) { return JSON.stringify({ error: code, message: message }); }
          var el = null, hits = 0, said = JSON.stringify(String(want).slice(0, 80));
          if (how === 'css') {
            var all;
            try { all = document.querySelectorAll(want); } catch (e) { return no('bad_selector', 'Not a CSS selector: ' + said); }
            for (var i = 0; i < all.length; i++) if (visible(all[i])) { hits++; if (!el) el = all[i]; }
            if (!el && all.length) return no('not_visible', 'What ' + said + ' matches is hidden');
          } else {
            var w = squash(want).toLowerCase(), exact = [], part = [];
            if (!w) return no('bad_request', 'Say what the element says');
            candidates().forEach(function (c) {
              var r = wanted(c);
              if (!r || !visible(c)) return;
              var n = name(c).toLowerCase();
              if (n === w) exact.push(c); else if (n.indexOf(w) !== -1) part.push(c);
            });
            var pool = exact.length ? exact : part;
            hits = pool.length;
            el = pool.filter(function (c) { return wanted(c) !== 'heading'; })[0] || pool[0] || null;
          }
          if (!el) return no('not_found', 'Nothing visible on the page ' + (how === 'css' ? 'matches ' : 'says ') + said);
          var out = { ok: true, role: wanted(el) || role(el), name: name(el).slice(0, 80) };
          var kept = globalThis[key];
          if (kept && kept.snap === snap) { kept.els.push(el); out.snap = snap; out.index = kept.els.length - 1; }
          else { globalThis[key] = { snap: next, els: [el] }; out.snap = next; out.index = 0; }
          return JSON.stringify(out);
        });

var TEXT = (function (css, longest) {
          function no(code, message) { return JSON.stringify({ error: code, message: message }); }
          var el = document.body;
          if (css) {
            var all, said = JSON.stringify(String(css).slice(0, 80));
            try { all = document.querySelectorAll(css); } catch (e) { return no('bad_selector', 'Not a CSS selector: ' + said); }
            el = null;
            for (var i = 0; i < all.length && !el; i++) if (visible(all[i])) el = all[i];
            if (!el) return no('not_found', 'Nothing visible on the page matches ' + said);
          }
          var text = el ? String(el.innerText || '') : '';
          var out = { text: text.slice(0, longest), url: location.href, title: document.title };
          if (text.length > longest) out.cut = text.length;
          return JSON.stringify(out);
        });

var SCROLL = (function (dx, dy, to) {
          if (to === 'top') scrollTo(scrollX, 0);
          else if (to === 'bottom') scrollTo(scrollX, document.documentElement.scrollHeight);
          else scrollBy(dx, dy);
          return JSON.stringify({ scrollX: Math.round(scrollX), scrollY: Math.round(scrollY), height: innerHeight,
            scrollHeight: document.documentElement ? document.documentElement.scrollHeight : 0 });
        });

var OUTLINE = (function (key, snap, o) {
      'use strict';
      var mode = o.mode || 'see';
      var most = Math.max(1, o.most || 60), depth = Math.max(1, o.depth || 1);
      var want = String(o.want || '').toLowerCase().trim();
      var open_ = (o.open || []).map(function (s) { return String(s).replace(/^§/, ''); });
      var mark = String(o.mark || '');
      // Words match from the start of a word: "search" finds Search and
      // searched, not research.
      var wantRe = want ? new RegExp('(^|[^\\p{L}\\p{N}])' + want.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'iu') : null;
      function has(t) { return !!wantRe && wantRe.test(String(t || '')); }
      // Where a link goes, without its query and fragment: a token there is
      // not for finding by guessing it.
      function bare(h) { return String(h || '').split(/[?#]/)[0]; }
      var high = innerHeight, wide = innerWidth;
      var PRESS = 'a[href],button,input:not([type=hidden]),select,textarea,summary,[contenteditable=""],[contenteditable=true],' +
        '[role=button],[role=link],[role=tab],[role=menuitem],[role=checkbox],[role=radio],[role=switch],[role=textbox],' +
        '[role=combobox],[role=option],[role=slider]';
      var TAGS = { HEADER: 'banner', NAV: 'nav', MAIN: 'main', ASIDE: 'aside', FOOTER: 'footer', FORM: 'form', DIALOG: 'dialog', SEARCH: 'search' };
      var LANDS = { banner: 'banner', navigation: 'nav', main: 'main', complementary: 'aside', contentinfo: 'footer',
        form: 'form', search: 'search', dialog: 'dialog', alertdialog: 'dialog', region: 'region' };
      var BLOCK = /^(P|DIV|LI|TR|TD|TH|DD|DT|SECTION|ARTICLE|BLOCKQUOTE|PRE|FIGCAPTION|BR|HR|TABLE|UL|OL|DL|FORM|HEADER|FOOTER|NAV|ASIDE|MAIN)$/;
      var SKIP = /^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|HEAD|META|LINK)$/;
      var LIMIT = 60000, visited = 0;

      // Cut short without splitting a character in two: half of one is a
      // string WebKit won't hand back.
      function trim(t, n) {
        if (t.length <= n) return t;
        t = t.slice(0, n - 1);
        return (/[\uD800-\uDBFF]$/.test(t) ? t.slice(0, -1) : t) + '…';
      }
      // The mark's characters never come from the page.
      function flat(t) { return String(t == null ? '' : t).replace(/[\u0001\u0002]/g, '').replace(/\s+/g, ' ').trim(); }
      function cut(t, n) { return trim(flat(t), n || 70); }
      function count(t) { var m = t.match(/\S+/g); return m ? m.length : 0; }
      function slug(t) {
        var s = flat(t).toLowerCase().normalize('NFKD').replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
        return s.slice(0, 24).replace(/-+$/, '');
      }

      // An icon drawn from a font of ligatures: its words are the icon's
      // name ("chevron_right"), not anything the page says.
      var ICON = '.material-icons,.material-icons-outlined,.material-icons-round,.material-icons-sharp,.material-symbols-outlined,' +
        '.material-symbols-rounded,.material-symbols-sharp,.google-material-icons,.google-symbols,mat-icon';
      function icon(el) { return el.matches && el.matches(ICON) && /^[a-z0-9_]+$/.test(flat(el.textContent)); }
      function textOf(el) {
        if (!el.querySelector || !el.querySelector(ICON)) return el.innerText;
        var copy = el.cloneNode(true);
        Array.prototype.forEach.call(copy.querySelectorAll(ICON), function (i) { if (icon(i)) i.remove(); });
        return flat(copy.textContent) || el.innerText;
      }
      function choice(el) {
        var r = el.getAttribute('role');
        return (el.tagName === 'INPUT' && /^(checkbox|radio)$/.test(el.type)) || r === 'checkbox' || r === 'radio';
      }
      function called(el) {
        var t = el.getAttribute('aria-label');
        var by = el.getAttribute('aria-labelledby');
        if (!t && by) t = by.split(/\s+/).map(function (i) { var e = document.getElementById(i); return e ? e.innerText : ''; }).join(' ');
        if (!t && el.labels && el.labels.length) t = textOf(el.labels[0]);
        if (!t && el.tagName === 'INPUT' && /^(submit|button|reset)$/i.test(el.type)) t = el.value;
        if (!t && !/^(INPUT|SELECT|TEXTAREA)$/.test(el.tagName)) t = textOf(el);
        var img = !flat(t) && el.querySelector && el.querySelector('img[alt]');
        return cut(t || el.getAttribute('placeholder') || el.getAttribute('title') || el.getAttribute('alt') || (img && img.alt) || el.getAttribute('name'));
      }

      // The choices asked together, and what they answer: a radiogroup or
      // fieldset by its own name, or else the nearest element around them
      // that also holds the words of a question.
      function group(el) {
        var g = el.closest('[role=radiogroup],[role=group],fieldset');
        if (g) return g;
        var sel = el.type === 'radio' || el.getAttribute('role') === 'radio' ? 'input[type=radio],[role=radio]' : 'input[type=checkbox],[role=checkbox]';
        for (var up = el.parentElement, i = 0; up && i < 6; up = up.parentElement, i++) {
          if (up.querySelectorAll(sel).length > 1) return up;
        }
        return null;
      }
      var questions = [];
      function question(el) {
        var g = group(el);
        if (!g) return null;
        for (var k = 0; k < questions.length; k++) if (questions[k].g === g) return questions[k].text ? questions[k] : null;
        var q = g.getAttribute('aria-label') || '';
        var by = g.getAttribute('aria-labelledby');
        if (!q && by) q = by.split(/\s+/).map(function (i) { var e = document.getElementById(i); return e ? e.innerText : ''; }).join(' ');
        if (!q && g.tagName === 'FIELDSET' && g.querySelector('legend')) q = g.querySelector('legend').innerText;
        for (var up = g, i = 0; !flat(q) && up && i < 5; up = up.parentElement, i++) {
          var asked = (up.innerText || '').split('\n').filter(function (l) { return /\?\s*$/.test(l); });
          if (asked.length) q = asked[asked.length > 1 && up !== g ? 0 : asked.length - 1];
        }
        var found = { g: g, text: cut(q, 110) };
        questions.push(found);
        return found.text ? found : null;
      }
      function kind(el) {
        var r = el.getAttribute('role');
        if (r) return r;
        var tag = el.tagName.toLowerCase();
        if (tag === 'a') return 'link';
        if (tag === 'input') {
          return { checkbox: 'checkbox', radio: 'radio', submit: 'button', button: 'button', reset: 'button', image: 'button',
            range: 'slider', file: 'file', search: 'searchbox' }[(el.type || '').toLowerCase()] || 'textbox';
        }
        if (tag === 'textarea' || el.isContentEditable) return 'textbox';
        if (tag === 'summary') return 'button';
        return tag;
      }
      function family(k) {
        return k === 'link' ? 'links' : /^(textbox|searchbox|select|checkbox|radio|slider|file|combobox|switch)$/.test(k) ? 'fields' : 'buttons';
      }

      // The controls printed, numbered in the order printed: the element
      // list touch works on.
      var printed = [];
      function ref(el) {
        var at = printed.indexOf(el);
        if (at < 0) { at = printed.length; printed.push(el); }
        return '[\u0001' + mark + at + '\u0002]';
      }
      function where(el) {
        var r = el.getBoundingClientRect();
        return r.bottom < 0 ? ' ↑' : r.top > high ? ' ↓' : '';
      }
      function control(el) {
        var k = kind(el), line = ref(el) + ' ' + k + ' "' + called(el) + '"';
        if (/^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName) && !/^(checkbox|radio|submit|button|reset|image)$/i.test(el.type || '')) {
          if (secret(el)) line += el.value ? ' (secret, filled)' : ' (secret, empty)';
          else line += ' =' + JSON.stringify(cut(el.value, 40));
        }
        if (el.checked || el.getAttribute('aria-checked') === 'true' || el.getAttribute('aria-selected') === 'true') line += ' checked';
        if (el.getAttribute('aria-expanded') === 'false') line += ' collapsed';
        if (el.disabled || el.getAttribute('aria-disabled') === 'true') line += ' disabled';
        if (el.tagName === 'A') {
          var to = el.href;
          if (to.indexOf(location.origin) === 0) to = to.slice(location.origin.length);
          line += ' → ' + trim(flat(to), 60);
        }
        return line + where(el);
      }

      // Whether an element has a box on the page: 1 yes, 0 no, 2 for one
      // laid out as display:contents, which has none of its own while its
      // children do. As read_page counts it: see-through is not shown.
      function shown(el) {
        if (el.checkVisibility ? el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) : el.getClientRects().length) return 1;
        return getComputedStyle(el).display === 'contents' ? 2 : 0;
      }

      // ---- the tree

      var ids = { page: 1 };
      function node(type, label, el, level) {
        return { type: type, label: label, el: el, level: level || 0, kids: [], controls: [], text: [], chars: 0,
          words: 0, links: 0, buttons: 0, fields: 0, hidden: 0, collapsed: 0, rows: 0, preview: '', prose: '', samples: [], id: '' };
      }
      var root = node('page', document.title, document.body);
      root.id = 'page';
      var stack = [root];
      function top() { return stack[stack.length - 1]; }
      function adopt(n, base, under) {
        var s = slug(base) || n.type;
        if (ids[s]) { ids[s]++; s += '-' + ids[s]; } else ids[s] = 1;
        n.id = s;
        (under || top()).kids.push(n);
      }
      // A landmark is part of the page or of the landmark around it, never
      // of the heading before it: the footer after the last h2 isn't its.
      function outer() {
        for (var i = stack.length - 1; i > 0; i--) if (stack[i].type !== 'heading') return stack[i];
        return root;
      }
      function say(n, t) {
        if (n.chars < 20000) { n.text.push(t); n.chars += t.length; }
      }

      var attention = [], overlays = [], matches = [];

      // Five or more element children shaped alike (the same tag and first
      // class) that are at least a quarter of them. A row can be more than
      // one element: Hacker News gives each story three table rows. The
      // row starts at the shape that names itself (a class over none) and
      // runs to the next one.
      function shape(k) { return k.tagName + '.' + (k.classList[0] || ''); }
      function listy(el) {
        var kids = el.children;
        // A paragraph full of links is writing, whatever its links say.
        if (kids.length < 5 || /^(P|SELECT|DATALIST|svg)$/.test(el.tagName)) return null;
        var seen = {}, order = [], top_ = 0, paragraphs = 0;
        for (var i = 0; i < kids.length; i++) {
          if (SKIP.test(kids[i].tagName) || shown(kids[i]) !== 1) continue;
          var s = shape(kids[i]);
          // Paragraphs are writing, not rows; a landmark (a named section)
          // is a part of the page.
          if (kids[i].tagName === 'P') { paragraphs++; continue; }
          if (landmark(kids[i])) continue;
          if (!seen[s]) { seen[s] = 0; order.push(s); }
          if (++seen[s] > top_) top_ = seen[s];
        }
        // As many paragraphs as rows, and the rows are an article's parts
        // (a heading's wrapper, a figure) between its writing: sections.
        if (top_ < 5 || top_ < kids.length / 4 || paragraphs >= top_) return null;
        var near = order.filter(function (s) { return seen[s] >= 5 && seen[s] >= top_ * 0.8; });
        return near.filter(function (s) { return !/\.$/.test(s); })[0] || near[0];
      }
      // A list is called what its element is: its label, its id, or its
      // most particular class (the longest).
      function listName(el) {
        function specific(e) {
          return e ? Array.prototype.reduce.call(e.classList, function (a, c) { return c.length > a.length ? c : a; }, '') : '';
        }
        var p = el.parentElement;
        return el.getAttribute('aria-label') || el.id || specific(el) || (p && (p.id || specific(p))) || '';
      }

      function landmark(el) {
        var r = el.getAttribute('role');
        var t = r ? LANDS[r] : TAGS[el.tagName];
        if (!t && el.tagName === 'SECTION') t = 'region';
        if (!t) return null;
        // A region only with a name, a form only with somewhere to type.
        if (t === 'region' && !el.getAttribute('aria-label') && !el.getAttribute('aria-labelledby')) return null;
        if (t === 'form' && !r && !el.getAttribute('aria-label') && !el.querySelector('input:not([type=hidden]),textarea,select')) return null;
        return t;
      }
      function heading(el) {
        if (/^H[1-6]$/.test(el.tagName)) return +el.tagName[1];
        if (el.getAttribute('role') === 'heading') return +(el.getAttribute('aria-level') || 2);
        return 0;
      }

      var inside = 0;   // within a control: its words count, nothing in it is another control
      var rowDepth = 0; // within a list's row: a heading there is the row's words, not a section
      var naming = 0;   // within a heading: its words are its name, not the section's

      function walk(parent) {
        var kids = parent.shadowRoot ? parent.shadowRoot.childNodes :
          parent.tagName === 'SLOT' ? parent.assignedNodes({ flatten: true }) : parent.childNodes;
        for (var i = 0; i < kids.length; i++) visit(kids[i]);
      }

      function visit(el) {
        if (el.nodeType === 3) {
          if (naming) return;
          var t = flat(el.data);
          if (!t) return;
          var here = top();
          here.words += count(t);
          if (!here.preview && t.length > 2) here.preview = t;
          // Sentence-long words outside any link: what a row says, as
          // against who said it.
          if (!inside && !here.prose && count(t) >= 6) here.prose = t;
          say(here, t);
          if (want && !inside && matches.length < 40 && has(t)) matches.push({ n: here, t: t });
          return;
        }
        if (el.nodeType !== 1 || SKIP.test(el.tagName) || ++visited > LIMIT) return;
        var box = shown(el);
        if (!box) return;
        if (icon(el)) return;
        var depthIn = stack.length, wasInside = inside, n;

        // A frame is named, never read: whoever's it is, its inside isn't
        // this page's to hand over.
        if (el.tagName === 'IFRAME' || el.tagName === 'FRAME') {
          var host = '';
          try { host = new URL(el.src, location.href).host; } catch (e) {}
          n = node('frame', host, el);
          adopt(n, 'frame-' + host);
          return;
        }

        // Closed: its words are in the page all the same, and
        // read_section gives them.
        if (el.tagName === 'DETAILS' && !el.open) {
          var summary = el.querySelector('summary');
          n = node('collapsed', summary ? cut(summary.innerText, 80) : 'details', el);
          adopt(n, n.label);
          // Its words as they would show, from a copy without what never
          // shows at any depth: scripts (often JSON), styles, fields, hidden.
          var copy = el.cloneNode(true);
          Array.prototype.forEach.call(copy.querySelectorAll('script,style,noscript,template,textarea,input,select,[hidden],[aria-hidden=true]'),
            function (c) { c.remove(); });
          var copied = copy.querySelector('summary');
          if (copied) copied.remove();
          var inner = copy.textContent || '';
          n.hidden = count(inner);
          if (summary) n.controls.push(summary);
          top().collapsed++;
          say(n, flat(inner));
          if (want && matches.length < 40) {
            if (summary && has(n.label)) matches.push({ n: n, el: summary });
            else if (has(inner)) matches.push({ n: n, t: flat(inner), hidden: true });
          }
          return;
        }

        var land = landmark(el);
        var level = land ? 0 : heading(el);
        if (land) {
          var by = el.getAttribute('aria-labelledby');
          n = node(land, el.getAttribute('aria-label') || (by ? cut(by.split(/\s+/).map(function (i) {
            var e = document.getElementById(i); return e ? e.innerText : ''; }).join(' '), 80) : ''), el);
          if (land === 'dialog' && !n.label) n.label = cut(el.innerText, 60);
          // A section that starts with a heading of its own is that
          // heading's part of the page: it closes the one before as the
          // heading would.
          var first = land === 'region' && el.querySelector('h1,h2,h3,h4,h5,h6');
          if (first) {
            while (top().type === 'heading' && top().level >= +first.tagName[1]) stack.pop();
            depthIn = stack.length;
          }
          // A named section is called by its name: §history.
          var base = !n.label ? land : land === 'region' || slug(n.label) === land ? n.label : land + '-' + n.label;
          adopt(n, base, /^(banner|nav|main|aside|footer|search|dialog)$/.test(land) ? outer() : null);
          stack.push(n);
          if (land === 'dialog') attention.push(n);
        } else if (level && !inside && !rowDepth) {
          while (top().type === 'heading' && top().level >= level) stack.pop();
          n = node('heading', cut(el.innerText, 80), el, level);
          adopt(n, n.label);
          stack.push(n);
          if (want && has(n.label)) matches.push({ n: n, head: true, t: n.label });
          // Its words are its name; a link in it is the section's.
          naming++;
          walk(el);
          naming--;
          return;
        }

        if (!inside && el.matches(PRESS)) {
          var r = el.getBoundingClientRect();
          if (r.width >= 1 && r.height >= 1) {
            top()[family(kind(el))]++;
            top().controls.push(el);
            if (el.getAttribute('aria-expanded') === 'false') top().collapsed++;
            if (want && matches.length < 40 && (has(called(el)) || has(bare(el.href)))) matches.push({ n: top(), el: el });
            inside++;
          }
        }
        // What a text field holds is said on its line, never as words.
        if (el.tagName === 'TEXTAREA') { inside = wasInside; return; }

        // Something laid over the page: fixed in place, and either over the
        // middle of the screen (a modal, a sign-up wall) or along the
        // bottom (a cookie notice, a chat). Only boxes already big enough
        // are asked their style.
        if (box === 1 && !inside && land !== 'dialog' && overlays.length < 3) {
          var b = el.getBoundingClientRect();
          var w = Math.max(0, Math.min(b.right, wide) - Math.max(b.left, 0)), h = Math.max(0, Math.min(b.bottom, high) - Math.max(b.top, 0));
          var middle = b.left < wide / 2 && b.right > wide / 2 && b.top < high / 2 && b.bottom > high / 2;
          var bottom = b.top > high * 0.3 && b.bottom >= high * 0.85;
          if (w * h > wide * high * 0.04 && w * h < wide * high * 0.98 && (middle || bottom) &&
              !overlays.some(function (x) { return x.contains(el); })) {
            var style = getComputedStyle(el);
            if (style.position === 'fixed' && style.pointerEvents !== 'none') overlays.push(el);
          }
        }

        var r0 = el.getAttribute('role');
        if ((r0 === 'alert' || el.getAttribute('aria-live') === 'assertive') && flat(el.innerText)) {
          attention.push({ type: 'alert', label: cut(el.innerText, 120) });
        }
        if (el.tagName === 'INPUT' || el.tagName === 'SELECT') {
          var invalid = el.getAttribute('aria-invalid') === 'true';
          try { invalid = invalid || el.matches(':user-invalid'); } catch (e) {}
          if (invalid) attention.push({ type: 'error', el: el, label: el.validationMessage || errorText(el) });
        }

        var rows = !inside && !land && listy(el);
        if (rows) {
          n = node('list', el.getAttribute('aria-label') || '', el);
          adopt(n, listName(el) || (top().id !== 'page' ? top().id + '-list' : 'list'));
          stack.push(n);
          // Every child node, words between rows included: they are the
          // row's before them, or the list's before the first.
          var kids = el.childNodes, item = null;
          for (var j = 0; j < kids.length; j++) {
            var it = kids[j];
            if (it.nodeType === 1 && shape(it) === rows) {
              if (item) close(n, item);
              if (!shown(it)) { item = null; continue; }
              item = node('item', '', it);
              n.kids.push(item);
              n.rows++;
              item.id = n.id + '/' + n.rows;
              stack.length = stack.indexOf(n) + 1;
              stack.push(item);
            }
            if (item) rowDepth++;
            visit(it); // before the first row, into the list; after, into its row
            if (item) rowDepth--;
          }
          if (item) close(n, item);
          stack.length = depthIn;
          inside = wasInside;
          return;
        }

        if (BLOCK.test(el.tagName)) say(top(), '\n');
        walk(el);
        inside = wasInside;
        if (land) stack.length = depthIn;
      }
      // A row is named by what it says first: its first control with
      // words, or its first words.
      function close(list, item) {
        if (!item.words && !controlsIn(item).length) {
          list.kids.splice(list.kids.indexOf(item), 1);
          list.rows--;
          return;
        }
        var named = controlsIn(item).filter(function (c) { return called(c).length > 2; })[0];
        var says = item.prose || '';
        item.label = cut(named ? called(named) + (says && says.indexOf(called(named)) < 0 ? ': ' + says : '') : item.preview, 80);
        item.lead = named || controlsIn(item)[0] || null;
        if (list.samples.length < 2 && item.label) list.samples.push(trim(item.label, 40));
      }
      function errorText(el) {
        var id = el.getAttribute('aria-errormessage') || el.getAttribute('aria-describedby');
        var e = id && document.getElementById(id.split(/\s+/)[0]);
        return e ? cut(e.innerText, 100) : 'invalid';
      }
      function controlsIn(n) {
        return n.kids.reduce(function (all, k) { return all.concat(controlsIn(k)); }, n.controls.slice());
      }

      if (document.body) visit(document.body);

      // Totals: each section with everything under it.
      (function sum(n) {
        n.kids.forEach(function (k) {
          sum(k);
          n.words += k.words; n.links += k.links; n.buttons += k.buttons; n.fields += k.fields;
          if (k.type !== 'item') { n.collapsed += k.collapsed; n.hidden += k.hidden; }
        });
      })(root);
      var byId = {};
      (function index(n) { byId[n.id] = n; n.kids.forEach(index); })(root);

      // ---- saying it

      function size(n) {
        var bits = [];
        if (n.type === 'list') bits.push(n.rows + ' rows');
        if (n.links) bits.push(n.links + (n.links === 1 ? ' link' : ' links'));
        if (n.buttons) bits.push(n.buttons + (n.buttons === 1 ? ' button' : ' buttons'));
        if (n.fields) bits.push(n.fields + (n.fields === 1 ? ' field' : ' fields'));
        if (n.collapsed) bits.push(n.collapsed + ' collapsed');
        if (n.words) bits.push(n.words + ' words');
        if (n.hidden) bits.push(n.hidden + ' hidden');
        return bits.join(', ') || 'empty';
      }
      function title(n) {
        if (n.type === 'frame') return '§' + n.id + ' frame ' + (n.label || '') + ' (not read)' + where(n.el);
        var what = n.type === 'heading' ? 'h' + n.level : n.type === 'item' ? 'row' : n.type;
        var label = n.label ? ' "' + cut(n.label, 60) + '"' : '';
        var peek = n.type === 'list' ? (n.samples.length ? ' · "' + n.samples.join('", "') + '"…' : '') :
          n.preview ? ' · "' + cut(n.preview, 60) + '"' : '';
        var more = n.type !== 'list' && n.kids.length ? ', ' + n.kids.length + ' inside' : '';
        return '§' + n.id + ' ' + what + label + ' — ' + size(n) + more + peek + where(n.el);
      }
      var lines = [], cutoff = 0;
      function line(t) { if (lines.length < most) lines.push(t); else cutoff++; }
      // A control's line, and before the first choice of a question, the
      // question: ? "Is this data processed ephemerally?"
      var asking = null;
      function item(c, pad) {
        if (choice(c)) {
          var q = question(c);
          if (q && q !== asking) line((pad || '') + '? "' + q.text + '"');
          asking = q;
        } else asking = null;
        line((pad || '') + control(c));
      }

      function attend() {
        var out = [];
        attention.forEach(function (a) {
          if (a.type === 'dialog') {
            out.push('! dialog "' + cut(a.label, 80) + '" §' + a.id + ' ' + controlsIn(a).slice(0, 6).map(control).join(' '));
          } else if (a.type === 'alert') {
            out.push('! alert "' + a.label + '"');
          } else if (a.type === 'error') {
            out.push('! error ' + control(a.el) + ': ' + cut(a.label, 100));
          }
        });
        overlays.forEach(function (el) {
          var press = Array.prototype.filter.call(el.querySelectorAll('button,a[href],[role=button]'), function (b) { return b.getClientRects().length; });
          out.push('! over the page: "' + cut(el.innerText, 90) + '" ' + press.slice(0, 4).map(control).join(' '));
        });
        var f = document.activeElement;
        if (f && f !== document.body && f !== document.documentElement && f.matches && f.matches(PRESS)) out.push('! focus ' + control(f));
        return out;
      }

      // A section and, `levels` deep, what is in it. Named outright, every
      // control in it is listed; met on the way, a few, and how to see
      // the rest.
      function open(n, levels, pad, named) {
        if (n.type !== 'page') line(pad + title(n));
        var inner = n.type === 'page' ? pad : pad + '  ';
        if (n.type === 'frame') return;
        if (n.type === 'list') {
          n.kids.forEach(function (it) {
            var c = it.lead;
            var others = controlsIn(it).length - (c ? 1 : 0);
            var says = it.prose && (!c || it.prose.indexOf(called(c)) < 0) ? ' · "' + cut(it.prose, 70) + '"' : '';
            line(inner + (c ? control(c) : 'row "' + cut(it.preview, 80) + '"') + (others > 0 ? ' +' + others : '') + says);
          });
          return;
        }
        if (n.type === 'item') {
          controlsIn(n).forEach(function (c) { item(c, inner); });
          if (n.words) line(inner + 'text — ' + n.words + ' words · "' + cut(n.text.join(' '), 100) + '"');
          return;
        }
        if (n.type === 'collapsed') {
          n.controls.forEach(function (c) { line(inner + control(c) + ' opens it'); });
          line(inner + 'hidden "' + cut(n.text.join(' '), 100) + '" — read_section §' + n.id);
          return;
        }
        var mine = n.controls.filter(function (c) { return said.indexOf(c) < 0; });
        // Named outright, all of them, unless they'd crowd out the sections
        // inside: then a few, and how to narrow them.
        var show = named && mine.length <= most / 2 ? mine.length : Math.min(mine.length, 8);
        mine.slice(0, show).forEach(function (c) { item(c, inner); });
        if (show < mine.length) line(inner + '… ' + (mine.length - show) + ' more to press: outline_page §' + n.id +
          (named ? ' with words, or max_lines ' + mine.length * 2 : ''));
        var own = n.words - n.kids.reduce(function (s, k) { return s + k.words; }, 0);
        if (own > 12) line(inner + 'text — ' + own + ' words · "' + cut(n.preview, 80) + '" — read_section §' + n.id);
        n.kids.forEach(function (k) {
          if (levels > 1) open(k, levels - 1, inner, false);
          else line(inner + title(k));
        });
      }

      function countAll(n) {
        return (n.type === 'heading' || n.type === 'frame' ? 1 : 0) + n.controls.length +
          n.kids.reduce(function (s, k) { return s + countAll(k); }, 0);
      }
      function whole() {
        // Every heading and control in page order; what needs attention
        // has said its own already.
        (function each(n) {
          if (n.type === 'heading') line('h' + n.level + ' "' + cut(n.label, 70) + '"' + where(n.el));
          if (n.type === 'frame') line(title(n));
          if (n.type === 'collapsed') n.controls.forEach(function (c) { line(control(c) + ' opens ' + n.hidden + ' hidden words'); });
          else n.controls.forEach(function (c) { if (said.indexOf(c) < 0) item(c); });
          n.kids.forEach(each);
        })(root);
      }

      function read(n, budget) {
        var out = [];
        (function each(m) {
          if (m.type === 'heading') out.push('\n' + '#'.repeat(Math.min(m.level, 6)) + ' ' + m.label);
          else if (m.type === 'collapsed') out.push('\n' + m.label + ' (hidden until opened)');
          else if (m.type === 'frame') out.push('\n(a frame from ' + (m.label || 'nowhere') + ', not read)');
          var t = m.text.join(' ').replace(/ *\n[\n ]*/g, '\n').replace(/[ \t]+/g, ' ').trim();
          if (t) out.push(t);
          m.kids.forEach(each);
        })(n);
        var all = out.join('\n').replace(/\n{3,}/g, '\n\n').trim();
        if (all.length <= budget) return all || '(no words)';
        return trim(all, budget) + '\n… ' + (all.length - budget) + ' more characters: read_section §' + n.id + ' max_chars ' + budget * 2;
      }

      var head = cut(document.title, 100) + ' — ' + location.href;
      function section(id) { return byId[id]; }
      function gone(id) { return 'no §' + id + ' on the page now: outline_page for what there is'; }

      // Words only: nothing numbered, the last read's handles stand.
      if (mode === 'read') {
        var parts = (open_.length ? open_ : ['page']).map(function (id) {
          var n = section(id);
          return n ? read(n, Math.max(200, o.chars || 4000)) : gone(id);
        });
        return JSON.stringify({ text: head + '\n' + parts.join('\n\n') });
      }

      var attn = attend();
      var said = printed.slice();
      var tail = [];
      function finish(body) {
        globalThis[key] = { snap: snap, els: printed };
        var opened = open_.length ? ' §' + open_.join(' §') : '';
        if (cutoff) tail.unshift('… ' + cutoff + ' more lines: ' + (mode === 'seek' ? 'max_lines ' + most * 2 :
          opened ? 'outline_page' + opened + ' max_lines ' + most * 2 + ', or find_in_page' : 'open a section (outline_page §name), or max_lines ' + most * 2));
        if (visited > LIMIT) tail.push('(a very large page: only its first ' + LIMIT + ' elements were looked at)');
        return JSON.stringify({ text: [head].concat(attn, body, tail).join('\n'), elements: printed.length, cut: cutoff });
      }

      if (mode === 'seek') {
        matches.forEach(function (m) {
          var at = '§' + m.n.id;
          if (m.el) return line(at + ' ' + control(m.el));
          if (m.head) return line(at + ' heading "' + cut(m.t, 80) + '"');
          var i = Math.max(0, m.t.toLowerCase().indexOf(want));
          line(at + (m.hidden ? ' hidden until opened:' : '') + ' "' + (i > 40 ? '…' : '') +
            cut(m.t.slice(Math.max(0, i - 40), i + want.length + 60), 110) + '"');
        });
        if (!want) line('find_in_page needs words');
        else if (!matches.length) line('nothing on the page says "' + want + '"');
        return finish(lines);
      }

      if (open_.length) {
        open_.forEach(function (id) { var n = section(id); if (n) open(n, depth, '', true); else line(gone(id)); });
      } else if (want) {
        // Only what has the words. What a control is called comes first;
        // where a link goes counts only when nothing is called that, so
        // "search" finds the search box, not every link to a search page.
        var byAddress = [], named = 0;
        (function each(n) {
          if (n.type === 'heading' && has(n.label)) line('h' + n.level + ' "' + cut(n.label, 70) + '"' + where(n.el));
          n.controls.forEach(function (c) {
            var q = choice(c) && question(c);
            if (has(called(c)) || (q && has(q.text))) { item(c); named++; }
            else if (c.href && has(bare(c.href))) byAddress.push(c);
          });
          n.kids.forEach(each);
        })(root);
        if (!named) byAddress.forEach(function (c) { item(c); });
        if (!lines.length) line('nothing to press or fill in says "' + want + '": find_in_page looks in the words too');
      } else if (countAll(root) + attn.length <= most) {
        whole();
      } else {
        open(root, depth, '', false);
      }
      return finish(lines);
    });
