#!/usr/bin/env bash
# Record the terminal demo of the README with VHS (https://github.com/charmbracelet/vhs).
#
# Usage:
#   scripts/record_demo.sh [--heki PATH] [--mp4 PATH]
#
# It runs `scripts/demo/heki-check.tape` and writes `docs/assets/heki-check.gif`, optimized with
# gifsicle. With `--mp4 PATH` (or `HEKI_DEMO_MP4=PATH`) it also writes an MP4 of the same run, for
# social posts. The MP4 must not be inside the repository.
#
# `heki` is `--heki PATH` (or `HEKI`), then `target/release/heki`, then the one on `PATH`. The
# tape builds its demo project in a new temporary directory, which this script removes.
#
# Needs `vhs` (with `ttyd` and `ffmpeg`) and `gifsicle`: `brew install vhs gifsicle`.

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
tape=scripts/demo/heki-check.tape
gif=docs/assets/heki-check.gif
# The GIF stays under 1 MB; `--lossy=80` and fewer colors are the knobs if it ever grows.
gifsicle_options=(-O3 --colors 64)

heki=${HEKI:-}
mp4=${HEKI_DEMO_MP4:-}
while [[ $# -gt 0 ]]; do
    case $1 in
        --heki)
            heki=${2:?--heki needs a path}
            shift 2
            ;;
        --mp4)
            mp4=${2:?--mp4 needs a path}
            shift 2
            ;;
        -h | --help)
            sed -n '2,/^$/p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "unknown argument: $1" >&2
            exit 2
            ;;
    esac
done

for tool in vhs gifsicle; do
    command -v "$tool" > /dev/null || {
        echo "$tool is not installed (brew install vhs gifsicle)" >&2
        exit 1
    }
done

if [[ -z $heki ]]; then
    if [[ -x $root/target/release/heki ]]; then
        heki=$root/target/release/heki
    else
        heki=$(command -v heki) || {
            echo "no heki: build one with cargo build --release, or pass --heki PATH" >&2
            exit 1
        }
    fi
fi
[[ -x $heki ]] || {
    echo "$heki is not an executable" >&2
    exit 1
}
heki=$(cd "$(dirname "$heki")" && pwd -P)/$(basename "$heki")

outputs=()
if [[ -n $mp4 ]]; then
    [[ -d $(dirname "$mp4") ]] || {
        echo "the directory of the MP4 does not exist: $(dirname "$mp4")" >&2
        exit 1
    }
    mp4=$(cd "$(dirname "$mp4")" && pwd -P)/$(basename "$mp4")
    case $mp4 in
        "$root"/*)
            echo "the MP4 must be outside the repository: $mp4" >&2
            exit 1
            ;;
    esac
    outputs=(--output "$mp4")
fi

# Only `heki` goes on the PATH of the recording, and its temporary files stay in one directory.
work=$(mktemp -d)
trap 'rm -rf -- "${work:?}"' EXIT
mkdir "$work/bin" "$work/tmp"
ln -s "$heki" "$work/bin/heki"

cd "$root"
PATH=$work/bin:$PATH TMPDIR=$work/tmp vhs --quiet ${outputs[@]+"${outputs[@]}"} "$tape"
gifsicle "${gifsicle_options[@]}" "$gif" --output "$gif.optimized"
mv "$gif.optimized" "$gif"

echo "$gif: $(wc -c < "$gif" | tr -d ' ') bytes"
if [[ -n $mp4 ]]; then
    echo "$mp4: $(wc -c < "$mp4" | tr -d ' ') bytes"
fi
