# Combined Twitch + YouTube VOD chat: Firefox extension design

Watch a stream VOD on Twitch or YouTube with both live chats merged beside it, and switch the
video between the two without losing your place.

Status: built, 1 January 2027, except the automatic audio match. Numbers below were measured on real VODs in Firefox 161 on this
machine unless marked as an estimate. What was *not* tested is listed in section 10.

## 1. What you see

- Open a VOD on either site. The chat column becomes one merged chat, in the order the messages
  were really sent, each marked Twitch or YouTube.
- A `Twitch | YouTube` switch swaps the picture in place, at the same moment of the stream. The
  page and the chat do not reload.
- When a Twitch VOD reaches a muted part, the video moves to YouTube by itself and comes back
  afterwards. Setting: automatic / ask / off.
- No manual syncing. The first time you watch a streamer you may be asked for their other channel;
  it is remembered.
- Chat filter (both / Twitch / YouTube) and a ±0.5 s sync nudge, saved per streamer.

## 2. How syncing works

Every chat message on both platforms carries the real clock time it was sent. The chat is sorted and
revealed by clock time only, so it does not care which video is playing. What the sync has to find out
is which clock time each place in the two videos has.

Both platforms say when a video began. That is good to a few seconds:

    Twitch   start = recordedAt     + 1.7 s
    YouTube  start = startTimestamp - 4 s

    clock time       = start + position
    YouTube position = Twitch position + (Twitch start - YouTube start)

**YouTube's chat is more exact.** Its messages also carry their position in the video, so every single
one tells when the video began, to a tenth of a second:

    YouTube  start = median(timestampUsec - videoOffsetTimeMsec) + correction

Twitch's messages have a position as well, but Twitch works it out from `recordedAt`: in 32 recordings
the two were the same 1.7 s apart at every place. So they add nothing.

The correction depends on the delay that the streamer has chosen on YouTube, which is the `latencyClass`
of the video. I measured it on 31 streams of 25 streamers, by matching the actual sound of the two VODs:

| Delay on YouTube | Streams | Correction | Still off after it, on average | At most |
|------------------|---------|------------|--------------------------------|---------|
| Normal           | 11      | -1.8 s     | 0.8 s                          | 1.8 s   |
| Low              | 14      | +1.2 s     | 0.4 s                          | 1.4 s   |
| Ultra low        | 6       | +2.1 s     | 0.6 s                          | 1.9 s   |

What is left differs from stream to stream, and nothing that the sites send explains it. In two of the
streams, the two VODs also move against each other without a trace in chat. That leaves 4.7 s at one place
in a NICKMERCS stream, and 12 s and 8 s at two places in a Towelliee stream. They are not in the table.

Chat does not need better than this. For seamless video switching there are two refinements: the nudge
buttons, and later an automatic audio match. 17 s of sound gave an unmistakable result: correlation
0.78-0.89, next-best candidate at most 0.33.

**When the streamer's connection fails,** YouTube's video can lose a piece of the stream. Everything
after it then sits earlier in the video, which is the same as a later start. Chat shows that, but not
while the connection is failing: then the stream reaches YouTube up to two minutes late, and chat is wrong
by as much. But it is wrong by a different amount every few seconds. So:

- Chat is believed where it gives the same start, to half a second, for five minutes.
- Elsewhere, the last such stretch before counts. If there is none, the start that YouTube gives does.
- What was lost does not come back. So if chat gives an earlier start later on, by 5 s or more, the stream
  was only late before that, and that stretch does not count.
- To find out, the loader also asks for the messages 5 to 10 minutes away on either side.
- Where messages contradict the start that is used, the panel says that the sync may be off.

I measured this on a CohhCarnage stream whose connection failed after 43 minutes, and again in the video
that followed. Seconds off, going by the sound, at seven places of the Twitch VOD:

|                               | 0:20 | 0:45 | 0:53  | 1:04  | 1:12  | 1:21  | 3:10  |
|-------------------------------|------|------|-------|-------|-------|-------|-------|
| Following every page of chat  | +0.4 | +0.4 | -18.9 | -19.0 | -15.0 | +14.8 | +14.8 |
| The same, but opened at 1:04  |      |      |       | -65.0 | -61.0 | -31.2 | -31.1 |
| As described above            | +0.4 | +0.4 | +0.7  | +0.6  | +4.6  | +0.5  | +0.5  |

