// YouTube's ads (the Mac's YouTubeAds.swift, its page script): the ad schedule taken out of the
// player's data before the player reads it, YouTube's blocker tests answered in the page. In the
// page's world, before its scripts, only while the block list is on for the tab.
(function () {
  'use strict';
  if (["youtube.com","www.youtube.com","m.youtube.com","music.youtube.com","youtube-nocookie.com","www.youtube-nocookie.com"].indexOf(location.hostname) < 0) return;
  // Taken now, before the page runs: what the page puts in their
  // place later is never what this calls.
  var apply = Reflect.apply, owns = Object.prototype.hasOwnProperty,
      define = Object.defineProperty, isArray = Array.isArray,
      rawParse = JSON.parse, rawStringify = JSON.stringify, assign = Object.assign,
      rawAtob = window.atob, rawBtoa = window.btoa;
  var ads = ['adPlacements', 'adSlots', 'playerAds', 'adBreakHeartbeatParams'];
  var marks = ['responseContext', 'playabilityStatus', 'streamingData', 'videoDetails'];
  function plain(o) { return o !== null && typeof o === 'object' && !isArray(o); }
  function youtubes(o) {
    for (var i = 0; i < marks.length; i++) if (apply(owns, o, [marks[i]])) return true;
    return false;
  }
  // Whether it took anything out.
  function strip(o) {
    if (!plain(o) || !youtubes(o)) return false;
    var cut = false;
    for (var i = 0; i < ads.length; i++) if (apply(owns, o, [ads[i]])) { delete o[ads[i]]; cut = true; }
    return cut;
  }
  // The wall, written over an answer that said OK: the answer keeps
  // its status and its video. Any other status is taken as written.
  var wall = 'bkaEnforcementMessageViewModel';
  function walled(v) {
    return plain(v) && plain(v.errorScreen) && apply(owns, v.errorScreen, ['enforcementMessageViewModel']);
  }
  function hold(o) {
    var aux = o.auxiliaryUi, shown = plain(aux) && plain(aux.messageRenderers) && aux.messageRenderers;
    if (!shown || !apply(owns, shown, [wall]) || !apply(owns, o, ['playabilityStatus'])) return;
    var status = o.playabilityStatus, details = o.videoDetails, refused = false;
    define(o, 'playabilityStatus', {
      get: function () { return status; },
      set: function (v) { if (walled(v)) refused = true; else status = v; },
      enumerable: true, configurable: true
    });
    define(o, 'videoDetails', {
      get: function () { return details; },
      set: function (v) { if (v !== undefined || !refused) details = v; },
      enumerable: true, configurable: true
    });
  }
  // The video an answer is for, if it says; never a live one, whose
  // start a reload would move.
  function videoOf(o) {
    var d = plain(o) && o.videoDetails;
    if (!plain(d) || d.isLive === true || d.isLiveContent === true) return null;
    return typeof d.videoId === 'string' ? d.videoId : null;
  }
  function one(o) {
    if (!plain(o)) return;
    var cut = strip(o), id = videoOf(o);
    if (youtubes(o)) hold(o);
    if (apply(owns, o, ['playerResponse']) && plain(o.playerResponse)) {
      if (strip(o.playerResponse)) cut = true;
      id = id || videoOf(o.playerResponse);
      if (youtubes(o.playerResponse)) hold(o.playerResponse);
    }
    if (cut && id) {
      rememberStripped(id);
      later(id);
    }
    return cut;
  }
  // Whatever happens in here, the page gets back what it asked for.
  function prune(value) {
    try {
      if (isArray(value)) {
        for (var i = 0; i < value.length && i < 8; i++) one(value[i]);
      } else {
        one(value);
      }
    } catch (e) {}
    return value;
  }
  try {
    var parse = JSON.parse;
    if (typeof parse === 'function') {
      define(JSON, 'parse', {
        value: ({ parse(text, reviver) { return prune(apply(parse, JSON, arguments)); } }).parse,
        writable: true, enumerable: false, configurable: true
      });
    }
  } catch (e) {}
  try {
    var json = typeof Response === 'function' && Response.prototype.json;
    var then = Promise.prototype.then;
    if (typeof json === 'function') {
      define(Response.prototype, 'json', {
        value: ({ json() { return apply(then, apply(json, this, []), [prune]); } }).json,
        writable: true, enumerable: true, configurable: true
      });
    }
  } catch (e) {}
  // The ad id and the ad reports Shield blocks, answered here with
  // an empty 200 instead of failing: YouTube counts a failure as a
  // blocker. Nothing is sent.
  var tested = /^https?:\/\/(?:googleads\.g\.doubleclick\.net\/pagead\/id|(?:[^\/]+\.)?youtube\.com(?:\/api\/stats\/ads|\/pagead\/|\/ptracking|\/api\/stats\/qoe\?.*adformat=))/;
  function answered(u) {
    try { return tested.test(String(new URL(u, location.href))); } catch (e) { return false; }
  }
  // The player's own request for a video, asked as one that comes
  // with no ad schedule (#2028). Taking the schedule out of the
  // answer isn't enough: an answer issued with a pre-roll has the
  // video stream hold back the video for most of that ad's length,
  // black with a spinner, whatever the player is told afterwards.
  // So the request for a video on YouTube's website (client WEB or
  // MWEB: never Music, an embed or a TV) goes out with `ask` added
  // to its player params (protobuf fields appended, the request's
  // own kept: a clip's or a preview's still say what they said) and
  // a mark on its referer, and the server answers with no ads to
  // hold for. The video, the account and everything else in the
  // request go as they came. Per request: should YouTube answer it
  // with a status other than OK, the request is sent again as it
  // came and that answer is the one the page gets; an HTTP 4xx does
  // the same and stops asking this way for the page. `ask` is the
  // Mac's askParams (protobuf, base64url: field 20 = 1, field 100 = ".").
  var ask = 'oAEBogYBLg', askRefused = false;
  function playerRequest(u) {
    try {
      var url = new URL(u, location.href);
      return url.pathname === '/youtubei/v1/player' && ["youtube.com","www.youtube.com","m.youtube.com","music.youtube.com","youtube-nocookie.com","www.youtube-nocookie.com"].indexOf(url.hostname) >= 0;
    } catch (e) { return false; }
  }
  // The request's params with `ask`'s fields appended (in a
  // protobuf the last value of a field wins), in the same alphabet
  // and padding; null if they can't be read.
  function withAsk(params) {
    if (params === undefined || params === null || params === '') return ask;
    if (typeof params !== 'string' || typeof rawAtob !== 'function' || typeof rawBtoa !== 'function') return null;
    var url = /[-_]/.test(params), padded = params.indexOf('=') >= 0, text = params.replace(/=+$/, '');
    var std = text.replace(/-/g, '+').replace(/_/g, '/');
    while (std.length % 4) std += '=';
    var mine = ask.replace(/-/g, '+').replace(/_/g, '/');
    while (mine.length % 4) mine += '=';
    var joined;
    try { joined = apply(rawBtoa, window, [apply(rawAtob, window, [std]) + apply(rawAtob, window, [mine])]); } catch (e) { return null; }
    if (url) joined = joined.replace(/\+/g, '-').replace(/\//g, '_');
    return padded ? joined : joined.replace(/=+$/, '');
  }
  // The request's text as it should go, or null to send it as it is.
  function rephrase(text) {
    if (!ask || askRefused || typeof text !== 'string') return null;
    var o;
    try { o = apply(rawParse, JSON, [text]); } catch (e) { return null; }
    if (!plain(o) || typeof o.videoId !== 'string' || !plain(o.context) || !plain(o.context.client)) return null;
    var name = o.context.client.clientName;
    if (name !== 'WEB' && name !== 'MWEB') return null;
    var params = withAsk(o.params);
    if (params === null) return null;
    o.params = params;
    var playback = o.playbackContext, content = plain(playback) && playback.contentPlaybackContext;
    if (plain(content) && typeof content.referer === 'string' && content.referer.indexOf('#') < 0) content.referer += '#reloadxhr';
    return apply(rawStringify, JSON, [o]);
  }
  // A request whose body may be gzip, as the player sends it: read,
  // rephrased, and packed again the same way. Null: send as it is.
  var RawRequest = window.Request, RawResponse = window.Response, RawBlob = window.Blob;
  var Unzip = window.DecompressionStream, Zip = window.CompressionStream;
  var Encoder = window.TextEncoder, Decoder = window.TextDecoder;
  function bytesOf(input, init) {
    var body = init && init.body;
    if (typeof body === 'string') return Promise.resolve(body);
    if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return Promise.resolve(body);
    if (body == null && RawRequest && input instanceof RawRequest && input.method === 'POST') return input.clone().arrayBuffer();
    return null;
  }
  function rephraseBody(body) {
    if (typeof body === 'string') return Promise.resolve(rephrase(body));
    var view = new Uint8Array(ArrayBuffer.isView(body) ? body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength) : body);
    var zipped = view.length > 2 && view[0] === 0x1f && view[1] === 0x8b;
    if (zipped && !(Unzip && Zip)) return Promise.resolve(null);
    if (!zipped && !(Encoder && Decoder)) return Promise.resolve(null);
    var text = zipped
      ? new RawResponse(new RawBlob([view]).stream().pipeThrough(new Unzip('gzip'))).text()
      : Promise.resolve(new Decoder().decode(view));
    return text.then(function (t) {
      var again = rephrase(t);
      if (again === null) return null;
      if (!zipped) return new Encoder().encode(again);
      return new RawResponse(new RawBlob([again]).stream().pipeThrough(new Zip('gzip'))).arrayBuffer();
    });
  }
  // Whether an answer to an asked request is one to keep: HTTP OK
  // and a playability status of OK. Anything unreadable is kept.
  function playable(response) {
    if (!response || typeof response.status !== 'number') return Promise.resolve(true);
    if (response.status >= 400 && response.status < 500) { askRefused = true; return Promise.resolve(false); }
    if (!response.ok || typeof response.clone !== 'function') return Promise.resolve(true);
    return response.clone().text().then(function (t) {
      var o = apply(rawParse, JSON, [t]);
      var status = plain(o) && plain(o.playabilityStatus) && o.playabilityStatus.status;
      return typeof status !== 'string' || status === 'OK';
    }, function () { return true; }).then(null, function () { return true; });
  }
  try {
    var fetch = window.fetch;
    if (typeof fetch === 'function') {
      window.fetch = ({ fetch(input, init) {
        var u = typeof input === 'string' || input instanceof URL ? input : input && input.url;
        if (u && answered(u)) return Promise.resolve(new Response('', { status: 200, statusText: 'OK' }));
        if (u && ask && !askRefused && playerRequest(u)) {
          var self = this, args = arguments, read = null, original = args;
          try {
            // The request as it came, kept whole for a second send.
            if (RawRequest && input instanceof RawRequest) original = [input.clone()];
            read = bytesOf(input, init);
          } catch (e) { read = null; }
          if (read) {
            var asIs = function () { return apply(fetch, self, original); };
            return read.then(rephraseBody).then(function (body) {
              if (body === null) return asIs();
              var changed = assign({}, init, { body: body });
              var sent = RawRequest && input instanceof RawRequest
                ? apply(fetch, self, [new RawRequest(input, changed)])
                : apply(fetch, self, [input, changed]);
              return sent.then(function (response) {
                return playable(response).then(function (keep) { return keep ? response : asIs(); });
              });
            }, asIs);
          }
        }
        return apply(fetch, this, arguments);
      } }).fetch;
    }
  } catch (e) {}
  try {
    var X = XMLHttpRequest.prototype, open = X.open, send = X.send, asked = new WeakMap();
    X.open = ({ open(method, u) {
      if (answered(u)) asked.set(this, String(new URL(u, location.href))); else asked.delete(this);
      return apply(open, this, arguments);
    } }).open;
    X.send = ({ send() {
      var u = asked.get(this);
      if (!u) return apply(send, this, arguments);
      var request = this;
      define(request, 'readyState', { value: 4 });
      define(request, 'status', { value: 200 });
      define(request, 'statusText', { value: 'OK' });
      define(request, 'responseText', { value: '' });
      define(request, 'response', { value: '' });
      define(request, 'responseURL', { value: u });
      setTimeout(function () {
        request.dispatchEvent(new Event('readystatechange'));
        request.dispatchEvent(new ProgressEvent('load'));
        request.dispatchEvent(new ProgressEvent('loadend'));
      }, 0);
    } }).send;
  } catch (e) {}
  try {
    var beacon = navigator.sendBeacon;
    if (typeof beacon === 'function') {
      navigator.sendBeacon = ({ sendBeacon(u) {
        return answered(u) ? true : apply(beacon, this, arguments);
      } }).sendBeacon;
    }
  } catch (e) {}
  // YouTube's player can be told, by an experiment flag, to count
  // a pre-roll the server streams (SABR) as a blocker when the
  // player's data has no pre-roll in its schedule — which is what
  // taking the schedule out above leaves (b485e332 base.js: the
  // m.p_ check under html5_enable_t1_enf_on_sabr). The flag is
  // turned off where YouTube's own config holds it, so the player
  // skips that check rather than failing it. Nothing else in the
  // config is touched.
  var sabr = 'html5_enable_t1_enf_on_sabr';
  function quiet(d) {
    try {
      var configs = plain(d) && d.WEB_PLAYER_CONTEXT_CONFIGS;
      if (plain(configs)) {
        for (var k in configs) {
          var c = configs[k];
          if (plain(c) && typeof c.serializedExperimentFlags === 'string' && c.serializedExperimentFlags.indexOf(sabr + '=true') >= 0)
            c.serializedExperimentFlags = c.serializedExperimentFlags.split(sabr + '=true').join(sabr + '=false');
        }
      }
      var flags = plain(d) && d.EXPERIMENT_FLAGS;
      if (plain(flags) && flags[sabr] === true) flags[sabr] = false;
    } catch (e) {}
  }
  // The page's `var ytcfg = {d, get, set}` goes through this setter;
  // its set() is wrapped so each value set is looked at once set.
  try {
    if (!apply(owns, window, ['ytcfg'])) {
      var cfg;
      define(window, 'ytcfg', {
        get: function () { return cfg; },
        set: function (value) {
          cfg = value;
          try {
            if (plain(value) && typeof value.set === 'function' && typeof value.d === 'function') {
              var set = value.set, d = value.d;
              value.set = ({ set() {
                var result = apply(set, this, arguments);
                try { quiet(apply(d, value, [])); } catch (e) {}
                return result;
              } }).set;
            }
          } catch (e) {}
        },
        enumerable: true, configurable: true
      });
    }
  } catch (e) {}
  // The first page's data is a script's `var ytInitial… = {…}`: a
  // setter already there is what that assignment goes through.
  // Stripped once inside prune() so later(id) and stripped[id] always
  // record it even if ytInitialPlayerResponse arrives after
  // DOMContentLoaded (#2028).
  var cutFirst = false;
  ['ytInitialPlayerResponse', 'ytInitialData'].forEach(function (name) {
    try {
      if (apply(owns, window, [name])) return;
      var held;
      define(window, name, {
        get: function () { return held; },
        set: function (value) {
          if (name === 'ytInitialPlayerResponse') {
            try { if (one(value)) cutFirst = true; } catch (e) {}
            held = value;
          } else {
            held = prune(value);
          }
        },
        enumerable: true, configurable: true
      });
    } catch (e) {}
  });
  // A watch page's video, held at 0:00 for its missing pre-roll,
  // started again by the player itself: once per video, and not
  // again for a minute (when, and which video, it last was).
  var kicked = Object.create(null), watching = Object.create(null);
  var stripped = Object.create(null), strippedOrder = [];
  function rememberStripped(id) {
    if (!stripped[id]) {
      strippedOrder.push(id);
      if (strippedOrder.length > 64) {
        var oldest = strippedOrder.shift();
        if (oldest) delete stripped[oldest];
      }
    }
    stripped[id] = Date.now();
  }
  function kickedLately(id) { return kicked[id] && Date.now() - kicked[id] < 60000; }
  function seconds(t) {
    if (!t) return 0;
    if (/^\d+$/.test(t)) return +t;
    var m = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?$/.exec(t);
    return m ? (+(m[1] || 0)) * 3600 + (+(m[2] || 0)) * 60 + (+(m[3] || 0)) : 0;
  }
  function videoPlaying(video) {
    return !!(video && !video.paused && video.readyState >= 2 && video.currentTime > 0
              && (video.videoWidth === undefined || video.videoWidth > 0));
  }
  function currentWatchId() {
    try {
      if (location.pathname !== '/watch') return null;
      return new URLSearchParams(location.search).get('v');
    } catch (e) { return null; }
  }
  try {
    document.addEventListener('DOMContentLoaded', function () {
      try {
        if (location.pathname !== '/watch' || location.hostname.indexOf('music.') === 0) return;
        var query = new URLSearchParams(location.search), id = query.get('v');
        if (!id || query.get('list')) return;
        if (!cutFirst && !stripped[id]) return;
        var at = seconds(query.get('t') || query.get('start')), href = location.href;
        var until = Date.now() + 10000, retried = false, kickAt = 0;
        (function look() {
          if (location.href !== href || Date.now() > until) return;
          var player = document.getElementById('movie_player');
          if (player && typeof player.loadVideoById === 'function') {
            var video = player.querySelector('video');
            if (videoPlaying(video)) return;
            var data = typeof player.getVideoData === 'function' ? player.getVideoData() : null;
            // Wait until the player has bound this video (when it reports one)
            // so Polymer's own initial setup doesn't immediately overwrite the kick (#2028).
            if (data && data.video_id && data.video_id !== id) { setTimeout(look, 100); return; }
            if (!kickAt) {
              if (kickedLately(id)) return;
              kicked[id] = Date.now();
              kickAt = Date.now();
              try { player.loadVideoById(id, at); } catch (e) {}
              setTimeout(look, 100);
              return;
            }
            // If the initial full-load kick was swallowed while the player
            // was still booting and the video is still black 2.5s later, retry once.
            // Paused by the person meanwhile: theirs, never restarted.
            // A video held black stays paused === false (#2051 review).
            if (video && video.paused && video.currentTime > 0) return;
            if (!retried && Date.now() - kickAt >= 2500) {
              retried = true;
              kicked[id] = Date.now();
              try { player.loadVideoById(id, at); } catch (e) {}
              return;
            }
            if (retried) return;
          }
          setTimeout(look, 100);
        })();
      } catch (e) {}
    }, { once: true });
  } catch (e) {}
  // On in-page navigation to a watch page whose player response was
  // prefetched and stripped earlier (e.g. >15s ago on Home or Related),
  // re-arm later(id) immediately (#2028).
  function checkNav() {
    try {
      var id = currentWatchId();
      if (id && stripped[id]) later(id);
    } catch (e) {}
  }
  try { document.addEventListener('yt-navigate-finish', checkNav); } catch (e) {}
  try { window.addEventListener('popstate', checkNav); } catch (e) {}
  // The videos opened inside the page after the first: a video
  // clicked in the results, beside a video or on the home page. The
  // player asks /youtubei/v1/player for it, and its pre-roll taken
  // out of that answer, the stream still holds the video for the
  // ad's length, 5 seconds to well past 20, black with a spinner
  // (idea 1487). Once the page is that video's watch page and the
  // player has it, a video still not playing is started again the
  // same way. Within 15 seconds of the answer, and a video started
  // again isn't for a minute: the player's own second answer for it
  // is left alone.
  function later(id) {
    if (kickedLately(id) || watching[id]) return;
    // Shorts and the next video fetched ahead never get a watch page.
    if (location.pathname.indexOf('/shorts') === 0) return;
    // Never drop the video the user actually navigated to because
    // prefetched thumbnails filled the watch cap: evict the oldest
    // non-current entry instead (#2028).
    var keys = Object.keys(watching);
    if (keys.length >= 3) {
      var active = currentWatchId(), drop = null;
      for (var i = 0; i < keys.length; i++) {
        if (keys[i] !== active) { drop = keys[i]; break; }
      }
      if (!drop) return;
      delete watching[drop];
    }
    var token = {};
    watching[id] = token;
    var until = Date.now() + 15000, since = 0, playingSince = 0;
    (function look() {
      try {
        if (watching[id] !== token) return;
        if (kickedLately(id) || Date.now() > until) { delete watching[id]; return; }
        var query = new URLSearchParams(location.search);
        var player = document.getElementById('movie_player');
        var data = player && typeof player.getVideoData === 'function' ? player.getVideoData() : null;
        if (location.pathname === '/watch' && query.get('v') === id && data && data.video_id === id
            && typeof player.loadVideoById === 'function') {
          if (query.get('list') || location.hostname.indexOf('music.') === 0) { delete watching[id]; return; }
          var video = player.querySelector('video');
          // Playing this video: require sustained playback (~300ms) so a
          // reused <video> transiently holding the previous video's
          // currentTime/readyState on a related click never aborts the watch (#2028).
          if (videoPlaying(video)) {
            if (!playingSince) playingSince = Date.now();
            if (Date.now() - playingSince >= 300) { delete watching[id]; return; }
            setTimeout(look, 100);
            return;
          }
          // Played, then paused by the person: nothing held, and
          // never started again from under them (#2051 review).
          // Only on the way out of playing: reset every look, since
          // would never reach its second.
          if (playingSince) {
            if (video && video.paused) { delete watching[id]; return; }
            playingSince = 0;
            since = 0;
          }
          // A video starts within a second of the player having it;
          // one held stays black for 5 or more. Only one still not
          // playing a second after the player has it is started again, at
          // the page's own t if it has one, else where YouTube
          // would start it.
          if (!since) since = Date.now();
          if (Date.now() - since >= 1000) {
            delete watching[id];
            kicked[id] = Date.now();
            var t = query.get('t') || query.get('start');
            if (t) player.loadVideoById(id, seconds(t)); else player.loadVideoById({ videoId: id });
            return;
          }
        }
      } catch (e) {}
      setTimeout(look, 100);
    })();
  }
})();
