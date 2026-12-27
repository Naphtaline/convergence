// Between worker.js and the page (media.js, in the page's own world).
chrome.runtime.onMessage.addListener((message) => {
  if ("pause" in message) {
    document.dispatchEvent(new CustomEvent("convergence-background", { detail: message.pause }));
  }
});
// Loaded while the app is already in the background: pause this page too.
chrome.runtime.sendMessage({ loaded: true }).catch(() => {});
