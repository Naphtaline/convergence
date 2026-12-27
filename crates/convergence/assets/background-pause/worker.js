// Convergence says, through its native messaging host, when the app goes to
// the background and when it is back. In the background, every tab is muted
// and its media paused (media.js); then both are undone.
//
// A page can't tell by itself: Chromium doesn't count a full-screen window
// as hidden when it is minimized or covered.

const HOST = "io.github.naphtaline.convergence";

let port = null;
// One change at a time: "background" and "back" may follow each other closely.
let queue = Promise.resolve();

function connect() {
  if (port) return;
  port = chrome.runtime.connectNative(HOST); // also keeps this worker loaded
  port.onMessage.addListener((message) => {
    queue = queue.then(() => apply(message.background === true)).catch(() => {});
  });
  port.onDisconnect.addListener(() => {
    void chrome.runtime.lastError; // no host: nothing to follow
    port = null;
  });
}
connect();

// From bridge.js, in a page being loaded: is the app in the background?
chrome.runtime.onMessage.addListener((message, sender) => {
  connect();
  queue = queue
    .then(async () => {
      const { muted } = await chrome.storage.session.get("muted");
      if (muted && sender.tab) await quiet(sender.tab.id, muted);
    })
    .catch(() => {});
});

/**
 * Mute the tab, unless it is already (it is left so afterwards), and pause
 * its media. `muted`: the tabs muted here, kept in the session storage since
 * this worker may be unloaded meanwhile.
 */
async function quiet(id, muted) {
  const tab = await chrome.tabs.get(id);
  if (!tab.mutedInfo.muted) {
    muted.push(id);
    await chrome.storage.session.set({ muted });
    await chrome.tabs.update(id, { muted: true });
  }
  chrome.tabs.sendMessage(id, { pause: true }).catch(() => {});
}

async function apply(background) {
  const { muted } = await chrome.storage.session.get("muted");
  if (background === Boolean(muted)) return;
  const tabs = await chrome.tabs.query({});
  if (background) {
    const now = [];
    await chrome.storage.session.set({ muted: now });
    for (const { id } of tabs) await quiet(id, now).catch(() => {});
    return;
  }
  await chrome.storage.session.remove("muted");
  for (const { id } of tabs) {
    if (muted.includes(id)) await chrome.tabs.update(id, { muted: false }).catch(() => {});
    chrome.tabs.sendMessage(id, { pause: false }).catch(() => {});
  }
}
