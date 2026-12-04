// Convergence — YouTube TV ad filter.
//
// Runs in the page itself (MAIN world) before YouTube's scripts, and cleans
// every JSON document the app reads: the player response loses its ad
// schedule (adPlacements, playerAds, adSlots…), so no ad is ever requested,
// and ad tiles (masthead, ad slots) are dropped from the home screen.
// Same principle as uBlock Origin's json-prune scriptlet. Loaded by
// Convergence on web app tiles that open youtube.com (see adfilter.rs).
(() => {
  'use strict';
  if (window.__convergenceAdFilter) return;
  window.__convergenceAdFilter = true;

  // Keys holding an ad schedule or ad data: deleted wherever they appear.
  const AD_KEYS = ['adPlacements', 'adSlots', 'playerAds', 'adBreakHeartbeatParams', 'adBreakParams'];
  // Renderers that are ads by themselves: list items wrapping one are dropped.
  const AD_RENDERERS = ['adSlotRenderer', 'adsControlFlowOpportunityReceivedCommand', 'tvMastheadRenderer', 'promotedSparklesWebRenderer', 'promotedVideoRenderer'];

  let pruned = 0;
  let reportTimer = 0;
  const removed = () => {
    pruned++;
    // Visible in Chromium's log (--enable-logging=stderr).
    if (!reportTimer) {
      reportTimer = setTimeout(() => {
        reportTimer = 0;
        console.info('[convergence] YouTube ad filter: ' + pruned + ' ad entries removed');
      }, 2000);
    }
  };

  const isAdItem = (v) =>
    v !== null && typeof v === 'object' && AD_RENDERERS.some((k) => k in v);

  // Walks a parsed document in place. Iterative, so deep documents can't
  // overflow the stack; plain data only (JSON never holds cycles).
  function prune(root) {
    if (root === null || typeof root !== 'object') return root;
    const stack = [root];
    while (stack.length) {
      const o = stack.pop();
      if (Array.isArray(o)) {
        for (let i = o.length - 1; i >= 0; i--) {
          if (isAdItem(o[i])) {
            o.splice(i, 1);
            removed();
          } else if (o[i] !== null && typeof o[i] === 'object') {
            stack.push(o[i]);
          }
        }
      } else {
        for (const k of AD_KEYS) {
          if (k in o) {
            delete o[k];
            removed();
          }
        }
        for (const k in o) {
          const v = o[k];
          if (v !== null && typeof v === 'object') stack.push(v);
        }
      }
    }
    return root;
  }

  // Cheap test before walking: only documents mentioning an ad are touched.
  const AD_TEXT = /"(?:adPlacements|adSlots|playerAds|adBreakHeartbeatParams|adBreakParams|adSlotRenderer|adsControlFlowOpportunityReceivedCommand|tvMastheadRenderer|promotedSparklesWebRenderer|promotedVideoRenderer)"/;

  // 1. JSON.parse: XHR / fetch responses read as text.
  const parse = JSON.parse;
  JSON.parse = function (text, reviver) {
    const v = parse.call(this, text, reviver);
    try {
      if (typeof text === 'string' && AD_TEXT.test(text)) prune(v);
    } catch (_) {}
    return v;
  };

  // 2. fetch(): Response.json() skips JSON.parse.
  const json = Response.prototype.json;
  Response.prototype.json = function () {
    return json.call(this).then((v) => {
      try { prune(v); } catch (_) {}
      return v;
    });
  };

  // 3. XHR with responseType = "json".
  const desc = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, 'response');
  if (desc && desc.get) {
    const seen = new WeakSet();
    Object.defineProperty(XMLHttpRequest.prototype, 'response', {
      ...desc,
      get() {
        const v = desc.get.call(this);
        if (this.responseType === 'json' && v && typeof v === 'object' && !seen.has(v)) {
          seen.add(v);
          try { prune(v); } catch (_) {}
        }
        return v;
      },
    });
  }

  // 4. Data embedded in the page (ytInitialPlayerResponse, ytInitialData).
  for (const name of ['ytInitialPlayerResponse', 'ytInitialData']) {
    let value = window[name];
    if (value) prune(value);
    try {
      Object.defineProperty(window, name, {
        configurable: true,
        get: () => value,
        set: (v) => { value = prune(v); },
      });
    } catch (_) {}
  }

})();
