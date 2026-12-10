// After the load (the Mac's LighthouseScripts.metrics): what the observer saw, and the
// navigation's timing, in milliseconds from the navigation's start. A function body.
await new Promise((done) => setTimeout(done, 120));
const state = window.__searchDeveloperLoad;
const navigation = performance.getEntriesByType("navigation")[0];
const out = { observed: !!state, fcp: null, lcp: null, lcpSupported: false, cls: 0, shifts: 0, tasks: [], errors: [],
    ttfb: null, load: null, redirects: 0, now: performance.now(), timeOrigin: performance.timeOrigin };
if (state) {
    state.lighthouseDone = true;
    Object.assign(out, { fcp: state.fcp, lcp: state.lcp, lcpSupported: state.lcpSupported, cls: state.cls,
        shifts: state.shifts, tasks: state.tasks.slice(0, 5000), errors: state.errors.slice(0, 50) });
    const el = state.lcpElement;
    if (el && el.outerHTML) {
        const html = el.outerHTML;
        const close = html.indexOf(">");
        out.lcpElement = (close >= 0 ? html.slice(0, close + 1) : html).slice(0, 300);
        out.lcpLazy = el.localName === "img" && (el.getAttribute("loading") || "").toLowerCase() === "lazy";
    }
}
if (out.fcp === null) {
    const paint = performance.getEntriesByType("paint").find((entry) => entry.name === "first-contentful-paint");
    if (paint) out.fcp = paint.startTime;
}
if (navigation) {
    if (navigation.responseStart > 0) out.ttfb = navigation.responseStart - (navigation.requestStart || 0);
    if (navigation.loadEventEnd > 0) out.load = navigation.loadEventEnd;
    out.redirects = navigation.redirectCount || 0;
}
return out;
