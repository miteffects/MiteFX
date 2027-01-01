#!/bin/bash
# Retakes the website's screenshots (site/img) from the plugins as they are now: each one is the
# real editor with real audio through the real engine (plugins/*/examples/snapshot.rs).
#
#     site/shots.sh                       # all of them
#     ONLY="mite-eq mite-comp" site/shots.sh
#
# The captions are in site/shots.json, in the same order. Needs a GPU and Python with Pillow.
set -eu
cd "$(dirname "$0")/.."
shots() { cat <<'LIST'
mite-eq
mite-eq-1 SNAPSHOT_TRANSIENT=1
mite-eq-2 SNAPSHOT_LP=2
mite-eq-3 SNAPSHOT_SIDECHAIN=1 SNAPSHOT_PEER=1 SNAPSHOT_FOCUS=1
mite-comp
mite-comp-1 SNAPSHOT_VARIANT=stages
mite-comp-2 SNAPSHOT_VARIANT=character
mite-comp-3 SNAPSHOT_VARIANT=sidechain
mite-limit
mite-limit-1 SNAPSHOT_VARIANT=hot
mite-limit-2 SNAPSHOT_VARIANT=preview
mite-limit-3 SNAPSHOT_VARIANT=clip
mite-multiband
mite-multiband-1 SNAPSHOT_VARIANT=six
mite-multiband-2 SNAPSHOT_VARIANT=solo
mite-multiband-3 SNAPSHOT_VARIANT=eq
mite-shape
mite-shape-1 SNAPSHOT_VARIANT=multiband
mite-shape-2 SNAPSHOT_VARIANT=detector
mite-shape-3 SNAPSHOT_VARIANT=split
mite-sat
mite-sat-1 SNAPSHOT_VARIANT=bands
mite-sat-2 SNAPSHOT_VARIANT=tape
mite-sat-3 SNAPSHOT_VARIANT=oversampling
mite-tape
mite-tape-1 SNAPSHOT_VARIANT=hot
mite-tape-2 SNAPSHOT_VARIANT=worn
mite-tape-3 SNAPSHOT_VARIANT=print
mite-gate
mite-gate-1 SNAPSHOT_VARIANT=midi
mite-gate-2 SNAPSHOT_VARIANT=eq
mite-gate-3 SNAPSHOT_VARIANT=expander
mite-deess
mite-deess-1 SNAPSHOT_VARIANT=spectral
mite-deess-2 SNAPSHOT_VARIANT=wide
mite-deess-3 SNAPSHOT_VARIANT=band
mite-denoise
mite-denoise-1 SNAPSHOT_VARIANT=learned
mite-denoise-2 SNAPSHOT_VARIANT=learning
mite-denoise-3 SNAPSHOT_VARIANT=listen
mite-verb
mite-verb-1 SNAPSHOT_VARIANT=hall SNAPSHOT_CLICK=110,76
mite-verb-2 SNAPSHOT_VARIANT=bands SNAPSHOT_CLICK=110,76
mite-verb-3 SNAPSHOT_VARIANT=freeze
mite-delay
mite-delay-1 SNAPSHOT_VARIANT=taps
mite-delay-2 SNAPSHOT_VARIANT=tape
mite-delay-3 SNAPSHOT_VARIANT=duck
mite-mod
mite-mod-1 SNAPSHOT_VARIANT=rotary
mite-mod-2 SNAPSHOT_VARIANT=phaser
mite-mod-3 SNAPSHOT_VARIANT=flanger
mite-double
mite-double-1 SNAPSHOT_VARIANT=quad
mite-double-2 THEME=light
mite-pitch
mite-pitch-1 SNAPSHOT_ARA=1
mite-pitch-2 THEME=light
mite-pitch-3 SNAPSHOT_LEVEL=70
mite-kit
mite-kit-1 MITE_KIT_SNAP_CLICK=258,24
mite-kit-2 MITE_KIT_SNAP_FRESH=1
mite-tuner
mite-tuner-1 SNAPSHOT_HZ=109.99
mite-tuner-2 SNAPSHOT_HZ=82
mite-tuner-3 THEME=light
mite-analyzer
mite-analyzer-1 SNAPSHOT_VARIANT=ms
mite-analyzer-2 SNAPSHOT_VARIANT=phase
mite-analyzer-3 SNAPSHOT_VARIANT=menu
mite-gain
mite-gain-1 THEME=light
mite-gain-2 THEME=hc
mite-gain-3 THEME=cb
LIST
}
slugs="${ONLY:-$(shots | awk '{print $1}' | grep -v -- '-[0-9]$')}"
export TMP_SHOTS="$(mktemp -d)"
trap 'rm -rf "$TMP_SHOTS"' EXIT
# Every example is called `snapshot`: each is copied to a name of its own as it is built.
for s in $slugs; do
  nice -n 19 cargo build -q --profile fasttest -p "${s//-/_}" --example snapshot -j "${JOBS:-4}"
  cp target/fasttest/examples/snapshot "$TMP_SHOTS/$s"
done
shoot() {
  name="$1"; shift; slug="${name%-[0-9]}"; theme=dark
  for v in "$@"; do case $v in THEME=*) theme="${v#THEME=}" ;; *) export "${v?}" ;; esac; done
  (cd "plugins/$slug" && nice -n 19 timeout 120 "$TMP_SHOTS/$slug" "$TMP_SHOTS/$name.png" 1 "$theme" > /dev/null) || { echo "failed: $name"; exit 1; }
  python3 -c 'import sys; from PIL import Image; Image.open(sys.argv[1]).convert("RGB").save(sys.argv[2], quality=88, method=6)' "$TMP_SHOTS/$name.png" "site/img/$name.webp"
}
export -f shoot
shots | grep -E "^($(echo $slugs | tr ' ' '|'))(-[0-9])?( |\$)" | xargs -P 3 -d '\n' -I{} bash -c 'shoot {}'
