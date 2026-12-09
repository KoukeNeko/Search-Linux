// The device toolbar's sensors (devices.rs), in the page's world: the values given and nothing
// else. From the Mac's DeviceToolbar.swift.
function (v) {
  if (v.position || v.unavailable) {
    const fix = () => {
      const p = v.position;
      const coords = { latitude: p.latitude, longitude: p.longitude, accuracy: p.accuracy,
        altitude: null, altitudeAccuracy: null, heading: null, speed: null };
      coords.toJSON = () => Object.assign({}, coords);
      const position = { coords, timestamp: Date.now() };
      position.toJSON = () => ({ coords: coords.toJSON(), timestamp: position.timestamp });
      return position;
    };
    const answer = (success, failure) => setTimeout(() => {
      if (v.unavailable) {
        if (typeof failure === "function") failure({ code: 2, message: "Position unavailable",
          PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 });
      } else if (typeof success === "function") {
        success(fix());
      }
    }, 0);
    let watches = 0;
    const own = (name, value) => Object.defineProperty(Geolocation.prototype, name,
      { value, writable: true, configurable: true, enumerable: true });
    if (typeof Geolocation === "function") {
      own("getCurrentPosition", function getCurrentPosition(success, failure) { answer(success, failure); });
      own("watchPosition", function watchPosition(success, failure) { answer(success, failure); return ++watches; });
      own("clearWatch", function clearWatch() {});
    }
  }
  if (v.orientation) {
    const o = v.orientation;
    const fire = () => {
      let event = null;
      try {
        event = new DeviceOrientationEvent("deviceorientation", { alpha: o.alpha, beta: o.beta, gamma: o.gamma, absolute: false });
      } catch (e) {}
      // This WebKit may have no such event, or one that keeps no values.
      if (!event || event.alpha !== o.alpha) {
        event = new Event("deviceorientation");
        for (const key of ["alpha", "beta", "gamma"]) Object.defineProperty(event, key, { value: o[key], enumerable: true });
        Object.defineProperty(event, "absolute", { value: false, enumerable: true });
      }
      window.dispatchEvent(event);
    };
    if (document.readyState === "complete") fire(); else window.addEventListener("load", fire, { once: true });
    setInterval(fire, 1000);
  }
}
