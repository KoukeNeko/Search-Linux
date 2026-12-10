// One step played (recorder.rs), in the Recorder's world, after recorder-selectors.js. `step` is
// data, checked before it comes here: its type picks one of the actions below, and nothing in it
// is run. From the Mac's Recorder.swift.
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const find = async () => {
  const deadline = Date.now() + 5000;
  for (;;) {
    for (const parts of step.selectors || []) {
      if (parts.length !== 1) continue;
      const el = resolve(parts[0]);
      if (el) return el;
    }
    if (Date.now() > deadline) return null;
    await wait(100);
  }
};
const missing = { ok: false, error: "Nothing on the page matches the step's selectors" };
const mouse = (el, type, x, y, button, detail) => el.dispatchEvent(new MouseEvent(type, {
  bubbles: true, cancelable: true, composed: true, view: window, clientX: x, clientY: y, button, detail,
  buttons: type.endsWith("down") ? 1 : 0 }));
switch (step.type) {
case "click":
case "doubleClick": {
  const el = await find();
  if (!el) return missing;
  el.scrollIntoView({ block: "center", inline: "center" });
  const rect = el.getBoundingClientRect();
  const x = rect.left + (typeof step.offsetX === "number" ? step.offsetX : rect.width / 2);
  const y = rect.top + (typeof step.offsetY === "number" ? step.offsetY : rect.height / 2);
  const button = step.button === "auxiliary" ? 1 : step.button === "secondary" ? 2 : 0;
  if (button === 2) { mouse(el, "contextmenu", x, y, 2, 1); return { ok: true }; }
  const clicks = step.type === "doubleClick" ? 2 : 1;
  for (let count = 1; count <= clicks; count++) {
    mouse(el, "mousedown", x, y, button, count);
    if (count === 1 && typeof el.focus === "function") el.focus();
    mouse(el, "mouseup", x, y, button, count);
    if (button === 0) {
      if (typeof el.click === "function") el.click(); else mouse(el, "click", x, y, 0, count);
    } else {
      mouse(el, "auxclick", x, y, button, count);
    }
  }
  if (clicks === 2) mouse(el, "dblclick", x, y, 0, 2);
  return { ok: true };
}
case "change": {
  const el = await find();
  if (!el) return missing;
  if (typeof el.focus === "function") el.focus();
  if (el.isContentEditable && !("value" in el)) {
    el.textContent = step.value;
  } else {
    el.value = step.value;
  }
  el.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
  return { ok: true };
}
case "keyDown":
case "keyUp": {
  const target = document.activeElement || document.body;
  const type = step.type === "keyDown" ? "keydown" : "keyup";
  const sent = target.dispatchEvent(new KeyboardEvent(type, { key: step.key, bubbles: true, cancelable: true, composed: true }));
  // Return in a field sends its form, as a person's would.
  if (sent && type === "keydown" && step.key === "Enter" && target.form && target.localName === "input") {
    if (typeof target.form.requestSubmit === "function") target.form.requestSubmit(); else target.form.submit();
  }
  return { ok: true };
}
case "scroll": {
  if (step.selectors && step.selectors.length) {
    const el = await find();
    if (!el) return missing;
    el.scrollTo(step.x || 0, step.y || 0);
  } else {
    window.scrollTo(step.x || 0, step.y || 0);
  }
  return { ok: true };
}
case "waitForElement":
  return (await find()) ? { ok: true } : missing;
default:
  return { ok: false, error: "Not a step that can be played" };
}
