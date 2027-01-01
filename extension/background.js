"use strict";
// Carries messages between the panel and the players. Firefox stops this script when idle and
// restarts it on demand, so it keeps nothing in memory.

// YouTube refuses requests whose Origin is an extension. Applies to our own requests only.
const ruleReady = browser.declarativeNetRequest.updateSessionRules({
  removeRuleIds: [1],
  addRules: [{
    id: 1,
    action: {
      type: "modifyHeaders",
      requestHeaders: [{ header: "origin", operation: "set", value: "https://www.youtube.com" }],
    },
    condition: {
      urlFilter: "||www.youtube.com/youtubei/v1/",
      resourceTypes: ["xmlhttprequest"],
      initiatorDomains: [location.hostname],
    },
  }],
});

const PARTNER = /^https:\/\/(www\.youtube\.com\/embed\/|player\.twitch\.tv\/).*[?&]vcc=1/;

async function partnerFrame(tabId) {
  const frames = await browser.webNavigation.getAllFrames({ tabId });
  return frames?.find((f) => f.parentFrameId === 0 && PARTNER.test(f.url))?.frameId;
}

const ask = (tabId, frameId, msg) => browser.tabs.sendMessage(tabId, msg, { frameId }).catch(() => null);

async function poll(tabId) {
  const reply = await ask(tabId, 0, { cmd: "state" });
  const frame = reply?.mounted ? await partnerFrame(tabId) : undefined;
  const partner = frame === undefined ? null : await ask(tabId, frame, { cmd: "state" });
  return { ...reply, partner: partner?.player ?? null };
}

async function run(tabId, cmds) {
  let frame;
  for (const c of cmds) {
    if (c.cmd === "open") {
      if (/^https:\/\/www\.(twitch\.tv|youtube\.com)\//.test(c.url)) await browser.tabs.update(tabId, { url: c.url });
    } else if (c.side === "partner") {
      frame ??= await partnerFrame(tabId);
      if (frame !== undefined) await ask(tabId, frame, c);
    } else {
      await ask(tabId, 0, c);
    }
  }
  return true;
}

browser.runtime.onMessage.addListener((m, sender) => {
  // Only our own panel may give orders, and only in its own tab.
  if (!sender.tab || !sender.url?.startsWith(browser.runtime.getURL("panel.html"))) return;
  if (m.op === "hello") return ruleReady.then(() => true);
  if (m.op === "poll") return poll(sender.tab.id);
  if (m.op === "run") return run(sender.tab.id, m.cmds);
});

browser.action.onClicked.addListener((tab) => ask(tab.id, 0, { cmd: "toggle" }));
