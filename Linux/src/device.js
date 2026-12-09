// The device toolbar's rendering (devices.rs), in Search's own world: the page's media rules for
// reduced motion and light or dark rewritten, local() fonts skipped, a vision filter, automatic
// dark mode. Each edit is kept until the option is turned off. Adapted from the Mac's
// DeviceToolbar.swift, with prefers-color-scheme added: WebKitGTK has no per-view appearance.
// shortcut: matchMedia() and <source media> still see the desktop's scheme; a page that asks
// those doesn't change.
function (v) {
  const { motion, scheme, filter, matrix, autoDark, noLocalFonts } = v;
  if (!window.__searchDevice && !motion && !scheme && !filter && !autoDark && !noLocalFonts) return true;
  const state = window.__searchDevice || (window.__searchDevice = { rules: new Map(), fonts: new Map() });
  Object.assign(state, { motion, scheme, noLocalFonts, visionFilter: filter, autoDark });
  // Every rewritten rule back as the page wrote it, then rewritten again for what is on now.
  for (const [rule, text] of state.rules) {
    try { rule.media.mediaText = text; } catch (e) {}
  }
  state.rules.clear();
  const ALL = "(min-width: 0px)", NONE = "(max-width: -1px)";
  const swap = (text) => {
    let t = text;
    if (state.motion) {
      t = t.replace(/\(\s*prefers-reduced-motion\s*:\s*reduce\s*\)/gi, ALL)
        .replace(/\(\s*prefers-reduced-motion\s*:\s*no-preference\s*\)/gi, NONE)
        .replace(/\(\s*prefers-reduced-motion\s*\)/gi, ALL);
    }
    if (state.scheme) {
      const other = state.scheme === "dark" ? "light" : "dark";
      t = t.replace(new RegExp("\\(\\s*prefers-color-scheme\\s*:\\s*" + state.scheme + "\\s*\\)", "gi"), ALL)
        .replace(new RegExp("\\(\\s*prefers-color-scheme\\s*:\\s*" + other + "\\s*\\)", "gi"), NONE);
    }
    return t;
  };
  // Split the CSSOM source list at commas outside strings and functions.
  const withoutLocal = (src) => {
    const parts = [];
    let start = 0, depth = 0, quote = "";
    for (let i = 0; i < src.length; i++) {
      const c = src[i];
      if (c === "\\") { i++; continue; }
      if (quote) { if (c === quote) quote = ""; continue; }
      if (c === '"' || c === "'") quote = c;
      else if (c === "(") depth++;
      else if (c === ")") depth--;
      else if (c === "," && !depth) { parts.push(src.slice(start, i)); start = i + 1; }
    }
    parts.push(src.slice(start));
    const kept = parts.map((part) => part.trim()).filter((part) => !/^local\s*\(/i.test(part));
    if (kept.length === parts.length) return src;
    return kept.length ? kept.join(", ") : 'url("data:font/woff2;base64,")';
  };
  const undoFont = (style, edit) => {
    if (style.getPropertyValue("src") === edit.last) style.setProperty("src", edit.source);
  };
  const sweep = () => {
    const sheets = new Set(), fonts = new Set();
    const visit = (rules, depth) => {
      if (!rules || depth > 8) return;
      for (const rule of rules) {
        if ((state.motion || state.scheme) && rule instanceof CSSMediaRule && !state.rules.has(rule)) {
          const text = rule.media.mediaText, wanted = swap(text);
          if (wanted !== text) {
            state.rules.set(rule, text);
            try { rule.media.mediaText = wanted; } catch (e) {}
          }
        }
        if (state.noLocalFonts && rule instanceof CSSFontFaceRule) {
          const style = rule.style, source = style.getPropertyValue("src");
          fonts.add(style);
          if (state.fonts.get(style)?.last !== source) {
            const wanted = withoutLocal(source);
            if (source !== wanted) {
              style.setProperty("src", wanted);
              state.fonts.set(style, { source, last: style.getPropertyValue("src") });
            } else {
              state.fonts.delete(style);
            }
          }
        }
        if (rule instanceof CSSImportRule && rule.styleSheet) walk(rule.styleSheet, depth + 1);
        else if (rule.cssRules) visit(rule.cssRules, depth + 1);
      }
    };
    const walk = (sheet, depth) => {
      if (sheets.has(sheet)) return;
      sheets.add(sheet);
      try { visit(sheet.cssRules, depth); } catch (e) {}
    };
    for (const sheet of [...document.styleSheets, ...document.adoptedStyleSheets]) walk(sheet, 0);
    for (const [style, edit] of state.fonts) {
      if (fonts.has(style)) continue;
      undoFont(style, edit);
      state.fonts.delete(style);
    }
  };
  if (!noLocalFonts) {
    for (const [style, edit] of state.fonts) undoFont(style, edit);
    state.fonts.clear();
  }
  if (motion || scheme || noLocalFonts) {
    sweep();
    if (!state.watch) {
      state.watch = new MutationObserver(sweep);
      state.watch.observe(document.documentElement, { childList: true, subtree: true });
      state.load = sweep;
      document.addEventListener("load", state.load, true);
    }
  } else if (state.watch) {
    state.watch.disconnect();
    document.removeEventListener("load", state.load, true);
    state.watch = null;
    state.load = null;
  }

  const root = document.documentElement;
  if (state.svg) { state.svg.remove(); state.svg = null; }
  if (filter && matrix) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(ns, "svg");
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("style", "position:absolute;width:0;height:0;overflow:hidden");
    const made = document.createElementNS(ns, "filter");
    made.setAttribute("id", "search-developer-vision");
    made.setAttribute("color-interpolation-filters", "linearRGB");
    const colors = document.createElementNS(ns, "feColorMatrix");
    colors.setAttribute("type", "matrix");
    colors.setAttribute("values", matrix);
    made.appendChild(colors);
    svg.appendChild(made);
    root.appendChild(svg);
    state.svg = svg;
  }

  // A light page given a dark rendering, a site's own dark theme kept. A constructed stylesheet
  // turns pictures back, with no node or attribute a site's own stylesheet can match.
  const alreadyDark = (root) => {
    if (/\bdark\b/.test(getComputedStyle(root).colorScheme || "")) return true;
    const meta = document.querySelector('meta[name="color-scheme" i]');
    if (/\bdark\b/.test(meta?.content || "")) return true;
    for (const element of [root, document.body]) {
      if (!element) continue;
      const rgb = /rgba?\(([^)]+)\)/.exec(getComputedStyle(element).backgroundColor);
      if (!rgb) continue;
      const [r, g, b, alpha = 1] = rgb[1].split(/[ ,/]+/).filter(Boolean).map(Number);
      if (alpha > 0) return 0.2126 * r + 0.7152 * g + 0.0722 * b < 102;
    }
    return false;
  };
  const matchesFilter = (edit) => edit.style.getPropertyValue("filter") === edit.last
    && edit.style.getPropertyPriority("filter") === "important";
  const syncDark = () => {
    const root = document.documentElement;
    if (!root) return;
    const dark = state.autoDark && !alreadyDark(root);
    const currentSheets = document.adoptedStyleSheets;
    if (dark) {
      if (!state.darkMedia) {
        state.darkMedia = new CSSStyleSheet();
        state.darkMedia.replaceSync("img, video, canvas, iframe, embed, object, [style*='background-image'] "
          + "{ filter: hue-rotate(180deg) invert(1) !important; }");
      }
      if (!currentSheets.includes(state.darkMedia)) document.adoptedStyleSheets = [...currentSheets, state.darkMedia];
    } else if (state.darkMedia) {
      document.adoptedStyleSheets = currentSheets.filter((sheet) => sheet !== state.darkMedia);
      state.darkMedia = null;
    }
    const style = root.style, next = [state.visionFilter, dark ? "invert(1) hue-rotate(180deg)" : ""].filter(Boolean).join(" ");
    const prior = state.rootFilter;
    if (prior && (prior.style !== style || !next)) {
      if (matchesFilter(prior)) prior.style.setProperty("filter", prior.original, prior.priority);
      state.rootFilter = null;
    }
    if (!next) return;
    if (!state.rootFilter || !matchesFilter(state.rootFilter)) {
      state.rootFilter = { style, original: style.getPropertyValue("filter"), priority: style.getPropertyPriority("filter") };
    }
    if (state.rootFilter.requested !== next) {
      style.setProperty("filter", next, "important");
      state.rootFilter.last = style.getPropertyValue("filter");
      state.rootFilter.requested = next;
    }
  };
  syncDark();
  if (autoDark && !state.darkTimer) state.darkTimer = setInterval(syncDark, 500);
  if (!autoDark && state.darkTimer) {
    clearInterval(state.darkTimer);
    state.darkTimer = null;
  }
  if (!motion && !scheme && !filter && !autoDark && !noLocalFonts) delete window.__searchDevice;
  return true;
}
