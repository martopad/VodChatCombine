"use strict";
// Runs in the VOD page, where it also places the panel and the other site's player, and inside
// that embedded player. Everything that depends on how the two sites are built is in this file.
(() => {
  const TOP = window === window.top;
  const TWITCH = location.hostname.endsWith("twitch.tv");
  const EMBED = !TOP && new URLSearchParams(location.search).get("vcc") === "1";
  if (!TOP && !EMBED) return;

  // ---- the player in this frame ------------------------------------------------------------

  const AD = TWITCH
    ? '[data-a-target="video-ad-label"], [data-a-target="video-ad-countdown"]'
    : "#movie_player.ad-showing";

  // YouTube's own player object. Only reachable through Firefox's wrappedJSObject.
  const yt = () => {
    const p = TWITCH ? null : document.getElementById("movie_player")?.wrappedJSObject;
    return p?.getCurrentTime ? p : null;
  };
  const video = () => {
    const all = [...document.querySelectorAll("video")];
    return all.find((v) => v.duration > 60) ?? all[0];
  };

  function vodId() {
    if (TWITCH) {
      if (EMBED) return new URLSearchParams(location.search).get("video")?.replace(/^v/, "") ?? null;
      return location.pathname.match(/^\/(?:videos|[^/]+\/(?:v|video|videos))\/(\d+)/)?.[1] ?? null;
    }
    if (EMBED) return location.pathname.split("/")[2] ?? null;
    return location.pathname === "/watch" ? new URLSearchParams(location.search).get("v") : null;
  }

  function playerState() {
    const id = vodId(), v = video(), p = yt();
    if (!id || !v) return null;
    if (!TWITCH && (!p || p.getVideoData?.()?.video_id !== id)) return null; // still changing videos
    const ad = !!document.querySelector(AD);
    const t = p && !ad ? p.getCurrentTime() : v.currentTime;
    return {
      site: TWITCH ? "twitch" : "youtube",
      id,
      t: Number.isFinite(t) ? t : 0,
      paused: v.paused,
      ready: v.readyState >= 3 && !v.seeking,
      ad,
      vol: p ? p.getVolume() / 100 : v.volume,
      muted: p ? p.isMuted() : v.muted,
    };
  }

  const play = (v, p) => {
    p?.playVideo();
    v.play().catch(() => {}); // the panel notices if it did not start, and repeats
  };
  const actions = {
    play,
    pause: (v, p) => (p ? p.pauseVideo() : v.pause()),
    seek: (v, p, c) => (p ? p.seekTo(c.t, true) : (v.currentTime = c.t)),
    audio: (v, p, c) => {
      if (p) {
        p.setVolume(Math.round(c.vol * 100));
        c.muted ? p.mute() : p.unMute();
      } else {
        v.volume = c.vol;
        v.muted = c.muted;
      }
    },
  };

  // ---- placing the panel and the other player (page only) ----------------------------------

  let current = null; // the VOD this page is showing
  let panel = null, partner = null, placeholder = null;
  let hidden = false, partnerShown = false;

  const $ = (s) => document.querySelector(s);

  function frame(src, allow) {
    const f = document.createElement("iframe");
    f.src = src;
    if (allow) f.allow = allow;
    return f;
  }

  // YouTube moves its own elements around when the layout changes, which would reload a frame
  // inside them. So on YouTube our frames sit directly in <body> and follow an element instead.
  function follow(el, target, visible, z) {
    const r = visible ? target?.getBoundingClientRect() : null;
    const on = !!r && r.width > 50 && r.height > 50;
    el.style.cssText = `position:absolute;border:0;${on
      ? `left:${r.left + scrollX}px;top:${r.top + scrollY}px;width:${r.width}px;height:${r.height}px;z-index:${z}`
      : "left:0;top:0;width:640px;height:360px;opacity:0;pointer-events:none;z-index:-1"}`;
  }

  function chatSpot() {
    const native = $("ytd-live-chat-frame#chat");
    const r = native?.getBoundingClientRect();
    if (r && r.height > 250 && r.width > 200) {
      placeholder?.remove();
      return native;
    }
    const column = $("#secondary-inner");
    if (!column) return null;
    placeholder ??= document.createElement("div");
    placeholder.style.cssText = "height:min(720px,calc(100vh - 140px));margin-bottom:16px";
    if (placeholder.parentElement !== column) column.prepend(placeholder);
    return placeholder;
  }

  function layout() {
    if (!panel) return;
    if (TWITCH) {
      panel.style.cssText = `position:absolute;inset:0;width:100%;height:100%;border:0;z-index:10;${hidden ? "display:none" : ""}`;
      if (partner) {
        partner.style.cssText = `position:absolute;inset:0;width:100%;height:100%;border:0;${partnerShown
          ? "z-index:1000;background:#000" : "z-index:-1;opacity:0;pointer-events:none"}`;
      }
      const spot = $(".video-chat");
      if (spot && panel.parentElement !== spot) {
        spot.style.position = "relative";
        spot.append(panel);
      }
      return;
    }
    if (hidden) placeholder?.remove();
    follow(panel, hidden ? null : chatSpot(), !hidden, 2000);
    if (partner) follow(partner, $("#movie_player"), partnerShown, 2001);
  }

  // YouTube has plenty of videos that were never streams; leave those pages alone.
  function isPastStream() {
    if (TWITCH) return !!$(".video-chat");
    const r = yt()?.getPlayerResponse?.();
    const live = r?.microformat?.playerMicroformatRenderer?.liveBroadcastDetails;
    return r?.videoDetails?.videoId === current && !!live?.endTimestamp && !!$("#secondary-inner");
  }

  function teardown() {
    for (const el of [panel, partner, placeholder]) el?.remove();
    panel = partner = placeholder = null;
    partnerShown = false;
  }

  function watchPage() {
    const id = vodId();
    if (id !== current) {
      teardown();
      current = id;
    }
    if (id && !panel && isPastStream()) {
      panel = frame(browser.runtime.getURL("panel.html"));
      panel.title = "Combined chat";
      layout();
      if (!TWITCH) document.body.append(panel);
    }
    layout();
  }

  const pageActions = {
    mount(c) {
      partner?.remove();
      partnerShown = false;
      const t = Math.max(0, Math.floor(c.t));
      let src;
      if (c.site === "youtube" && /^[\w-]{11}$/.test(c.id)) {
        src = `https://www.youtube.com/embed/${c.id}?start=${t}&enablejsapi=1&playsinline=1&rel=0&vcc=1`;
      } else if (c.site === "twitch" && /^\d+$/.test(c.id)) {
        const at = `${Math.floor(t / 3600)}h${Math.floor((t % 3600) / 60)}m${t % 60}s`;
        src = `https://player.twitch.tv/?video=${c.id}&parent=www.youtube.com&time=${at}&autoplay=false&muted=true&vcc=1`;
      } else {
        return;
      }
      partner = frame(src, "autoplay; encrypted-media; fullscreen; picture-in-picture");
      partner.referrerPolicy = "strict-origin-when-cross-origin"; // YouTube embeds insist on a referrer
      partner.allowFullscreen = true;
      partner.dataset.id = c.id;
      layout();
      (TWITCH ? $(".video-player__container") : document.body)?.append(partner);
    },
    show(c) {
      partnerShown = c.on;
      layout();
    },
    hide() {
      hidden = true;
      layout();
    },
    toggle() {
      hidden = !hidden;
      layout();
    },
  };

  browser.runtime.onMessage.addListener((m) => {
    if (m.cmd === "state") {
      return Promise.resolve({
        player: playerState(),
        mounted: partner?.dataset.id ?? null,
        shown: partnerShown,
        dark: document.documentElement.matches("[dark], .tw-root--theme-dark"),
      });
    }
    if (TOP && pageActions[m.cmd]) pageActions[m.cmd](m);
    else if (actions[m.cmd] && video()) actions[m.cmd](video(), yt(), m);
    return Promise.resolve(true);
  });

  if (TOP) {
    watchPage();
    setInterval(watchPage, 400);
    window.addEventListener("resize", layout);
  }
})();
