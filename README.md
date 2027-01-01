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

**To try it:** open `about:debugging#/runtime/this-firefox`, choose *Load Temporary Add-on*,
and pick `dist/extension/manifest.json`. Firefox forgets it when it closes.

**To keep it:** Firefox only keeps add-ons that Mozilla has signed. There is no public signed download yet;
see [Signing](#signing) to sign your own.

If a switched-in video does not start, allow autoplay with sound for twitch.tv and youtube.com in
Firefox's site permissions.

## Good to know

- Both sites' chat archives are undocumented. Either site can break this at any time.
- Some YouTube VODs have no chat replay. You then get Twitch chat only, and sync is approximate. Fine-tune
  it in Settings.
- If the streamer's connection failed during the stream, sync can be a few seconds off around that time. The
  panel then says so.
- The switched-in player is not signed in, so expect adverts there even with YouTube Premium or Turbo.
- Requests go only to Twitch and YouTube, without your cookies. Turning on 7TV, BetterTTV and FFZ emotes
  (off by default) also contacts those three services.

## Signing

Pushing a version tag makes GitHub test and build the extension and send it to Mozilla for signing. It is
submitted as unlisted, so it does not appear in the add-on store, and nothing is published here.

Once: make a key at <https://addons.mozilla.org/developers/addon/api/key/> and save its two halves as the
repository secrets `AMO_JWT_ISSUER` and `AMO_JWT_SECRET`. In a fork, also change the add-on `id` and
`update_url` in `extension/manifest.json`.

Each time:

1. Raise `version` in `extension/manifest.json`, commit and push. Mozilla accepts each number only once.
2. Tag that commit: `git tag v0.1.0 && git push origin v0.1.0`
3. When Mozilla has approved it, download the `.xpi` from <https://addons.mozilla.org/developers/addons>
   and open it in Firefox.

`update_url` points at this repository's releases, which do not exist yet, so new versions are installed by
hand. It is there so that installed copies can update themselves if releases are published later.

## Code

| Where | What |
|-------|------|
| `crates/core` | Everything that needs no browser: reading the sites' answers, finding the other VOD, loading chat, switching. |
| `crates/panel` | The chat panel, compiled to WebAssembly. |
| `extension/player.js` | Everything that depends on how the two sites' pages are built. |
| `extension/background.js` | Carries messages, and lets the panel talk to YouTube. |

[DESIGN.md](DESIGN.md) explains how syncing works, which requests are made, and why it is built this way.

## Development

    ./check.sh

runs every check: formatting, linting, all tests, and a look at the libraries' licences and known
problems. GitHub runs the same script on every push. It skips what you have no tools for: the panel's
tests need Firefox and [geckodriver](https://github.com/mozilla/geckodriver/releases), the library check
needs [cargo-deny](https://github.com/EmbarkStudios/cargo-deny).

| Tests | What they check |
|-------|-----------------|
| `crates/core/src` | Each part by itself. Chat loading and switching also face random chats and random users. |
| `crates/core/tests` | The whole sync, from a link to matching positions, on recordings of four real streams. |
| `crates/panel/src/tests.rs` | The whole panel in a real Firefox. Only the two sites, the two players and Firefox's extension functions are stand-ins. |

- **Has a site changed?** `./sites.sh` tries the sync on the real sites, without a browser, for the latest
  VODs of five streamers. GitHub does this once a week, and sends an email if it fails for nearly all of them.
- **What about this VOD?** `cargo run -p vcc-core --example live -- <link to a VOD> <position in seconds>`
  tries the sync for a single one. Add a file name to save the answers as a new recording, with names, messages
  and ids replaced.
- **Would the tests notice a bug?** `cargo mutants` (from [cargo-mutants](https://mutants.rs)) plants about
  900 small bugs in the core, one at a time, and lists those that no test notices. It takes a few minutes.
  GitHub does it for changed lines only.
- **New versions:** once a month, GitHub opens one pull request that updates the libraries, the compiler and
  GitHub's actions, and runs the checks on it. The versions of cargo-deny, cargo-mutants and web-ext in the
  workflows have to be raised by hand.
- **A longer random search:** `PROPTEST_CASES=100000 cargo test --release -p vcc-core`

## Licence

[MIT](LICENSE). The extension also contains libraries by other people. Their licences are in its `NOTICES.txt`,
which the build puts together.
