// The Recorder's selectors (recorder.rs), as Chrome's Recorder writes them: aria/Name[role="…"],
// CSS, xpath//…, text/…; each kept only when it finds the element itself first. `resolve` finds
// the element for one, for playback. From the Mac's Recorder.swift.
const squash = (text) => String(text || "").replace(/\s+/g, " ").trim();
const roleOf = (el) => {
  const role = (el.getAttribute("role") || "").trim().split(/\s+/)[0];
  if (role) return role;
  const tag = el.localName;
  const type = (el.getAttribute("type") || "text").toLowerCase();
  if (tag === "a" || tag === "area") return el.hasAttribute("href") ? "link" : "";
  if (tag === "button" || tag === "summary") return "button";
  if (tag === "input") {
    if (["button", "submit", "reset", "image"].includes(type)) return "button";
    if (type === "checkbox" || type === "radio") return type;
    if (["text", "email", "tel", "url", "password", "search", "number"].includes(type)) return "textbox";
    return "";
  }
  if (tag === "textarea") return "textbox";
  if (tag === "select") return "combobox";
  if (/^h[1-6]$/.test(tag)) return "heading";
  if (tag === "img") return "img";
  if (tag === "option") return "option";
  return "";
};
const fromContent = new Set(["button", "link", "heading", "option", "menuitem", "tab", "checkbox", "radio", "switch", "treeitem", "cell"]);
const nameOf = (el) => {
  const ids = (el.getAttribute("aria-labelledby") || "").split(/\s+/).filter(Boolean);
  if (ids.length) {
    const text = squash(ids.map((id) => { const t = document.getElementById(id); return t ? t.textContent : ""; }).join(" "));
    if (text) return text;
  }
  const label = squash(el.getAttribute("aria-label"));
  if (label) return label;
  if (el.labels && el.labels.length) {
    const text = squash(Array.from(el.labels).map((l) => l.textContent).join(" "));
    if (text) return text;
  }
  if (el.localName === "img" || (el.localName === "input" && el.type === "image")) {
    const alt = squash(el.getAttribute("alt"));
    if (alt) return alt;
  }
  if (el.localName === "input" && ["button", "submit", "reset"].includes(el.type) && squash(el.value)) return squash(el.value);
  if (fromContent.has(roleOf(el))) {
    const text = squash(el.textContent);
    if (text) return text.slice(0, 100);
  }
  return squash(el.getAttribute("title")) || squash(el.getAttribute("placeholder"));
};
const ariaFind = (name, role) => {
  const out = [];
  for (const el of document.querySelectorAll("*")) {
    if (out.length > 1) break;
    if (role && roleOf(el) !== role) continue;
    if (nameOf(el) === name) out.push(el);
  }
  return out;
};
const textFind = (text) => {
  let best = null;
  for (const el of document.body ? document.body.querySelectorAll("*") : []) {
    if (squash(el.textContent) !== text) continue;
    if (!best || best.contains(el)) best = el;
  }
  return best;
};
const resolve = (selector) => {
  try {
    if (selector.startsWith("aria/")) {
      const match = /^aria\/([\s\S]*?)(?:\[role="([^"]*)"\])?$/.exec(selector);
      const found = match ? ariaFind(match[1], match[2] || "") : [];
      return found[0] || null;
    }
    if (selector.startsWith("xpath/")) {
      return document.evaluate(selector.slice(6), document, null, XPathResult.FIRST_ORDERED_NODE_TYPE, null).singleNodeValue;
    }
    if (selector.startsWith("text/")) return textFind(selector.slice(5));
    if (selector.startsWith("pierce/")) return document.querySelector(selector.slice(7));
    return document.querySelector(selector);
  } catch (e) {
    return null;
  }
};
const cssFor = (el) => {
  if (el.id && document.querySelectorAll("#" + CSS.escape(el.id)).length === 1) return "#" + CSS.escape(el.id);
  for (const attribute of ["data-testid", "data-test", "data-qa", "data-cy", "name"]) {
    const value = el.getAttribute(attribute);
    if (!value) continue;
    const selector = el.localName + "[" + attribute + "='" + value.replace(/'/g, "\\'") + "']";
    try { if (document.querySelectorAll(selector).length === 1) return selector; } catch (e) {}
  }
  const parts = [];
  let current = el;
  while (current && current.nodeType === 1 && current !== document.documentElement && parts.length < 12) {
    if (current.id && document.querySelectorAll("#" + CSS.escape(current.id)).length === 1) {
      parts.unshift("#" + CSS.escape(current.id));
      break;
    }
    let part = current.localName;
    const parent = current.parentElement;
    if (parent) {
      const index = Array.prototype.indexOf.call(parent.children, current) + 1;
      if (parent.children.length > 1) part += ":nth-child(" + index + ")";
    }
    parts.unshift(part);
    try { if (document.querySelectorAll(parts.join(" > ")).length === 1) break; } catch (e) {}
    current = parent;
  }
  return parts.join(" > ");
};
const xpathFor = (el) => {
  const parts = [];
  let current = el;
  while (current && current.nodeType === 1) {
    if (current.id && document.querySelectorAll("#" + CSS.escape(current.id)).length === 1) {
      parts.unshift("//*[@id=\"" + current.id.replace(/"/g, "") + "\"]");
      return parts.join("/");
    }
    const parent = current.parentElement;
    const same = parent ? Array.from(parent.children).filter((c) => c.localName === current.localName) : [current];
    parts.unshift(current.localName + (same.length > 1 ? "[" + (same.indexOf(current) + 1) + "]" : ""));
    current = parent;
  }
  return "/" + parts.join("/");
};
const selectorsFor = (el) => {
  const out = [];
  const keep = (selector) => {
    if (selector && resolve(selector) === el && !out.some((s) => s[0] === selector)) out.push([selector]);
  };
  const name = nameOf(el);
  if (name && name.length <= 100) {
    const role = roleOf(el);
    keep("aria/" + name + (role ? "[role=\"" + role + "\"]" : ""));
  }
  keep(cssFor(el));
  keep("xpath/" + xpathFor(el));
  const text = squash(el.textContent);
  if (text && text.length <= 64 && el.children.length === 0) keep("text/" + text);
  return out.slice(0, 5);
};
