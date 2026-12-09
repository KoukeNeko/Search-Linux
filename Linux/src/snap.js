// Capture… (the Mac's Snap): a light layer over the page, and three ways out of it.
// Drag across an area, click an element (outlined under the pointer), or press
// Whole Page. Escape, or Capture… again, takes nothing. The layer is gone two frames
// before Search is told, so it is never in the picture. Rectangles are the
// viewport's CSS pixels; vw lets Search scale them to the picture.
(() => {
  if (window.__searchSnap) return window.__searchSnap(null);
  const host = document.createElement("search-snap");
  host.style.cssText = "all:initial;position:fixed;inset:0;z-index:2147483647";
  const root = host.attachShadow({ mode: "closed" });
  root.innerHTML = `<style>
    .layer{position:fixed;inset:0;cursor:crosshair;background:rgba(0,0,0,.12)}
    .box{position:fixed;display:none;border:2px solid #3584e4;background:rgba(53,132,228,.15);border-radius:3px;pointer-events:none}
    button{position:fixed;top:12px;left:50%;transform:translateX(-50%);font:600 13px system-ui,sans-serif;padding:7px 16px;
      border:0;border-radius:999px;background:#3584e4;color:#fff;cursor:pointer;box-shadow:0 2px 10px rgba(0,0,0,.3)}
  </style><div class="layer"></div><div class="box"></div><button>Whole Page</button>`;
  const layer = root.querySelector(".layer"), box = root.querySelector(".box"), whole = root.querySelector("button");
  let start = null, picked = null;
  const show = r => Object.assign(box.style, { display: "block", left: r.x + "px", top: r.y + "px", width: r.w + "px", height: r.h + "px" });
  const rect = r => ({ x: r.left, y: r.top, w: r.width, h: r.height });
  const under = (x, y) => document.elementsFromPoint(x, y).find(el => el !== host && el !== document.documentElement && el !== document.body);
  const key = e => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); end(null); } };
  const end = choice => {
    host.remove();
    removeEventListener("keydown", key, true);
    delete window.__searchSnap;
    if (choice) requestAnimationFrame(() => requestAnimationFrame(() =>
      window.webkit.messageHandlers.search.postMessage(JSON.stringify({ snap: Object.assign(choice, { vw: innerWidth }) }))));
  };
  window.__searchSnap = end;
  layer.addEventListener("mousedown", e => { if (e.button === 0) { start = { x: e.clientX, y: e.clientY }; e.preventDefault(); } });
  layer.addEventListener("mousemove", e => {
    if (start && Math.hypot(e.clientX - start.x, e.clientY - start.y) > 4) {
      picked = { kind: "area", x: Math.min(start.x, e.clientX), y: Math.min(start.y, e.clientY), w: Math.abs(e.clientX - start.x), h: Math.abs(e.clientY - start.y) };
      show(picked);
    } else if (!start) {
      const el = under(e.clientX, e.clientY);
      picked = el ? Object.assign({ kind: "element" }, rect(el.getBoundingClientRect())) : null;
      picked ? show(picked) : (box.style.display = "none");
    }
  });
  layer.addEventListener("mouseup", e => {
    if (e.button !== 0 || !start) return;
    start = null;
    if (picked && picked.w >= 2 && picked.h >= 2) end(picked);
  });
  whole.addEventListener("click", e => { e.stopPropagation(); end({ kind: "page" }); });
  addEventListener("keydown", key, true);
  document.documentElement.append(host);
})();
