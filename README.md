# VodChatCombine

A Firefox extension for watching stream VODs with the **Twitch and YouTube chats combined**, in sync,
on either site.

- **One chat.** Messages from both sites appear in the order they were sent, marked T or Y. There is
  nothing to sync by hand.
- **Switch the video in place.** The Twitch and YouTube buttons swap the picture at the same moment
  of the stream, without reloading the page or the chat.
- **No more muted parts.** When Twitch has silenced part of a VOD, the video moves to YouTube and
  comes back afterwards. You can make it ask first, or turn it off.
- **Finds the other VOD itself**, including streams split over several Twitch VODs. If it cannot, paste
  a link in Settings; it then remembers the streamer's other channel.

Open any past stream on Twitch or YouTube and the combined chat replaces the site's own. The toolbar
button shows or hides it.

## Build

You need Rust. On Gentoo, `dev-lang/rust` works as it is; `wasm-ld` must be available (part of LLVM's lld).

    ./build.sh

The result is in `dist/extension`, and zipped as `dist/vodchatcombine.zip`.

## Install

**To keep it:** download the `.xpi` file from the
[latest release](https://github.com/martopad/VodChatCombine/releases/latest) in Firefox and accept the
prompt. If Firefox only saves the file, drag it onto a Firefox window. Updates install themselves.

**To try your own build:** open `about:debugging#/runtime/this-firefox`, choose *Load Temporary Add-on*,
and pick `dist/extension/manifest.json`. Firefox forgets it when it closes.

If a switched-in video does not start, allow autoplay with sound for twitch.tv and youtube.com in
Firefox's site permissions.

## Good to know

- Both sites' chat archives are undocumented. Either site can break this at any time.
- Some YouTube VODs have no chat replay. You then get Twitch chat only, and sync is approximate. Fine-tune
  it in Settings.
- The switched-in player is not signed in, so expect adverts there even with YouTube Premium or Turbo.
- Requests go only to Twitch and YouTube, without your cookies. Turning on 7TV, BetterTTV and FFZ emotes
  (off by default) also contacts those three services.

## Release

Normal Firefox only keeps add-ons that Mozilla has signed. Pushing a version tag makes GitHub test and
build the extension, have Mozilla sign it (unlisted, so it does not appear in the add-on store), and
publish it as a release that installed copies update to.

Once: make a key at <https://addons.mozilla.org/developers/addon/api/key/> and save its two halves as the
repository secrets `AMO_JWT_ISSUER` and `AMO_JWT_SECRET`.

Each time: raise `version` in `extension/manifest.json`, commit and push, then tag that commit:

    git tag v0.1.0 && git push origin v0.1.0

Mozilla accepts each version number only once.

## Code

| Where | What |
|-------|------|
| `crates/core` | Timelines, parsing, chat loading, switching. No browser code: `cargo test` covers it. |
| `crates/panel` | The chat panel, compiled to WebAssembly. |
| `extension/player.js` | Everything that depends on how the two sites' pages are built. |
| `extension/background.js` | Carries messages, and lets the panel talk to YouTube. |

[DESIGN.md](DESIGN.md) explains how syncing works, which requests are made, and why it is built this way.
