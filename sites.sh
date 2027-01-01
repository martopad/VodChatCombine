#!/bin/sh
# Has Twitch or YouTube changed something? Tries the sync on the latest VODs of some streamers, without a
# browser. GitHub does this once a week.
set -eu
cd "$(dirname "$0")"

works=0
for streamer in barbarousking emongg piratesoftware raxxanterax sips_; do
  printf '\n== %s\n' "$streamer"
  if cargo run --locked --quiet -p vcc-core --example live -- "$streamer"; then
    works=$((works + 1))
  fi
done

# A streamer may have stopped, or have no chat replay on YouTube. But hardly four of them in the same week.
printf '\nThe sync works for %s of these 5 streamers.\n' "$works"
if [ "$works" -lt 2 ]; then
  echo "Twitch or YouTube has probably changed something."
  exit 1
fi
