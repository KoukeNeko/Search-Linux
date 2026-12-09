// JSON as a tree: objects and arrays fold, strings and numbers in colour, Raw shows it as sent.
(() => {
  const pre = document.body && document.body.querySelector("pre");
  const text = (pre || document.body).textContent;
  let data;
  try { data = JSON.parse(text); } catch (e) { return; }
  const el = (tag, cls, txt) => { const e = document.createElement(tag); if (cls) e.className = cls; if (txt !== undefined) e.textContent = txt; return e; };
  const node = (value, key) => {
    const line = el("div", "j-line");
    if (key !== undefined) line.append(el("span", "j-key", JSON.stringify(key)), ": ");
    if (value && typeof value === "object") {
      const list = Array.isArray(value);
      const entries = list ? value.map((v, i) => [undefined, v]) : Object.entries(value);
      const box = el("details");
      box.open = true;
      const sum = el("summary");
      sum.append(line);
      line.append(list ? `[${entries.length}]` : `{${entries.length}}`);
      box.append(sum);
      const inner = el("div", "j-inner");
      for (const [k, v] of entries) inner.append(node(v, k));
      box.append(inner);
      return box;
    }
    const kind = value === null ? "null" : typeof value;
    line.append(el("span", "j-" + kind, JSON.stringify(value)));
    return line;
  };
  const style = el("style", "", `
    body{margin:0;font:13px/1.5 ui-monospace,monospace;background:Canvas;color:CanvasText}
    .j-bar{position:sticky;top:0;padding:6px 12px;background:Canvas;border-bottom:1px solid #8884}
    .j-tree{padding:8px 12px}.j-inner{padding-left:18px;border-left:1px solid #8883}
    summary{cursor:pointer;list-style:revert}summary .j-line{display:inline}
    .j-key{color:#a35}.j-string{color:#287}.j-number{color:#36c}.j-boolean,.j-null{color:#93c}
    @media (prefers-color-scheme:dark){.j-key{color:#f8a}.j-string{color:#8d9}.j-number{color:#8bf}.j-boolean,.j-null{color:#c9f}}`);
  const raw = el("pre", "j-tree", text);
  raw.hidden = true;
  const tree = el("div", "j-tree");
  tree.append(node(data));
  const toggle = el("button", "", "Raw");
  toggle.onclick = () => { raw.hidden = !raw.hidden; tree.hidden = !raw.hidden; toggle.textContent = raw.hidden ? "Raw" : "Tree"; };
  const bar = el("div", "j-bar");
  bar.append(toggle);
  document.head.append(style);
  // It follows the desktop's light or dark itself: Dusk leaves it alone.
  document.documentElement.setAttribute("data-search-dark", "");
  document.body.replaceChildren(bar, tree, raw);
})();
