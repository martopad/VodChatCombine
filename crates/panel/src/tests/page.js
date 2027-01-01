// Stands in for Firefox and the VOD page around the panel. background.js runs on top of it unchanged.
const PANEL = "moz-extension://test/panel.html";
const real = { fetch: window.fetch.bind(window), now: Date.now.bind(Date) };
const clock = () => performance.now() / 1000;
let page = null;

// A player as player.js reports it.
class Player {
  constructor(site, id, t, loads) {
    Object.assign(this, { site, id, at: t, since: clock(), ready: clock() + loads, paused: loads > 0, ad: false, vol: 0.6, muted: loads > 0 });
  }
  state() {
    const t = this.at + (this.paused ? 0 : clock() - this.since);
    return { site: this.site, id: this.id, t, paused: this.paused, ready: clock() > this.ready, ad: this.ad, vol: this.vol, muted: this.muted };
  }
  change(what) {
    Object.assign(this, { at: this.state().t, since: clock() }, what);
  }
  run(c) {
    if (c.cmd === "play" && clock() > this.ready) this.change({ paused: false });
    if (c.cmd === "pause") this.change({ paused: true });
    if (c.cmd === "seek") this.change({ at: c.t });
    if (c.cmd === "audio") this.change({ vol: c.vol, muted: c.muted });
  }
}

function toPage(m) {
  if (m.cmd === "mount") [page.partner, page.shown] = [new Player(m.site, m.id, m.t, 0.3), false];
  else if (m.cmd === "show") page.shown = m.on;
  else if (m.cmd === "hide") page.hidden = true;
  else page.host.run(m);
}

export function open(site, id, t, saved, now, background, answer) {
  const start = performance.now();
  Date.now = () => now + performance.now() - start;
  page = { host: new Player(site, id, t, 0), partner: null, shown: false, hidden: false, opened: null, cookies: false, saved: JSON.parse(saved) };
  let receive = null;
  window.browser = {
    runtime: {
      getURL: (path) => PANEL.replace("panel.html", path),
      onMessage: { addListener: (f) => (receive = f) },
      sendMessage: (m) => receive(m, { tab: { id: 1 }, url: PANEL }),
    },
    tabs: {
      async sendMessage(tab, m, { frameId }) {
        if (m.cmd === "state" && frameId === 0) return { player: page.host.state(), mounted: page.partner?.id ?? null, shown: page.shown, dark: false };
        if (m.cmd === "state") return { player: page.partner.state() };
        frameId === 0 ? toPage(m) : page.partner.run(m);
        return true;
      },
      update: async (tab, { url }) => (page.opened = url),
    },
    webNavigation: {
      async getAllFrames() {
        const embed = page.partner?.site === "youtube" ? `https://www.youtube.com/embed/${page.partner.id}?vcc=1` : "https://player.twitch.tv/?vcc=1";
        return [{ frameId: 0, parentFrameId: -1, url: "" }, ...(page.partner ? [{ frameId: 7, parentFrameId: 0, url: embed }] : [])];
      },
    },
    storage: {
      local: {
        get: async () => ({ ...page.saved }),
        set: async (items) => void Object.assign(page.saved, items),
        remove: async (key) => void delete page.saved[key],
      },
    },
    declarativeNetRequest: { updateSessionRules: async () => {} },
    action: { onClicked: { addListener() {} } },
  };
  window.fetch = async (url, init) => {
    page.cookies ||= init.credentials !== "omit";
    const [status, text] = answer(url, init.headers.get("Client-ID") ?? undefined, init.body);
    return new Response(text, { status });
  };
  new Function(background)();
}

// The panel never ends by itself, so leave it waiting for an answer that does not come.
export async function close() {
  if (!page) return;
  window.browser.runtime.sendMessage = () => new Promise(() => {});
  await new Promise((done) => setTimeout(done, 400));
  [window.fetch, Date.now, page] = [real.fetch, real.now, null];
}

export function look() {
  return JSON.stringify({ ...page, host: page.host.state(), partner: page.partner?.state() ?? null });
}

export function change(player, what) {
  page[player].change(JSON.parse(what));
}
