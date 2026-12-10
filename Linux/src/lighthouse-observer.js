// Lighthouse's load observer (the Mac's PageObserver.swift, the part Lighthouse reads): in
// Search's Lighthouse world, main frame, at document start, put in for one load only. It only
// watches: first and largest contentful paint, layout shifts (or the estimator below where WebKit
// has no layout-shift entries), errors the page threw, and the main thread's blocking as gaps in
// a timer loop (WebKit has no longtask entries). What it learns is on window.__searchDeveloperLoad
// in that world, which the page can't see.
//
// The estimator: each sample takes the boxes of up to 1500 elements in document coordinates (so
// scrolling isn't a shift); an element whose top-left moved since the last sample is unstable. A
// sample's score is the impact fraction (the union of the unstable elements' old and new boxes, in
// the viewport, over its area, on a 100 × 100 grid) times the distance fraction (the largest move
// over the viewport's larger side); shifts within 500 ms of input are left out. Sampled on a 50 ms
// timer rather than animation frames, which an occluded view doesn't get.
(() => {
    const estimateLayoutShifts = (active, onShift) => {
        const now = performance.now.bind(performance);
        const later = setTimeout.bind(window);
        const rectOf = Element.prototype.getBoundingClientRect;
        const byTag = Element.prototype.getElementsByTagName;
        const HTML = window.HTMLElement;
        const offset = (name) => Object.getOwnPropertyDescriptor(HTML.prototype, name).get;
        const [offsetLeft, offsetTop, offsetWidth, offsetHeight, offsetParent] =
            ["offsetLeft", "offsetTop", "offsetWidth", "offsetHeight", "offsetParent"].map(offset);
        // An element's layout box, transforms left out: document coordinates, or the viewport's
        // for a fixed element (whose chain ends short of the body). Other elements by their rect.
        const boxOf = (element, sx, sy) => {
            if (!(element instanceof HTML)) {
                const rect = rectOf.call(element);
                return {x: rect.left + sx, y: rect.top + sy, w: rect.width, h: rect.height, vx: rect.left, vy: rect.top};
            }
            let x = 0, y = 0, node = element, last = element;
            while (node) { x += offsetLeft.call(node); y += offsetTop.call(node); last = node; node = offsetParent.call(node); }
            const fixed = last !== document.body && last !== document.documentElement;
            return fixed
                ? {x, y, w: offsetWidth.call(element), h: offsetHeight.call(element), vx: x, vy: y}
                : {x, y, w: offsetWidth.call(element), h: offsetHeight.call(element), vx: x - sx, vy: y - sy};
        };
        const listen = EventTarget.prototype.addEventListener;
        const unlisten = EventTarget.prototype.removeEventListener;
        const previous = new WeakMap();
        let lastInput = -Infinity;
        const input = (event) => { if (event.isTrusted) lastInput = now(); };
        const inputs = ["pointerdown", "keydown", "mousedown"];
        for (const type of inputs) listen.call(window, type, input, true);
        const grid = 100;
        const frame = () => {
            if (!active()) {
                for (const type of inputs) unlisten.call(window, type, input, true);
                return;
            }
            const width = innerWidth, height = innerHeight;
            const root = document.body || document.documentElement;
            if (root && width > 0 && height > 0) {
                const sx = scrollX, sy = scrollY;
                const moved = [];
                let distance = 0;
                const all = byTag.call(root, "*");
                for (let i = 0; i < all.length && i < 1500; i++) {
                    const element = all[i];
                    const current = boxOf(element, sx, sy);
                    if (current.w === 0 && current.h === 0) { previous.delete(element); continue; }
                    const before = previous.get(element);
                    previous.set(element, current);
                    if (!before) continue;
                    const dx = current.x - before.x, dy = current.y - before.y;
                    if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
                    // The old box where it would be in today's viewport.
                    moved.push([before.x - (current.x - current.vx), before.y - (current.y - current.vy), before.w, before.h],
                               [current.vx, current.vy, current.w, current.h]);
                    distance = Math.max(distance, Math.abs(dx), Math.abs(dy));
                    if (moved.length >= 200) break;
                }
                if (moved.length && now() - lastInput > 500) {
                    const cells = new Uint8Array(grid * grid);
                    let covered = 0;
                    for (const [x, y, w, h] of moved) {
                        const x0 = Math.max(0, Math.floor(x / width * grid)), x1 = Math.min(grid, Math.ceil((x + w) / width * grid));
                        const y0 = Math.max(0, Math.floor(y / height * grid)), y1 = Math.min(grid, Math.ceil((y + h) / height * grid));
                        for (let gy = y0; gy < y1; gy++) for (let gx = x0; gx < x1; gx++) {
                            if (!cells[gy * grid + gx]) { cells[gy * grid + gx] = 1; covered++; }
                        }
                    }
                    const value = (covered / (grid * grid)) * Math.min(1, distance / Math.max(width, height));
                    if (value > 0) onShift(value, now());
                }
            }
            later(frame, 50);
        };
        later(frame, 0);
    };

    if (window.__searchDeveloperLoad) return true;
    const Observer = window.PerformanceObserver;
    const now = performance.now.bind(performance);
    const started = now();
    const types = (Observer && Observer.supportedEntryTypes) || [];
    const observe = (type, callback) => {
        if (!types.includes(type)) return false;
        try {
            new Observer((list) => {
                for (const entry of list.getEntries()) {
                    try { callback(entry); } catch (error) {}
                }
            }).observe({type, buffered: true});
            return true;
        } catch (error) {
            return false;
        }
    };

    // CLS: the largest session window of shifts (gaps under 1 s, windows at most 5 s).
    let cls = 0, windowValue = 0, windowStart = 0, windowLast = 0, shifts = 0;
    const shifted = (value, time) => {
        if (windowValue > 0 && time - windowLast < 1000 && time - windowStart < 5000) windowValue += value;
        else { windowValue = value; windowStart = time; }
        windowLast = time;
        if (windowValue > cls) cls = windowValue;
        shifts += 1;
    };

    let fcp = null, lcp = null, lcpElement = null;
    const tasks = [];
    const errors = [];
    observe("paint", (entry) => {
        if (entry.name === "first-contentful-paint" && fcp === null) fcp = entry.startTime;
    });
    const errored = (message, source) => {
        if (errors.length < 50) errors.push([String(message || "").slice(0, 300), String(source || "").slice(0, 300)]);
    };
    window.addEventListener("error", (event) => {
        if (event.target && event.target !== window) errored("Failed to load resource", event.target.src || event.target.href || "");
        else errored(event.message, event.filename);
    }, true);
    window.addEventListener("unhandledrejection", (event) => {
        const reason = event.reason;
        errored("Unhandled rejection: " + (reason && reason.message ? reason.message : String(reason)), location.href);
    });
    let last = now();
    const tick = () => {
        const at = now();
        const gap = at - last;
        if (gap > 50 && document.visibilityState === "visible") tasks.push([last, gap]);
        last = at;
        if (!api.lighthouseDone && at - started < 60000 && tasks.length < 5000) setTimeout(tick, 0);
    };
    setTimeout(tick, 0);
    const lcpSupported = observe("largest-contentful-paint", (entry) => {
        lcp = entry.renderTime || entry.loadTime || entry.startTime;
        lcpElement = entry.element || null;
    });
    const shiftsSupported = observe("layout-shift", (entry) => {
        if (!entry.hadRecentInput) shifted(entry.value, entry.startTime);
    });
    const api = {
        lighthouseDone: false,
        get fcp() { return fcp; },
        get lcp() { return lcp; },
        get lcpElement() { return lcpElement; },
        lcpSupported,
        get cls() { return cls; },
        get shifts() { return shifts; },
        tasks,
        errors,
    };
    if (!shiftsSupported) estimateLayoutShifts(() => !api.lighthouseDone && now() - started < 60000, shifted);
    window.__searchDeveloperLoad = api;
    return true;
})();
