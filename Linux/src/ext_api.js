// The chrome.* APIs a Chrome extension calls, answered by Search. One copy runs in each
// of an extension's places: its background page, its popup and other pages (window.chrome
// on chrome-extension://<id>/), and its content scripts, in a script world of their own
// on the pages they match. Calls go to Search through a WebKit message handler; Search
// answers them and sends events back through __searchExtDeliver.
//
// `SEARCH_EXT` is put in front by Search: {id, kind, handler, token, manifest, messages, language}.
(() => {
  "use strict";
  const C = SEARCH_EXT;
  if (globalThis.__searchExtDeliver) return;
  const content = C.kind === "content";
  const handler = () => window.webkit.messageHandlers[C.handler];

  let lastError;
  const send = (call, args) =>
    handler()
      .postMessage(JSON.stringify({ token: C.token, call, args: args === undefined ? [] : JSON.parse(JSON.stringify(args)) }))
      .then((reply) => {
        const answer = JSON.parse(reply);
        if ("error" in answer) throw new Error(answer.error);
        return answer.ok;
      });

  // Promises for those who await, the callback and runtime.lastError for those who pass one.
  const settle = (promise, callback) => {
    if (!callback) return promise;
    promise.then(
      (value) => callback(value),
      (error) => {
        lastError = { message: error.message };
        try {
          callback();
        } finally {
          lastError = undefined;
        }
      },
    );
  };
  const call = (name, shape) => (...args) => {
    const callback = typeof args[args.length - 1] === "function" ? args.pop() : null;
    return settle(send(name, shape ? shape(...args) : args), callback);
  };
  const quiet = (value) => (...args) => {
    const callback = typeof args[args.length - 1] === "function" ? args.pop() : null;
    return settle(Promise.resolve(typeof value === "function" ? value(...args) : value), callback);
  };

  const events = new Map();
  class Event {
    constructor(name) {
      this.name = name;
      this.listeners = [];
      events.set(name, this);
    }
    addListener(listener) {
      if (typeof listener === "function" && !this.listeners.includes(listener)) this.listeners.push(listener);
    }
    removeListener(listener) {
      this.listeners = this.listeners.filter((l) => l !== listener);
    }
    hasListener(listener) {
      return this.listeners.includes(listener);
    }
    hasListeners() {
      return this.listeners.length > 0;
    }
    emit(args) {
      for (const listener of [...this.listeners]) {
        try {
          listener(...args);
        } catch (error) {
          console.error(`${this.name}:`, error);
        }
      }
    }
    // Rules-based events (declarativeContent, webRequest's options) are accepted and kept.
    addRules(rules, callback) {
      callback?.(rules);
    }
    removeRules(ids, callback) {
      callback?.();
    }
    getRules(ids, callback) {
      (callback || ids)?.([]);
    }
  }
  const event = (name) => events.get(name) || new Event(name);
  // webRequest listeners' extraInfoSpec, for onAuthRequired's "blocking" or "asyncBlocking".
  const authSpecs = new WeakMap();
  // The other webRequest listeners, by an id Search is told with their filters and options
  // (extensions/web_request.rs), which names the ones a request is for.
  const requestListeners = new Map();

  // ---- An extension's own fetch to a site it may reach goes through Search, which sends the
  // site's cookies with it as Chrome does (WebKit counts it cross-site). Search answers "pass"
  // for anything else, and WebKit's fetch runs. The body comes in pieces, so a stream stays one.
  if (!content && typeof globalThis.fetch === "function") {
    const own = globalThis.fetch.bind(globalThis);
    let fetches = 0;
    const toBase64 = (bytes) => {
      let text = "";
      for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      return btoa(text);
    };
    // An app on this computer answers without CORS, so its fetch comes here even with no cookies to send.
    const loopback = (url) => /^https?:\/\/(localhost|[^/]*\.localhost|127\.\d+\.\d+\.\d+|\[::1\])(:\d+)?\//i.test(url);
    const abortError = (signal) => signal.reason ?? new DOMException("The operation was aborted.", "AbortError");
    globalThis.fetch = async (input, init) => {
      const request = new Request(input, init);
      const omit = request.credentials === "omit";
      if (!/^https?:/.test(request.url) || (omit && !loopback(request.url))) return own(input, init);
      const signal = request.signal;
      if (signal.aborted) throw abortError(signal);
      const name = `fetch:${Date.now().toString(36)}${Math.random().toString(36).slice(2)}:${++fetches}`;
      const body = /^(GET|HEAD)$/.test(request.method) ? null : toBase64(new Uint8Array(await request.clone().arrayBuffer()));
      let pipe;
      const stream = new ReadableStream({ start: (c) => (pipe = c) });
      // Aborted: the request itself is stopped, and whoever reads the body hears why.
      const aborted = () => {
        events.delete(name);
        send("net.abort", [name]).catch(() => {});
        try { pipe.error(abortError(signal)); } catch (_) {}
      };
      signal.addEventListener("abort", aborted, { once: true });
      const heard = (kind, data) => {
        if (kind === "chunk") return pipe.enqueue(Uint8Array.from(atob(data), (c) => c.charCodeAt(0)));
        events.delete(name);
        signal.removeEventListener("abort", aborted);
        kind === "end" ? pipe.close() : pipe.error(new TypeError(data));
      };
      event(name).addListener(heard);
      let head;
      try {
        head = await send("net.fetch", [{ n: name, url: request.url, method: request.method, headers: [...request.headers], body, omit }]);
      } catch (error) {
        events.delete(name);
        signal.removeEventListener("abort", aborted);
        if (signal.aborted) throw abortError(signal);
        throw new TypeError(`Failed to fetch: ${error.message}`);
      }
      if (head.pass) {
        events.delete(name);
        signal.removeEventListener("abort", aborted);
        return own(input, init);
      }
      const bodiless = request.method === "HEAD" || [204, 205, 304].includes(head.status);
      const response = new Response(bodiless ? null : stream, { status: head.status, statusText: head.statusText, headers: head.headers });
      Object.defineProperty(response, "url", { value: head.url });
      return response;
    };
  }

  // ---- Messages and ports

  const ports = new Map();
  class Port {
    constructor(id, name, sender) {
      this.id = id;
      this.name = name;
      if (sender) this.sender = sender;
      this.onMessage = new Event(`port:${id}:message`);
      this.onDisconnect = new Event(`port:${id}:disconnect`);
      this.open = true;
      ports.set(id, this);
    }
    postMessage(message) {
      if (!this.open) throw new Error("Attempting to use a disconnected port object");
      send("port.post", [this.id, message]).catch(() => {});
    }
    disconnect() {
      if (!this.open) return;
      this.open = false;
      ports.delete(this.id);
      send("port.disconnect", [this.id]).catch(() => {});
    }
  }
  const portId = () => `${C.kind}-${Math.random().toString(36).slice(2)}-${Date.now().toString(36)}`;
  const connect = (target, info) => {
    const id = portId();
    const port = new Port(id, info?.name || "");
    send("runtime.connect", [id, port.name, target ?? null, info?.frameId ?? null]).catch(() => port.onDisconnect.emit([port]));
    return port;
  };

  // onMessage: the first listener to answer, by sendResponse, a returned promise or `true` and later.
  const answer = (listeners, message, sender) =>
    new Promise((resolve) => {
      let waiting = false;
      let done = false;
      const respond = (value) => {
        if (!done) {
          done = true;
          resolve({ value: value === undefined ? null : value });
        }
      };
      for (const listener of listeners) {
        let returned;
        try {
          returned = listener(message, sender, respond);
        } catch (error) {
          console.error("runtime.onMessage:", error);
          continue;
        }
        if (returned === true) waiting = true;
        else if (returned && typeof returned.then === "function") {
          waiting = true;
          returned.then(respond, (error) => respond({ __searchError: String(error?.message || error) }));
        }
      }
      if (!waiting && !done) resolve({ none: true });
    });

  globalThis.__searchExtDeliver = async (text) => {
    const m = JSON.parse(text);
    switch (m.event) {
      case "runtime.onMessage": {
        // A user script's message is heard by runtime.onUserScriptMessage instead.
        const listeners = event(m.as || "runtime.onMessage").listeners;
        return JSON.stringify(listeners.length ? await answer(listeners, m.args[0], m.args[1]) : { none: true });
      }
      case "runtime.onConnect": {
        // A website's port is heard by runtime.onConnectExternal instead.
        const [id, name, sender] = m.args;
        const kind = m.as || "runtime.onConnect";
        if (ports.has(id)) return JSON.stringify({ none: true });
        const listeners = event(kind).listeners;
        if (!listeners.length) return JSON.stringify({ none: true });
        const port = new Port(id, name, sender);
        event(kind).emit([port]);
        return JSON.stringify({ value: true });
      }
      case "port.message": {
        const port = ports.get(m.args[0]);
        port?.onMessage.emit([m.args[1], port]);
        return JSON.stringify({ value: !!port });
      }
      case "port.disconnect": {
        const port = ports.get(m.args[0]);
        if (port) {
          port.open = false;
          ports.delete(port.id);
          port.onDisconnect.emit([port]);
        }
        return JSON.stringify({ value: !!port });
      }
      case "webRequest.onAuthRequired": {
        // The first listener to give credentials: by what it returns ("blocking"), or through
        // the callback ("asyncBlocking"), a minute at most.
        for (const listener of [...event(m.event).listeners]) {
          const spec = authSpecs.get(listener) || [];
          try {
            const answer = spec.includes("asyncBlocking")
              ? await new Promise((resolve) => {
                  listener(m.args[0], resolve);
                  setTimeout(resolve, 60000);
                })
              : await listener(m.args[0]);
            if (answer?.authCredentials) return JSON.stringify({ value: answer.authCredentials });
            if (answer?.cancel) return JSON.stringify({ value: null });
          } catch (error) {
            console.error("webRequest.onAuthRequired:", error);
          }
        }
        return JSON.stringify({ none: true });
      }
      case "eval": {
        // scripting.executeScript's func, with its arguments, where the content scripts run.
        try {
          const value = await (0, eval)(`(${m.args[0]})`)(...m.args[1]);
          return JSON.stringify({ value: value === undefined ? null : value });
        } catch (error) {
          return JSON.stringify({ error: String(error?.message || error) });
        }
      }
      default: {
        if (!m.to) {
          event(m.event).emit(m.args || []);
          return JSON.stringify({ none: true });
        }
        // A request, for the webRequest listeners whose filters take it; what the blocking ones
        // answer, together: a cancel wins, then the first redirect, then the last headers.
        const together = {};
        for (const id of m.to) {
          const l = requestListeners.get(id);
          if (!l) continue;
          try {
            let said = l.listener(structuredClone(m.args[0]));
            if (!l.spec.includes("blocking")) continue;
            said = await said;
            if (said?.cancel) together.cancel = true;
            if (said?.redirectUrl && !together.redirectUrl) together.redirectUrl = String(said.redirectUrl);
            if (Array.isArray(said?.requestHeaders)) together.requestHeaders = said.requestHeaders.map((h) => ({ name: String(h.name), value: String(h.value ?? "") }));
          } catch (error) {
            console.error(`webRequest.${l.name}:`, error);
          }
        }
        return JSON.stringify(Object.keys(together).length ? { value: together } : { none: true });
      }
    }
  };

  // ---- i18n, from the extension's _locales, given by Search

  const getMessage = (name, substitutions) => {
    const entry = C.messages[String(name).toLowerCase()];
    if (!entry) {
      const fixed = { "@@extension_id": C.id, "@@ui_locale": C.language.replace("-", "_"), "@@bidi_dir": "ltr", "@@bidi_reversed_dir": "rtl", "@@bidi_start_edge": "left", "@@bidi_end_edge": "right" };
      return fixed[String(name).toLowerCase()] ?? "";
    }
    const subs = substitutions === undefined ? [] : Array.isArray(substitutions) ? substitutions.map(String) : [String(substitutions)];
    const placeholders = Object.fromEntries(Object.entries(entry.placeholders || {}).map(([k, v]) => [k.toLowerCase(), v.content || ""]));
    const numbered = (text) => text.replace(/\$(\d)/g, (_, n) => subs[n - 1] ?? "");
    return entry.message
      .replace(/\$([a-zA-Z0-9_@]+)\$/g, (_, key) => numbered(placeholders[key.toLowerCase()] ?? ""))
      .replace(/\$\$/g, "$");
  };

  // ---- The namespaces

  const url = (path = "") => `chrome-extension://${C.id}/${String(path).replace(/^\//, "")}`;
  const area = (name) => ({
    get: call("storage.get", (keys) => [name, keys === undefined ? null : keys]),
    getKeys: call("storage.getKeys", () => [name]),
    set: call("storage.set", (items) => [name, items]),
    remove: call("storage.remove", (keys) => [name, keys]),
    clear: call("storage.clear", () => [name]),
    getBytesInUse: call("storage.bytes", (keys) => [name, keys ?? null]),
    setAccessLevel: quiet(undefined),
    onChanged: event(`storage.${name}.onChanged`),
    QUOTA_BYTES: name === "sync" ? 102400 : 10485760,
    QUOTA_BYTES_PER_ITEM: 8192,
    MAX_ITEMS: 512,
    MAX_WRITE_OPERATIONS_PER_HOUR: 1800,
    MAX_WRITE_OPERATIONS_PER_MINUTE: 120,
  });

  const runtime = {
    get id() {
      return C.id;
    },
    get lastError() {
      return lastError;
    },
    getURL: url,
    getManifest: () => JSON.parse(JSON.stringify(C.manifest)),
    sendMessage: (...args) => {
      const callback = typeof args[args.length - 1] === "function" ? args.pop() : null;
      // (message), (message, options), (extensionId, message), (extensionId, message, options)
      let target = null;
      if (args.length >= 2 && (typeof args[0] === "string" || args[0] == null) && (args.length === 3 || typeof args[1] !== "object" || args[1] === null || !("includeTlsChannelId" in args[1]))) target = args.shift();
      return settle(send("runtime.sendMessage", [target, args[0]]), callback);
    },
    connect: (...args) => {
      const target = typeof args[0] === "string" ? args.shift() : null;
      return connect(target && target !== C.id ? target : null, args[0]);
    },
    onMessage: event("runtime.onMessage"),
    onConnect: event("runtime.onConnect"),
    onMessageExternal: event("runtime.onMessageExternal"),
    onConnectExternal: event("runtime.onConnectExternal"),
    onInstalled: event("runtime.onInstalled"),
    onStartup: event("runtime.onStartup"),
    onSuspend: event("runtime.onSuspend"),
    onSuspendCanceled: event("runtime.onSuspendCanceled"),
    onUpdateAvailable: event("runtime.onUpdateAvailable"),
    onRestartRequired: event("runtime.onRestartRequired"),
    onUserScriptMessage: event("runtime.onUserScriptMessage"),
    getPlatformInfo: quiet({ os: "linux", arch: "x86-64", nacl_arch: "x86-64" }),
    getBrowserInfo: quiet({ name: "Search", vendor: "Office Commun", version: "1.0", buildID: "0" }),
    openOptionsPage: call("runtime.openOptionsPage"),
    setUninstallURL: quiet(undefined),
    reload: () => send("runtime.reload").catch(() => {}),
    restart: () => {},
    requestUpdateCheck: quiet({ status: "no_update" }),
    getContexts: call("runtime.getContexts"),
    sendNativeMessage: call("runtime.sendNativeMessage"),
    connectNative: (application) => {
      const id = portId();
      const port = new Port(id, application);
      send("runtime.connectNative", [id, application]).catch((error) => {
        lastError = { message: error.message };
        port.open = false;
        port.onDisconnect.emit([port]);
        lastError = undefined;
      });
      return port;
    },
    getBackgroundPage: quiet(null),
    OnInstalledReason: { INSTALL: "install", UPDATE: "update", CHROME_UPDATE: "chrome_update", SHARED_MODULE_UPDATE: "shared_module_update" },
    OnRestartRequiredReason: { APP_UPDATE: "app_update", OS_UPDATE: "os_update", PERIODIC: "periodic" },
    PlatformOs: { MAC: "mac", WIN: "win", ANDROID: "android", CROS: "cros", LINUX: "linux", OPENBSD: "openbsd", FUCHSIA: "fuchsia" },
    PlatformArch: { ARM: "arm", ARM64: "arm64", X86_32: "x86-32", X86_64: "x86-64", MIPS: "mips", MIPS64: "mips64" },
    ContextType: { TAB: "TAB", POPUP: "POPUP", BACKGROUND: "BACKGROUND", OFFSCREEN_DOCUMENT: "OFFSCREEN_DOCUMENT", SIDE_PANEL: "SIDE_PANEL" },
  };

  const storage = {
    local: area("local"),
    sync: area("sync"),
    session: area("session"),
    managed: { ...area("managed"), set: quiet(undefined), get: quiet({}) },
    onChanged: event("storage.onChanged"),
  };

  const i18n = {
    getMessage,
    getUILanguage: () => C.language,
    getAcceptLanguages: quiet([C.language, C.language.split("-")[0]]),
    detectLanguage: quiet({ isReliable: false, languages: [] }),
  };

  const chrome = { runtime, storage, i18n, extension: { getURL: url, inIncognitoContext: false, get lastError() { return lastError; } } };

  if (!content) {
    const tabs = {
      query: call("tabs.query", (info) => [info || {}]),
      get: call("tabs.get"),
      getCurrent: call("tabs.getCurrent"),
      create: call("tabs.create", (props) => [props || {}]),
      update: call("tabs.update", (...a) => (typeof a[0] === "number" ? a : [null, a[0] || {}])),
      remove: call("tabs.remove", (ids) => [Array.isArray(ids) ? ids : [ids]]),
      reload: call("tabs.reload", (...a) => (typeof a[0] === "number" ? [a[0], a[1] || {}] : [null, a[0] || {}])),
      duplicate: call("tabs.duplicate"),
      highlight: call("tabs.highlight", (info) => [info || {}]),
      move: call("tabs.move", (ids, props) => [Array.isArray(ids) ? ids : [ids], props || {}]),
      discard: call("tabs.discard"),
      goBack: call("tabs.goBack"),
      goForward: call("tabs.goForward"),
      sendMessage: (tabId, message, ...rest) => {
        const callback = typeof rest[rest.length - 1] === "function" ? rest.pop() : null;
        return settle(send("tabs.sendMessage", [tabId, message, rest[0] || {}]), callback);
      },
      connect: (tabId, info) => {
        const id = portId();
        const port = new Port(id, info?.name || "");
        send("tabs.connect", [id, port.name, tabId, info?.frameId ?? null]).catch(() => port.onDisconnect.emit([port]));
        return port;
      },
      captureVisibleTab: call("tabs.captureVisibleTab", (...a) => [typeof a[0] === "number" ? a[1] || {} : a[0] || {}]),
      executeScript: call("tabs.executeScript", (...a) => (typeof a[0] === "number" ? [a[0], a[1] || {}] : [null, a[0] || {}])),
      insertCSS: call("tabs.insertCSS", (...a) => (typeof a[0] === "number" ? [a[0], a[1] || {}] : [null, a[0] || {}])),
      removeCSS: call("tabs.removeCSS", (...a) => (typeof a[0] === "number" ? [a[0], a[1] || {}] : [null, a[0] || {}])),
      detectLanguage: quiet("und"),
      getZoom: call("tabs.getZoom", (id) => [id ?? null]),
      setZoom: call("tabs.setZoom", (...a) => (a.length > 1 ? a : [null, a[0]])),
      getZoomSettings: quiet({ mode: "automatic", scope: "per-origin", defaultZoomFactor: 1 }),
      setZoomSettings: quiet(undefined),
      group: call("tabs.group", (options) => [options || {}]),
      ungroup: call("tabs.ungroup", (ids) => [Array.isArray(ids) ? ids : [ids]]),
      onCreated: event("tabs.onCreated"),
      onUpdated: event("tabs.onUpdated"),
      onActivated: event("tabs.onActivated"),
      onActiveChanged: event("tabs.onActiveChanged"),
      onSelectionChanged: event("tabs.onSelectionChanged"),
      onHighlighted: event("tabs.onHighlighted"),
      onRemoved: event("tabs.onRemoved"),
      onReplaced: event("tabs.onReplaced"),
      onMoved: event("tabs.onMoved"),
      onAttached: event("tabs.onAttached"),
      onDetached: event("tabs.onDetached"),
      onZoomChange: event("tabs.onZoomChange"),
      TAB_ID_NONE: -1,
      TAB_INDEX_NONE: -1,
      MAX_CAPTURE_VISIBLE_TAB_CALLS_PER_SECOND: 2,
      TabStatus: { UNLOADED: "unloaded", LOADING: "loading", COMPLETE: "complete" },
      WindowType: { NORMAL: "normal", POPUP: "popup", PANEL: "panel", APP: "app", DEVTOOLS: "devtools" },
      MutedInfoReason: { USER: "user", CAPTURE: "capture", EXTENSION: "extension" },
    };
    const windows = {
      get: call("windows.get", (id, info) => [id, info || {}]),
      getCurrent: call("windows.get", (info) => [-2, info || {}]),
      getLastFocused: call("windows.get", (info) => [-2, info || {}]),
      getAll: call("windows.getAll", (info) => [info || {}]),
      create: call("windows.create", (data) => [data || {}]),
      update: call("windows.get", (id) => [id, {}]),
      remove: quiet(undefined),
      onCreated: event("windows.onCreated"),
      onRemoved: event("windows.onRemoved"),
      onFocusChanged: event("windows.onFocusChanged"),
      onBoundsChanged: event("windows.onBoundsChanged"),
      WINDOW_ID_NONE: -1,
      WINDOW_ID_CURRENT: -2,
      WindowType: { NORMAL: "normal", POPUP: "popup", PANEL: "panel", APP: "app", DEVTOOLS: "devtools" },
      WindowState: { NORMAL: "normal", MINIMIZED: "minimized", MAXIMIZED: "maximized", FULLSCREEN: "fullscreen", LOCKED_FULLSCREEN: "locked-fullscreen" },
      CreateType: { NORMAL: "normal", POPUP: "popup", PANEL: "panel" },
    };
    const action = {
      setBadgeText: call("action.set", (d) => ["badge", d || {}]),
      getBadgeText: call("action.get", (d) => ["badge", d || {}]),
      setBadgeBackgroundColor: call("action.set", (d) => ["badgeColor", d || {}]),
      getBadgeBackgroundColor: call("action.get", (d) => ["badgeColor", d || {}]),
      setBadgeTextColor: call("action.set", (d) => ["badgeTextColor", d || {}]),
      getBadgeTextColor: call("action.get", (d) => ["badgeTextColor", d || {}]),
      setTitle: call("action.set", (d) => ["title", d || {}]),
      getTitle: call("action.get", (d) => ["title", d || {}]),
      setPopup: call("action.set", (d) => ["popup", d || {}]),
      getPopup: call("action.get", (d) => ["popup", d || {}]),
      setIcon: (details, callback) => {
        const d = { ...(details || {}) };
        // ImageData can't cross as JSON: it goes as a picture.
        const picture = (data) => {
          if (!data || typeof data.width !== "number") return data;
          const canvas = new OffscreenCanvas(data.width, data.height);
          canvas.getContext("2d").putImageData(data, 0, 0);
          return canvas.convertToBlob().then((blob) => new Promise((resolve) => {
            const reader = new FileReader();
            reader.onload = () => resolve(reader.result);
            reader.readAsDataURL(blob);
          }));
        };
        const done = (async () => {
          if (d.imageData) {
            const sizes = typeof d.imageData.width === "number" ? { 16: d.imageData } : d.imageData;
            const entries = await Promise.all(Object.entries(sizes).map(async ([size, data]) => [size, await picture(data)]));
            d.imageData = Object.fromEntries(entries);
          }
          return send("action.set", ["icon", d]);
        })();
        return settle(done, callback);
      },
      enable: call("action.set", (tabId) => ["enabled", { tabId, value: true }]),
      disable: call("action.set", (tabId) => ["enabled", { tabId, value: false }]),
      isEnabled: call("action.get", (tabId) => ["enabled", { tabId }]),
      openPopup: call("action.openPopup"),
      getUserSettings: call("action.getUserSettings"),
      onClicked: event("action.onClicked"),
      onUserSettingsChanged: event("action.onUserSettingsChanged"),
    };
    const menus = {
      create: (props, callback) => {
        const id = props?.id ?? `menu-${Math.random().toString(36).slice(2)}`;
        const clean = { ...props, id };
        if (typeof clean.onclick === "function") {
          const onclick = clean.onclick;
          event("contextMenus.onClicked").addListener((info, tab) => info.menuItemId === id && onclick(info, tab));
          delete clean.onclick;
        }
        settle(send("menus.create", [clean]), callback || (() => {}));
        return id;
      },
      update: call("menus.update"),
      remove: call("menus.remove"),
      removeAll: call("menus.removeAll"),
      refresh: quiet(undefined),
      onClicked: event("contextMenus.onClicked"),
      onShown: event("contextMenus.onShown"),
      onHidden: event("contextMenus.onHidden"),
      ACTION_MENU_TOP_LEVEL_LIMIT: 6,
      ContextType: { ALL: "all", PAGE: "page", FRAME: "frame", SELECTION: "selection", LINK: "link", EDITABLE: "editable", IMAGE: "image", VIDEO: "video", AUDIO: "audio", LAUNCHER: "launcher", BROWSER_ACTION: "browser_action", PAGE_ACTION: "page_action", ACTION: "action" },
      ItemType: { NORMAL: "normal", CHECKBOX: "checkbox", RADIO: "radio", SEPARATOR: "separator" },
    };
    const scripting = {
      executeScript: call("scripting.executeScript", (d) => [d || {}]),
      insertCSS: call("scripting.insertCSS", (d) => [d || {}]),
      removeCSS: call("scripting.removeCSS", (d) => [d || {}]),
      registerContentScripts: call("scripting.register", (s) => [s || []]),
      updateContentScripts: call("scripting.update", (s) => [s || []]),
      unregisterContentScripts: call("scripting.unregister", (f) => [f || {}]),
      getRegisteredContentScripts: call("scripting.getRegistered", (f) => [f || {}]),
      ExecutionWorld: { ISOLATED: "ISOLATED", MAIN: "MAIN" },
      StyleOrigin: { AUTHOR: "AUTHOR", USER: "USER" },
    };
    const userScripts = {
      register: call("userScripts.register", (s) => [s || []]),
      update: call("userScripts.update", (s) => [s || []]),
      unregister: call("userScripts.unregister", (f) => [f || {}]),
      getScripts: call("userScripts.getScripts", (f) => [f || {}]),
      configureWorld: quiet(undefined),
      getWorldConfigurations: quiet([]),
      resetWorldConfiguration: quiet(undefined),
      execute: call("userScripts.execute", (d) => [d || {}]),
    };
    const dnr = {
      updateDynamicRules: call("dnr.update", (o) => ["dynamic", o || {}]),
      getDynamicRules: call("dnr.get", (f) => ["dynamic", f || {}]),
      updateSessionRules: call("dnr.update", (o) => ["session", o || {}]),
      getSessionRules: call("dnr.get", (f) => ["session", f || {}]),
      updateEnabledRulesets: call("dnr.rulesets", (o) => [o || {}]),
      getEnabledRulesets: call("dnr.enabledRulesets"),
      updateStaticRules: quiet(undefined),
      getDisabledRuleIds: quiet([]),
      getAvailableStaticRuleCount: quiet(30000),
      getMatchedRules: quiet({ rulesMatchedInfo: [] }),
      isRegexSupported: quiet({ isSupported: true }),
      setExtensionActionOptions: quiet(undefined),
      testMatchOutcome: quiet({ matchedRules: [] }),
      onRuleMatchedDebug: event("declarativeNetRequest.onRuleMatchedDebug"),
      MAX_NUMBER_OF_DYNAMIC_RULES: 30000,
      MAX_NUMBER_OF_UNSAFE_DYNAMIC_RULES: 5000,
      MAX_NUMBER_OF_SESSION_RULES: 5000,
      MAX_NUMBER_OF_UNSAFE_SESSION_RULES: 5000,
      MAX_NUMBER_OF_REGEX_RULES: 1000,
      MAX_NUMBER_OF_STATIC_RULESETS: 100,
      MAX_NUMBER_OF_ENABLED_STATIC_RULESETS: 50,
      GUARANTEED_MINIMUM_STATIC_RULES: 30000,
      DYNAMIC_RULESET_ID: "_dynamic",
      SESSION_RULESET_ID: "_session",
      ResourceType: { MAIN_FRAME: "main_frame", SUB_FRAME: "sub_frame", STYLESHEET: "stylesheet", SCRIPT: "script", IMAGE: "image", FONT: "font", OBJECT: "object", XMLHTTPREQUEST: "xmlhttprequest", PING: "ping", CSP_REPORT: "csp_report", MEDIA: "media", WEBSOCKET: "websocket", WEBTRANSPORT: "webtransport", WEBBUNDLE: "webbundle", OTHER: "other" },
      RuleActionType: { BLOCK: "block", REDIRECT: "redirect", ALLOW: "allow", UPGRADE_SCHEME: "upgradeScheme", MODIFY_HEADERS: "modifyHeaders", ALLOW_ALL_REQUESTS: "allowAllRequests" },
    };
    // A tab's requests, told by Search to the listeners whose filters take them (requestListeners);
    // onAuthRequired, asked when a site or a proxy an extension set wants a password (see __searchExtDeliver).
    let requestListenerId = 0;
    const sayListeners = () =>
      send("webRequest.listen", [[...requestListeners].map(([id, l]) => ({ id, event: l.name, urls: l.filter.urls || [], types: l.filter.types ?? null, tabId: l.filter.tabId ?? null, windowId: l.filter.windowId ?? null, spec: l.spec }))]).catch(() => {});
    const webRequestEvent = (name) => {
      const e = event(`webRequest.${name}`);
      e.addListener = (listener, filter, spec) => {
        authSpecs.set(listener, spec || []);
        if (typeof listener !== "function" || e.hasListener(listener)) return;
        Event.prototype.addListener.call(e, listener);
        if (name === "onAuthRequired") return;
        requestListeners.set(++requestListenerId, { name, listener, filter: filter || {}, spec: Array.isArray(spec) ? spec : [] });
        sayListeners();
      };
      e.removeListener = (listener) => {
        Event.prototype.removeListener.call(e, listener);
        for (const [id, l] of requestListeners) if (l.name === name && l.listener === listener) requestListeners.delete(id);
        sayListeners();
      };
      return e;
    };
    const webRequest = Object.fromEntries(
      ["onBeforeRequest", "onBeforeSendHeaders", "onSendHeaders", "onHeadersReceived", "onAuthRequired", "onResponseStarted", "onBeforeRedirect", "onCompleted", "onErrorOccurred", "onActionIgnored"].map((n) => [n, webRequestEvent(n)]),
    );
    Object.assign(webRequest, { handlerBehaviorChanged: quiet(undefined), MAX_HANDLER_BEHAVIOR_CHANGED_CALLS_PER_10_MINUTES: 20 });
    const webNavigation = {
      getFrame: call("webNavigation.getFrame", (d) => [d || {}]),
      getAllFrames: call("webNavigation.getAllFrames", (d) => [d || {}]),
      ...Object.fromEntries(["onBeforeNavigate", "onCommitted", "onDOMContentLoaded", "onCompleted", "onErrorOccurred", "onCreatedNavigationTarget", "onReferenceFragmentUpdated", "onTabReplaced", "onHistoryStateUpdated"].map((n) => [n, event(`webNavigation.${n}`)])),
    };
    const alarms = {
      create: (...a) => {
        const callback = typeof a[a.length - 1] === "function" ? a.pop() : null;
        const [name, info] = typeof a[0] === "string" ? a : ["", a[0]];
        return settle(send("alarms.create", [name || "", info || {}]), callback);
      },
      get: call("alarms.get", (name) => [name || ""]),
      getAll: call("alarms.getAll"),
      clear: call("alarms.clear", (name) => [name || ""]),
      clearAll: call("alarms.clearAll"),
      onAlarm: event("alarms.onAlarm"),
    };
    const notifications = {
      create: (...a) => {
        const callback = typeof a[a.length - 1] === "function" ? a.pop() : null;
        const [id, options] = typeof a[0] === "string" || a.length > 1 ? a : ["", a[0]];
        return settle(send("notifications.create", [id || "", options || {}]), callback);
      },
      update: call("notifications.update"),
      clear: call("notifications.clear"),
      getAll: call("notifications.getAll"),
      getPermissionLevel: quiet("granted"),
      onClicked: event("notifications.onClicked"),
      onButtonClicked: event("notifications.onButtonClicked"),
      onClosed: event("notifications.onClosed"),
      onPermissionLevelChanged: event("notifications.onPermissionLevelChanged"),
      onShowSettings: event("notifications.onShowSettings"),
      TemplateType: { BASIC: "basic", IMAGE: "image", LIST: "list", PROGRESS: "progress" },
      PermissionLevel: { GRANTED: "granted", DENIED: "denied" },
    };
    const permissions = {
      contains: call("permissions.contains", (p) => [p || {}]),
      getAll: call("permissions.getAll"),
      request: call("permissions.request", (p) => [p || {}]),
      remove: call("permissions.remove", (p) => [p || {}]),
      addHostAccessRequest: quiet(undefined),
      removeHostAccessRequest: quiet(undefined),
      onAdded: event("permissions.onAdded"),
      onRemoved: event("permissions.onRemoved"),
    };
    const cookies = {
      get: call("cookies.get", (d) => [d || {}]),
      getAll: call("cookies.getAll", (d) => [d || {}]),
      set: call("cookies.set", (d) => [d || {}]),
      remove: call("cookies.remove", (d) => [d || {}]),
      getAllCookieStores: quiet([{ id: "0", tabIds: [] }]),
      getPartitionKey: quiet({ partitionKey: {} }),
      onChanged: event("cookies.onChanged"),
      SameSiteStatus: { NO_RESTRICTION: "no_restriction", LAX: "lax", STRICT: "strict", UNSPECIFIED: "unspecified" },
      OnChangedCause: { EVICTED: "evicted", EXPIRED: "expired", EXPLICIT: "explicit", EXPIRED_OVERWRITE: "expired_overwrite", OVERWRITE: "overwrite" },
    };
    const commands = { getAll: call("commands.getAll"), onCommand: event("commands.onCommand") };
    const downloads = {
      download: call("downloads.download", (o) => [o || {}]),
      search: call("downloads.search", (q) => [q || {}]),
      pause: quiet(undefined),
      resume: quiet(undefined),
      cancel: quiet(undefined),
      open: call("downloads.open"),
      show: call("downloads.show"),
      showDefaultFolder: call("downloads.showDefaultFolder"),
      erase: call("downloads.erase", (q) => [q || {}]),
      removeFile: quiet(undefined),
      getFileIcon: quiet(undefined),
      setUiOptions: quiet(undefined),
      setShelfEnabled: () => {},
      acceptDanger: quiet(undefined),
      onCreated: event("downloads.onCreated"),
      onChanged: event("downloads.onChanged"),
      onErased: event("downloads.onErased"),
      onDeterminingFilename: event("downloads.onDeterminingFilename"),
    };
    const history = {
      search: call("history.search", (q) => [q || {}]),
      getVisits: call("history.getVisits", (d) => [d || {}]),
      addUrl: call("history.addUrl", (d) => [d || {}]),
      deleteUrl: call("history.deleteUrl", (d) => [d || {}]),
      deleteRange: call("history.deleteRange", (d) => [d || {}]),
      deleteAll: call("history.deleteAll"),
      onVisited: event("history.onVisited"),
      onVisitRemoved: event("history.onVisitRemoved"),
    };
    const bookmarks = {
      getTree: call("bookmarks.getTree"),
      getSubTree: call("bookmarks.getTree"),
      get: call("bookmarks.get", (ids) => [Array.isArray(ids) ? ids : [ids]]),
      getChildren: call("bookmarks.getChildren"),
      getRecent: call("bookmarks.getRecent"),
      search: call("bookmarks.search", (q) => [q]),
      create: call("bookmarks.create", (b) => [b || {}]),
      update: call("bookmarks.update"),
      remove: call("bookmarks.remove"),
      removeTree: call("bookmarks.remove"),
      move: call("bookmarks.move"),
      onCreated: event("bookmarks.onCreated"),
      onRemoved: event("bookmarks.onRemoved"),
      onChanged: event("bookmarks.onChanged"),
      onMoved: event("bookmarks.onMoved"),
      onChildrenReordered: event("bookmarks.onChildrenReordered"),
      onImportBegan: event("bookmarks.onImportBegan"),
      onImportEnded: event("bookmarks.onImportEnded"),
      MAX_WRITE_OPERATIONS_PER_HOUR: 1000000,
      MAX_SUSTAINED_WRITE_OPERATIONS_PER_MINUTE: 1000000,
    };
    const offscreen = {
      createDocument: call("offscreen.create", (d) => [d || {}]),
      closeDocument: call("offscreen.close"),
      hasDocument: call("offscreen.has"),
      Reason: Object.fromEntries(["TESTING", "AUDIO_PLAYBACK", "IFRAME_SCRIPTING", "DOM_SCRAPING", "BLOBS", "DOM_PARSER", "USER_MEDIA", "DISPLAY_MEDIA", "WEB_RTC", "CLIPBOARD", "LOCAL_STORAGE", "WORKERS", "BATTERY_STATUS", "MATCH_MEDIA", "GEOLOCATION"].map((r) => [r, r])),
    };
    const sidePanel = {
      setOptions: call("sidePanel.setOptions", (o) => [o || {}]),
      getOptions: call("sidePanel.getOptions", (o) => [o || {}]),
      setPanelBehavior: call("sidePanel.setBehavior", (o) => [o || {}]),
      getPanelBehavior: call("sidePanel.getBehavior"),
      open: call("sidePanel.open", (o) => [o || {}]),
      close: call("sidePanel.close", (o) => [o || {}]),
      onOpened: event("sidePanel.onOpened"),
      onClosed: event("sidePanel.onClosed"),
    };
    const identity = {
      getRedirectURL: (path = "") => `https://${C.id}.chromiumapp.org/${String(path).replace(/^\//, "")}`,
      launchWebAuthFlow: call("identity.launchWebAuthFlow", (d) => [d || {}]),
      getAuthToken: call("identity.getAuthToken", (d) => [d || {}]),
      removeCachedAuthToken: quiet(undefined),
      clearAllCachedAuthTokens: quiet(undefined),
      getProfileUserInfo: quiet({ email: "", id: "" }),
      getAccounts: quiet([]),
      onSignInChanged: event("identity.onSignInChanged"),
    };
    const setting = (name) => ({
      get: call("privacy.get", () => [name]),
      set: quiet(undefined),
      clear: quiet(undefined),
      onChange: event(`privacy.${name}.onChange`),
    });
    const privacy = {
      network: { networkPredictionEnabled: setting("networkPredictionEnabled"), webRTCIPHandlingPolicy: setting("webRTCIPHandlingPolicy") },
      services: { alternateErrorPagesEnabled: setting("off"), autofillEnabled: setting("off"), autofillAddressEnabled: setting("off"), autofillCreditCardEnabled: setting("off"), passwordSavingEnabled: setting("off"), safeBrowsingEnabled: setting("off"), searchSuggestEnabled: setting("off"), spellingServiceEnabled: setting("off"), translationServiceEnabled: setting("off") },
      websites: { thirdPartyCookiesAllowed: setting("on"), hyperlinkAuditingEnabled: setting("off"), referrersEnabled: setting("on"), doNotTrackEnabled: setting("off"), protectedContentEnabled: setting("on"), topicsEnabled: setting("off"), fledgeEnabled: setting("off"), adMeasurementEnabled: setting("off") },
    };
    const browsingData = Object.fromEntries(
      ["remove", "removeAppcache", "removeCache", "removeCacheStorage", "removeCookies", "removeDownloads", "removeFileSystems", "removeFormData", "removeHistory", "removeIndexedDB", "removeLocalStorage", "removePasswords", "removeServiceWorkers", "removeWebSQL"].map((n) => [n, call(`browsingData.${n}`)]),
    );
    browsingData.settings = quiet({ options: { since: 0 }, dataToRemove: {}, dataRemovalPermitted: {} });
    const sessions = {
      getRecentlyClosed: call("sessions.getRecentlyClosed"),
      getDevices: quiet([]),
      restore: call("sessions.restore"),
      onChanged: event("sessions.onChanged"),
      MAX_SESSION_RESULTS: 25,
    };
    const tts = {
      speak: call("tts.speak", (text, options) => [String(text), options || {}]),
      stop: call("tts.stop"),
      pause: quiet(undefined),
      resume: quiet(undefined),
      isSpeaking: quiet(false),
      getVoices: quiet([]),
      onVoicesChanged: event("tts.onVoicesChanged"),
    };
    const idle = { queryState: quiet("active"), setDetectionInterval: () => {}, getAutoLockDelay: quiet(0), onStateChanged: event("idle.onStateChanged"), IdleState: { ACTIVE: "active", IDLE: "idle", LOCKED: "locked" } };
    const fontSettings = { getFontList: call("fontSettings.getFontList"), getFont: quiet({ fontId: "", levelOfControl: "not_controllable" }), setFont: quiet(undefined), clearFont: quiet(undefined), getDefaultFontSize: quiet({ pixelSize: 16, levelOfControl: "not_controllable" }), setDefaultFontSize: quiet(undefined), onFontChanged: event("fontSettings.onFontChanged") };
    const topSites = { get: call("topSites.get") };
    const tabGroups = {
      get: call("tabGroups.get"),
      query: call("tabGroups.query", (info) => [info || {}]),
      update: call("tabGroups.update", (id, props) => [id, props || {}]),
      move: call("tabGroups.move", (id, props) => [id, props || {}]),
      onCreated: event("tabGroups.onCreated"),
      onUpdated: event("tabGroups.onUpdated"),
      onRemoved: event("tabGroups.onRemoved"),
      onMoved: event("tabGroups.onMoved"),
      TAB_GROUP_ID_NONE: -1,
      Color: { GREY: "grey", BLUE: "blue", RED: "red", YELLOW: "yellow", GREEN: "green", PINK: "pink", PURPLE: "purple", CYAN: "cyan", ORANGE: "orange" },
    };
    const system = {
      cpu: { getInfo: quiet({ numOfProcessors: navigator.hardwareConcurrency || 1, archName: "x86_64", modelName: "", features: [], processors: [] }) },
      memory: { getInfo: quiet({ capacity: 0, availableCapacity: 0 }) },
      display: { getInfo: quiet([]), onDisplayChanged: event("system.display.onDisplayChanged") },
      storage: { getInfo: quiet([]), onAttached: event("system.storage.onAttached"), onDetached: event("system.storage.onDetached") },
    };
    const power = { requestKeepAwake: () => {}, releaseKeepAwake: () => {} };
    const declarativeContent = {
      onPageChanged: event("declarativeContent.onPageChanged"),
      PageStateMatcher: class { constructor(o) { Object.assign(this, o); } },
      ShowAction: class {},
      ShowPageAction: class {},
      SetIcon: class { constructor(o) { Object.assign(this, o); } },
      RequestContentScript: class { constructor(o) { Object.assign(this, o); } },
    };
    const extension = {
      ...chrome.extension,
      getViews: () => [window],
      getBackgroundPage: () => (C.kind === "background" ? window : null),
      isAllowedIncognitoAccess: quiet(false),
      isAllowedFileSchemeAccess: quiet(false),
      setUpdateUrlData: () => {},
      sendRequest: runtime.sendMessage,
      onRequest: runtime.onMessage,
      ViewType: { TAB: "tab", POPUP: "popup" },
    };
    const contentSettings = Object.fromEntries(
      ["cookies", "images", "javascript", "location", "plugins", "popups", "notifications", "microphone", "camera", "automaticDownloads", "clipboard"].map((n) => [n, { get: quiet({ setting: "allow" }), set: quiet(undefined), clear: quiet(undefined), getResourceIdentifiers: quiet([]) }]),
    );
    const debuggerApi = { attach: call("unsupported", () => ["debugger"]), detach: quiet(undefined), sendCommand: call("unsupported", () => ["debugger"]), getTargets: quiet([]), onEvent: event("debugger.onEvent"), onDetach: event("debugger.onDetach") };
    const proxy = { settings: { get: call("proxy.get"), set: call("proxy.set"), clear: call("proxy.clear"), onChange: event("proxy.settings.onChange") }, onProxyError: event("proxy.onProxyError") };
    // Screen capture (the Mac's ExtensionCapture) on getDisplayMedia: the desktop's own picker says
    // what is shared, a screen or a window, since WebKitGTK can't capture one tab by itself. A
    // stream id stands for "the screen" and Chrome's getUserMedia({chromeMediaSource}) takes it.
    const streamId = () => `search-screen-${Math.random().toString(36).slice(2)}`;
    const desktopCapture = {
      chooseDesktopMedia(sources, tab, callback) {
        const done = typeof tab === "function" ? tab : callback;
        setTimeout(() => done && done(streamId(), { canRequestAudioTrack: (sources || []).includes("audio") }), 0);
        return 1;
      },
      cancelChooseDesktopMedia: () => {},
      DesktopCaptureSourceType: { SCREEN: "screen", WINDOW: "window", TAB: "tab", AUDIO: "audio" },
    };
    // WebKit starts a recording only from a click being handled. With none (a background or an
    // offscreen document recording on a message), Search asks you, then calls getDisplayMedia here
    // itself, which WebKit counts as a click: through the copy kept before the extension's own code
    // ran, the stream kept under a token until handed over (the Mac's ExtensionCapture).
    const display = navigator.mediaDevices && navigator.mediaDevices.getDisplayMedia ? navigator.mediaDevices.getDisplayMedia.bind(navigator.mediaDevices) : null;
    const held = new Map();
    if (display && !content) {
      Object.defineProperty(globalThis, Symbol.for("search.capture"), {
        value: (token, audio) => display({ video: true, audio: !!audio }).then((stream) => (held.set(token, stream), { ok: true }), (e) => ({ error: e.name, message: e.message })),
      });
    }
    const shared = (options) => {
      const audio = !!(options && options.audio);
      if (!display) return Promise.reject(new DOMException("Screen capture is not available", "NotSupportedError"));
      return display({ video: true, audio }).catch((e) => {
        // No click being handled, or a page in no window, which has no focus: Search starts it.
        if (content || !/gesture|focus/i.test(e.message)) throw e;
        return send("capture.start", [{ audio }]).then(({ token }) => {
          const stream = held.get(token);
          held.delete(token);
          if (!stream) throw new DOMException("Permission denied", "NotAllowedError");
          return stream;
        }, (error) => {
          throw new DOMException(error.message, "NotAllowedError");
        });
      });
    };
    const tabCapture = {
      capture: (options, callback) => {
        const stream = shared(options);
        if (!callback) return stream;
        stream.then(callback, () => callback(null));
      },
      getMediaStreamId: (options, callback) => (callback ? setTimeout(() => callback(streamId()), 0) : Promise.resolve(streamId())),
      getCapturedTabs: quiet([]),
      onStatusChanged: event("tabCapture.onStatusChanged"),
    };
    if (navigator.mediaDevices && navigator.mediaDevices.getUserMedia) {
      const own = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
      const screen = (c) => !!c && typeof c === "object" && /^(desktop|tab|screen)$/.test((c.mandatory && c.mandatory.chromeMediaSource) || c.chromeMediaSource || "");
      navigator.mediaDevices.getUserMedia = (c = {}) => (screen(c.video) || screen(c.audio) ? shared({ audio: !!c.audio }) : own(c));
    }
    const omnibox = { setDefaultSuggestion: quiet(undefined), onInputStarted: event("omnibox.onInputStarted"), onInputChanged: event("omnibox.onInputChanged"), onInputEntered: event("omnibox.onInputEntered"), onInputCancelled: event("omnibox.onInputCancelled"), onDeleteSuggestion: event("omnibox.onDeleteSuggestion") };

    Object.assign(chrome, {
      tabs, windows, action, scripting, userScripts, webRequest, webNavigation, alarms, notifications, permissions, cookies, commands,
      downloads, history, bookmarks, offscreen, sidePanel, identity, privacy, browsingData, sessions, tts, idle, fontSettings, topSites,
      tabGroups, system, power, declarativeContent, extension, contentSettings, proxy, omnibox, desktopCapture, tabCapture,
      contextMenus: menus, menus, declarativeNetRequest: dnr, debugger: debuggerApi,
      browserAction: action, pageAction: { ...action, show: call("action.set", (tabId) => ["enabled", { tabId, value: true }]), hide: call("action.set", (tabId) => ["enabled", { tabId, value: false }]) },
      management: { getSelf: call("management.getSelf"), getAll: call("management.getAll"), get: call("management.get"), setEnabled: quiet(undefined), uninstallSelf: call("management.uninstallSelf"), onInstalled: event("management.onInstalled"), onUninstalled: event("management.onUninstalled"), onEnabled: event("management.onEnabled"), onDisabled: event("management.onDisabled") },
    });

    // chrome.devtools (the Mac's ExtensionDevtools), in a devtools page Search loaded for View ›
    // Extension DevTools (extensions/devtools.rs) and in its panels. A panel is a frame of that
    // page, laid over it when the window's panel is picked; it uses its parent's chrome.devtools,
    // so onShown gets the panel's own window.
    const devtools = (given) => {
      const failed = (error) => [null, { isError: true, code: "E_FAILED", description: String(error?.message || error), details: [] }];
      const unsupported = (name, callback) => settle(Promise.reject(new Error(`chrome.devtools.${name} is not supported by Search.`)), callback);
      const inspectedWindow = {
        tabId: given.tabId,
        eval(expression, options, callback) {
          if (typeof options === "function") [callback, options] = [options, undefined];
          const response = send("devtools.inspectedWindow.eval", [String(expression), options || {}]).then((r) => (Array.isArray(r) ? r : failed("No reply from the inspected page")), failed);
          if (typeof callback !== "function") {
            return response.then(([value, info]) => {
              if (info) throw new Error(info.value || info.description);
              return value;
            });
          }
          response.then(([value, info]) => callback(info ? undefined : value, info || undefined));
        },
        reload: (options) => send("devtools.inspectedWindow.reload", [options || {}]),
        getResources: (callback) => unsupported("inspectedWindow.getResources", callback),
        onResourceAdded: event("devtools.inspectedWindow.onResourceAdded"),
        onResourceContentCommitted: event("devtools.inspectedWindow.onResourceContentCommitted"),
      };
      // The inspected tab's requests since the window opened, kept by Search as HAR entries
      // (extensions/devtools.rs); a finished one comes with its number, for getContent.
      const network = {
        onNavigated: event("devtools.network.onNavigated"),
        onRequestFinished: event("devtools.network.onRequestFinished"),
        getHAR: call("devtools.network.getHAR"),
      };
      event("devtools.network.finished").addListener((entry, n) => {
        entry.getContent = (callback) => {
          const got = send("devtools.network.getContent", [n]).catch(() => [null, ""]);
          if (typeof callback !== "function") return got.then(([content]) => content);
          got.then(([content, encoding]) => callback(content, encoding));
        };
        network.onRequestFinished.emit([entry]);
      });
      const made = new Map();
      let shown = null;
      let waiting = null;
      const hide = () => {
        const entry = shown === null ? null : made.get(shown);
        shown = waiting = null;
        if (!entry) return;
        entry.frame.style.display = "none";
        if (entry.loaded) entry.panel.onHidden.emit([]);
      };
      const show = (id) => {
        const entry = made.get(id);
        if (!entry) return void (waiting = id);
        waiting = null;
        if (shown === id) return;
        if (shown !== null) hide();
        shown = id;
        if (entry.frame) {
          entry.frame.style.display = "block";
          if (entry.loaded) entry.panel.onShown.emit([entry.frame.contentWindow]);
          return;
        }
        const frame = document.createElement("iframe");
        frame.style.cssText = "position:fixed;inset:0;width:100%;height:100%;border:0;z-index:2147483647;background:Canvas";
        frame.addEventListener("load", () => {
          entry.loaded = true;
          if (shown === id) entry.panel.onShown.emit([frame.contentWindow]);
        });
        frame.src = url(entry.page);
        entry.frame = frame;
        (document.body || document.documentElement).appendChild(frame);
      };
      // From Search, as the window's panel is picked.
      event("devtools.show").addListener(show);
      event("devtools.hide").addListener(hide);
      const panels = {
        themeName: given.theme,
        elements: { onSelectionChanged: event("devtools.panels.elements.onSelectionChanged") },
        sources: { onSelectionChanged: event("devtools.panels.sources.onSelectionChanged") },
        create(title, iconPath, pagePath, callback) {
          const page = String(pagePath || "");
          const created = send("devtools.panels.create", [String(title || ""), String(iconPath || ""), page]).then((id) => {
            const panel = {
              onShown: new Event(`devtools.panel.${id}.onShown`),
              onHidden: new Event(`devtools.panel.${id}.onHidden`),
              onSearch: new Event(`devtools.panel.${id}.onSearch`),
              createStatusBarButton() {
                throw new Error("DevTools status bar buttons are not supported by Search.");
              },
              show: () => send("devtools.panels.show", [id]),
            };
            made.set(id, { panel, page: page.replace(/^\//, ""), frame: null, loaded: false });
            if (waiting === id) setTimeout(() => waiting === id && show(id), 0);
            return panel;
          });
          return settle(created, callback);
        },
        openResource: (resource, line, column, callback) => unsupported("panels.openResource", typeof column === "function" ? column : callback),
      };
      const hub = { inspectedWindow, panels, network };
      Object.defineProperty(globalThis, "__searchDevtools", { value: hub });
      return hub;
    };
    if (C.devtools) {
      try {
        const hub = window.parent !== window ? window.parent.__searchDevtools : devtools(C.devtools);
        if (hub) chrome.devtools = hub;
      } catch (_) {}
    }

    // An MV3 service worker runs here as a page: what only a worker has is filled in.
    if (C.kind === "background") {
      // Relative to the worker's own script, as in a worker, not to the page it runs in here
      // (/_search/background.html): the worker is the first script after this one.
      const base = () => document.currentScript?.src || [...document.scripts].find((s) => s.src && !s.src.endsWith("/_search/api.js"))?.src || location.href;
      const load = (src) => {
        const href = new URL(src, base()).href;
        const request = new XMLHttpRequest();
        request.open("GET", href, false);
        request.send();
        if (request.status >= 400) throw new Error(`importScripts: ${src} failed to load`);
        (0, eval)(`${request.responseText}\n//# sourceURL=${href}`);
      };
      globalThis.importScripts = (...sources) => sources.forEach(load);
      globalThis.registration = globalThis.registration || { scope: url(""), active: { state: "activated" }, showNotification: (title, options) => notifications.create("", { type: "basic", title, message: options?.body || "", iconUrl: options?.icon || "" }), unregister: () => Promise.resolve(true) };
      globalThis.skipWaiting = () => Promise.resolve();
      globalThis.clients = globalThis.clients || { claim: () => Promise.resolve(), matchAll: () => Promise.resolve([]), openWindow: (u) => tabs.create({ url: u }), get: () => Promise.resolve(null) };
      globalThis.serviceWorker = globalThis.serviceWorker || globalThis.registration.active;
    }
  } else {
    // Content scripts may ask the extension's native host too, through the background, in Chrome; not here.
    chrome.runtime.getURL = url;
  }

  // What the manifest names no permission for, required or optional, isn't there, as in Chrome.
  // Search refuses its calls too: this runs beside the extension's own code.
  for (const name of C.absent || []) {
    const [space, part] = name.split(".");
    if (!part) delete chrome[space];
    else if (chrome[space]) delete chrome[space][part];
  }

  Object.defineProperty(globalThis, "chrome", { value: chrome, writable: true, configurable: true });
  if (!globalThis.browser) globalThis.browser = chrome;

  // A user script's messages, from its own world.
  if (C.kind === "user") {
    chrome.runtime.sendMessage = (message, callback) => settle(send("runtime.userScriptMessage", [message]), callback);
  }
})();