The 4.6 s are a piece that had just been lost. Where in the trouble that happens, chat cannot show.

Chat's start also drifts, by 0.6 s over 6.4 h. Once that makes half a second, it counts as a new start.

**One stream, several VODs.** Stream restarts split a VOD. On 31 December one ThePrimeagen VOD
on YouTube covered five on Twitch. So the model is not "a pair with an offset" but a set of VODs
per platform, each placed on the clock. Gaps simply have no chat or video from that platform.

**No YouTube chat replay.** This is common: 2 of the 5 public VODs I opened had none. Use
`startTimestamp - 4 s` from the video's metadata instead. On the 31 streams above, that was 2.1 s off on
average, and 7.2 s at most.

## 3. Architecture

    Twitch VOD page (or YouTube watch page)
    +--------------------------------+---------------------------+
    | native player    <- player.js  | panel iframe              |
    |                                | (the extension's own page)|
    | partner player iframe          |                           |
    | (YouTube or Twitch embed)      | Rust/WASM: fetch both     |
    |                  <- player.js  | chats, merge, draw,       |
    | hidden until you switch        | command the players       |
    +--------------------------------+---------------------------+
         background.js: passes messages between panel and players; one header rule

| Part             | Language    | Job |
|------------------|-------------|-----|
| `crates/core`    | Rust        | Timelines, parsing, finding the other VOD, merging, fetch planning, switch logic. No browser code: how requests travel is left to the caller, so plain `cargo test` covers it. |
| `crates/panel`   | Rust → WASM | Chat list, header, settings, sending the requests, player commands. `web-sys` directly; one list and a toolbar do not need a UI framework. |
| `player.js`      | JavaScript  | Finds the player, reports position, obeys play/pause/seek/mute, inserts the two iframes. Runs in the page and in the embed. |
| `background.js`  | JavaScript  | Passes messages between the panel and the players, and registers the header rule. |

Nearly all the logic is Rust. The JavaScript stays because something has to load the WASM, and
because YouTube's player can only be driven through a Firefox JavaScript feature
(`wrappedJSObject`). It is also the part that breaks when a site changes its layout, so it should
be small and quick to fix.

The messages need the background script because Firefox gives an extension page inside a website
only a few APIs. `browser.tabs` is missing there, so the panel cannot reach the players itself. Its
own network requests do work, including the header rule.

I checked this with a small Rust panel in Twitch's chat column: it fetched both chats, worked out
the offset, and drew 83 merged messages in order. First load took 1.5 s, and the WASM is 177 KB.

**Why embed the other player in the page?**

| Option | Verdict |
|--------|---------|
| Embed the partner player in the current page | **Chosen.** Instant switching, chat never reloads, your normal player and login stay as they are. Neither site blocks it. |
| Two tabs, switch between them | Two pages and two chat panels to keep alive, and the layout jumps on every switch. Kept as the fallback when a video refuses to be embedded. |
| The extension's own page with two embeds | Needs Twitch's framing protection stripped, and loses your login in both players. |

## 4. Data sources

None of this is officially documented, and neither platform's public API offers VOD chat, so
there is no supported alternative. Everything here works without logging in. Send requests with
`credentials: "omit"` so they are never tied to your accounts.

### Twitch: `POST https://gql.twitch.tv/gql`

Header `Client-ID: kimne78kx3ncx6brgo4mv6wki5h1ko` (the Twitch website's own public ID).

    # chat
    query{video(id:"ID"){comments(contentOffsetSeconds:600){edges{node{id createdAt
      contentOffsetSeconds commenter{displayName} message{userColor userBadges{setID version}
      fragments{text emote{emoteID}}}}}}}}
    # start, length, muted parts, link to the streamer's YouTube
    query{video(id:"ID"){recordedAt lengthSeconds muteInfo{mutedSegmentConnection{nodes{offset
      duration}}} owner{login channel{socialMedias{url}}}}}
    # all recent VODs, to find the other parts of a split stream
    query{user(login:"NAME"){videos(first:60,type:ARCHIVE,sort:TIME){edges{node{id recordedAt
      lengthSeconds}}}}}

- **Page by offset only.** Asking by `cursor` fails with `failed integrity check`. The next
  request uses the last offset received. Pages overlap, so drop repeats by message `id`.
- A page holds up to 59 messages. Ten requests can go in one POST (354 messages in 0.5 s).
- For about three seconds in a row, Twitch sends the same page. In the busiest chat I sampled (10 messages
  per second), it often ended in the very second that was asked for. Then move on one second.
- Positions are whole seconds, so where one page ends in the second in which the next begins, messages may
  be missing in between. Only treat them as joined if they have a message in common, or if there is no
  second in between to ask for.
- In that chat, I also saw pages with up to 31 messages missing inside. The pages next to them had those.
- Asking for a position past the end makes Twitch answer the whole request with `service error`.
- Asked too often (about 12 such requests in two seconds), Twitch sends pages with no messages and
  `hasNextPage: false` for some 6 seconds, and no error. Otherwise even the last page of a VOD has messages
  in it; only a VOD in which nobody ever wrote looks the same. So ask again a few times before believing it.
- Muted parts come in 180 s blocks, sometimes back to back. Merge neighbours.
- In a highlight, `recordedAt` and the times of all messages are from when the highlight was made. Only the
  positions of its messages are of use.

### YouTube: `POST https://www.youtube.com/youtubei/v1/<endpoint>?prettyPrint=false`

Every body includes `"context":{"client":{"clientName":"WEB","clientVersion":"2.20261222.00.00"}}`.

| Endpoint | Send | Get |
|----------|------|-----|
| `navigation/resolve_url` | `url` of the channel | channel `browseId` |
| `browse` | `browseId`, `params: "EgdzdHJlYW1z8gYECgJ6AA=="` | past streams, 30 per page |
| `player` | `videoId` | `liveBroadcastDetails` start and end, and the `latencyClass`. Ignore `playabilityStatus`; it said UNPLAYABLE for videos that play. |
| `next` | `videoId` | the chat `continuation`, absent if there is no replay |
| `live_chat/get_live_chat_replay` | `continuation`, `currentPlayerState: {playerOffsetMs: "7200000"}` | up to about 100 messages around that position. The same continuation works for any position. |

**YouTube answers 403 to requests from an extension.** The cause is the `Origin` header. This
rule, set at startup and limited to the extension's own requests, fixes it:

```js
browser.declarativeNetRequest.updateSessionRules({ removeRuleIds: [1], addRules: [{
  id: 1,
  action: { type: "modifyHeaders", requestHeaders: [
    { header: "origin", operation: "set", value: "https://www.youtube.com" }] },
  condition: { urlFilter: "||www.youtube.com/youtubei/v1/",
               resourceTypes: ["xmlhttprequest"],
               initiatorDomains: [location.hostname] } }] });
```

### Finding the matching VOD

1. Get the other channel: from storage, else the link on the Twitch profile (8 of 10 streamers I
   checked had one), else ask once.
2. List that channel's past streams and read the start and end of the most recent ones.
3. Pick the largest overlap in clock time. This was right in 4 of 4 tests, taking 0.6-1.3 s.

Pasting a VOD link by hand always overrides this.

## 5. Core types

A `Broadcast` holds every `Vod` of one stream on both platforms. `clock(vod, position)` and
`locate(platform, clock)` convert between places and clock times, and `locate` returns nothing where a
platform has no video. See `crates/core/src/model.rs`.

Each `Vod` has a `Timeline`, which knows the clock time of every place in it, and learns from chat as
described in section 2. See `crates/core/src/timeline.rs`.

There are three kinds of time: `Clock` is a moment of the stream, `Pos` a place in one video, and `Now`
the present. Each has its own type, so the compiler refuses to compare or subtract two different ones.
A length of time is a plain number of milliseconds. See `crates/core/src/time.rs`.

## 6. Chat loop

- The panel asks both players for their position and state four times a second, and more often
  during a switch.
- Keep chat loaded from 30 s behind to 60 s ahead, per platform. Only draw the range that both
  have loaded, otherwise one platform's messages appear alone at the edges.
- Reveal messages once their clock time has passed. Keep about 200 rows on screen.
- A jump outside the loaded range cancels pending requests and reloads both sides (estimate: under 1 s).
- Freeze the clock while an ad plays. On YouTube that is `.ad-showing` on `#movie_player`.

## 7. Switching

    OnHost --(click, or muted part within 20 s)--> Preloading --(ready and due)--> OnPartner
    OnPartner --(click, or muted part over)--> OnHost
    Preloading --(no playback after 5 s)--> OnHost + link "Open on YouTube at 1:23:45"

Time until the other video is playing:

| Direction                        | From nothing | Preloaded |
|----------------------------------|--------------|-----------|
| Twitch page → YouTube            | 3.1-3.9 s    | 0.01-0.21 s (0.09 s when hidden) |
| YouTube page → Twitch            | 2.2 s        | 0.05 s |

- Preload 20 s before a muted part, and when the pointer reaches the switch button.
- Twitch lists its muted parts. In the one I checked, sound vanished at 2880 s, exactly as listed.
  Switch 2 s early for safety. Return automatically only if the switch was automatic.
- Twitch: use the `<video>` element; `currentTime` is the VOD position.
- YouTube: use `document.querySelector("#movie_player").wrappedJSObject` with `seekTo`,
  `playVideo`, `pauseVideo`, `mute`, `unMute`. For the first start in an embed also call
  `video.play()`; the player call alone did not start it within 1.8 s.
- Mount points: `.video-chat` on Twitch, `ytd-live-chat-frame#chat` on YouTube.

## 8. Cases to handle

| Case | Behaviour |
|------|-----------|
| YouTube VOD shorter than the stream (a 12 h 23 m stream kept only its first 11 h 55 m) | Sync stays right. Disable the YouTube switch past the end. |
| YouTube VOD trimmed by the streamer | YouTube removes the chat replay, and the start is unknown. Detect it when `end - start` differs from the length by over 60 s, then ask for a nudge or use the audio match. |
| The streamer's connection failed during the stream | See section 2. Around that time, the sync can be off by what the video has lost. The panel says so. |
| Members-only or subscriber-only VOD | Show the chat that is available and disable the switch. |
| Twitch VOD expired (usually 7-60 days, but one channel still had VODs from 7 months ago) | Its chat is gone too. YouTube still works alone. |
| Twitch content warning ("Start Watching") | Seen once while logged out. The embed may need one click before it plays. |
| The embedded player pauses itself just after a switch (seen on Twitch's) | Start it again for its first 3 s of playing. Adverts and loading do not count. |
| The embedded player disappears, or the page replaces it | Go back to the page's own player, as loud and as paused as the user had it. The next switch loads a fresh one. |
| A site sends something unexpected | Skip what cannot be read. If the panel does crash, it says so instead of standing still. |
| No matching VOD | Show the one chat, plus a box to paste a link. |
| Moving between videos without a page load (both sites do this) | Watch for address changes and rebuild. |

## 9. Build and install on this machine

The installed Gentoo Rust has no `wasm32` target, but it can build one from its own sources, so
nothing needs recompiling:

    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER=wasm-ld RUSTC_BOOTSTRAP=1 \
      cargo build --release -Z build-std=std,panic_abort --target wasm32-unknown-unknown

The JavaScript bindings come from `cargo install wasm-bindgen-cli`, at the same version as
`wasm-bindgen` in `Cargo.lock`. Both steps worked here, in under a minute together.

The build leans on an unstable Cargo flag. The tidy long-term fix is the `wasm` USE flag on
`dev-lang/rust`, at the cost of a full rebuild of Rust.

Manifest V3 needs `"extension_pages": "script-src 'self' 'wasm-unsafe-eval'"` for WASM to run.
Permissions: `storage`, `webNavigation`, `declarativeNetRequestWithHostAccess`, and access to
`twitch.tv` and `youtube.com` only.

- **While developing:** load it from `about:debugging`. It disappears when Firefox restarts.
- **Permanently:** this Firefox build only accepts signed add-ons. Mozilla signs private ones for
  free without listing them (`web-ext sign --channel=unlisted`, needs a Mozilla account). They
  require the Rust source as well, because WASM is compiled code.

## 10. Risks and what is not tested

- **Either site can break this without notice.** Twitch has already closed cursor paging. The parsers are
  separate (`twitch.rs`, `youtube.rs`) and tested against recordings of real answers. Recordings do not
  notice when a site changes, though. `./sites.sh` does, and GitHub runs it once a week. It covers the
  requests in section 4, but not the layout of the sites' pages, on which `player.js` depends.
- Not tested on the real sites: ads inside an embedded player, and ads on Twitch; an embedded player
  while signed in (expect YouTube Premium and Twitch Turbo not to carry over, because Firefox
  isolates logins inside embeds); fullscreen; chats faster than 10 messages per second; Firefox's
  default autoplay blocking for the YouTube embed (it passed for the Twitch embed).

## 11. Not built yet

- Automatic audio match, for frame-accurate switching and for edited YouTube VODs.
- Links in chat messages are plain text.
