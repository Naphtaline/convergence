// Pauses the page's media while the app is in the background, and plays on
// what it paused once the app is back.
//
// Runs in the page's world, before its scripts: players often use media
// elements that are never added to the document (`new Audio()`), and only
// their play() calls give them away.
(() => {
  const media = new Set(); // WeakRef of every element played so far
  const known = new WeakSet();
  const contexts = new Set(); // WeakRef of every AudioContext
  let away = false;
  let resume = new Set(); // elements to play again
  let resumeContexts = new Set();

  const { play, pause } = HTMLMediaElement.prototype;

  const remember = (element) => {
    if (!known.has(element)) {
      known.add(element);
      media.add(new WeakRef(element));
    }
  };

  const hold = (element) => {
    resume.add(element);
    pause.call(element);
  };

  HTMLMediaElement.prototype.play = function () {
    remember(this);
    const played = play.apply(this, arguments);
    // The next episode starting by itself: it waits for the app to be back.
    if (away) hold(this);
    return played;
  };
  HTMLMediaElement.prototype.pause = function () {
    resume.delete(this);
    return pause.apply(this, arguments);
  };

  // Started without play(): `autoplay`, the browser's own controls.
  document.addEventListener(
    "play",
    (event) => {
      if (!(event.target instanceof HTMLMediaElement)) return;
      remember(event.target);
      if (away) hold(event.target);
    },
    true,
  );

  for (const name of ["AudioContext", "webkitAudioContext"]) {
    const Original = window[name];
    if (!Original) continue;
    window[name] = new Proxy(Original, {
      construct(target, args, newTarget) {
        const context = Reflect.construct(target, args, newTarget);
        contexts.add(new WeakRef(context));
        if (away) suspend(context);
        return context;
      },
    });
  }

  const suspend = (context) => {
    resumeContexts.add(context);
    context.suspend().catch(() => {});
  };

  const each = (refs, f) => {
    for (const ref of refs) {
      const object = ref.deref();
      if (object) f(object);
      else refs.delete(ref);
    }
  };

  document.addEventListener("convergence-background", (event) => {
    if (event.detail === away) return;
    away = event.detail;
    if (away) {
      document.querySelectorAll("video, audio").forEach(remember);
      each(media, (element) => {
        if (!element.paused) hold(element);
      });
      each(contexts, (context) => {
        if (context.state === "running") suspend(context);
      });
    } else {
      const [elements, suspended] = [resume, resumeContexts];
      resume = new Set();
      resumeContexts = new Set();
      suspended.forEach((context) => context.resume().catch(() => {}));
      elements.forEach((element) => play.call(element).catch(() => {}));
    }
  });
})();
