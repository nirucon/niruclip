#!/bin/sh
# Every `niruclip tool` with real ffmpeg on small made-up clips.
# Skips (exit 0) when ffmpeg or ffprobe is missing.
set -eu
BIN=${1:-./target/debug/niruclip}
case $BIN in /*) ;; *) BIN=$(pwd)/$BIN ;; esac
if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
    echo 'NIRUCLIP tool tests: SKIP (no ffmpeg)'
    exit 0
fi
W=$(mktemp -d "${TMPDIR:-/tmp}/niruclip-tools-test.XXXXXX")
trap 'rm -rf "$W"' EXIT INT TERM
cd "$W"
export XDG_RUNTIME_DIR="$W/run"
mkdir -m 700 "$XDG_RUNTIME_DIR"

fail() {
    echo "FAIL: $*" >&2
    exit 1
}
mk() {
    ffmpeg -hide_banner -loglevel error -nostdin "$@"
}
dur() {
    ffprobe -v error -show_entries format=duration -of csv=p=0 "$1"
}
streams() {
    ffprobe -v error -show_entries stream=codec_type -of csv=p=0 "$1" | sort | tr '\n' ' '
}
near() { # near VALUE WANT TOLERANCE
    awk -v v="$1" -v w="$2" -v t="$3" 'BEGIN { exit !(v - w <= t && w - v <= t) }'
}

# A 10 s clip with a keyframe every 2 s, a second one in another size, a
# webm and a turned phone clip.
mk -f lavfi -i testsrc2=s=640x360:r=30:d=10 -f lavfi -i sine=f=440:d=10 \
    -c:v libx264 -preset ultrafast -g 60 -pix_fmt yuv420p -c:a aac -shortest film.mp4
mk -f lavfi -i testsrc2=s=320x240:r=25:d=3 -f lavfi -i sine=f=660:d=3 \
    -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -shortest other.mp4
mk -i film.mp4 -c copy film.mkv

run() {
    "$BIN" tool "$@" 2>"$W/err" || { cat "$W/err" >&2; fail "niruclip tool $*"; }
}

# trim: fast and exact.
out=$(run trim film.mp4 --from 3 --to 7)
[ "$out" = "$W/film-trim.mp4" ] || fail "trim name: $out"
# Lossless starts at the keyframe at or before 3 s (one every 2 s).
near "$(dur "$out")" 5 0.3 || fail "fast trim length $(dur "$out")"
out=$(run trim film.mp4 --from 3.1 --to 6.9 --exact)
near "$(dur "$out")" 3.8 0.1 || fail "exact trim length $(dur "$out")"
[ "$(streams "$out")" = "audio video " ] || fail "exact trim streams"

# Never over a file: the next name is numbered.
out=$(run trim film.mp4 --from 3 --to 7)
[ "$out" = "$W/film-trim-3.mp4" ] || fail "numbered name: $out"
# Not onto the source, nor over a file given with -o.
if "$BIN" tool trim film.mp4 --to 2 -o film.mp4 2>/dev/null; then fail "wrote onto the source"; fi
if "$BIN" tool trim film.mp4 --to 2 -o other.mp4 2>/dev/null; then fail "overwrote a file"; fi
# Usage errors exit 2.
set +e
"$BIN" tool trim film.mp4 --from nope 2>/dev/null
[ $? -eq 2 ] || fail "usage exit code"
"$BIN" tool nosuchtool film.mp4 2>/dev/null
[ $? -eq 2 ] || fail "unknown tool exit code"
"$BIN" tool trim missing.mp4 --to 2 2>/dev/null
[ $? -eq 1 ] || fail "missing file exit code"
set -e

# compress: a size and a quality.
out=$(run compress film.mp4 --size 300K)
[ "$(stat -c %s "$out")" -le 300000 ] || fail "compress over the size"
out=$(run compress film.mp4 --quality low --height 240)
[ "$(ffprobe -v error -select_streams v:0 -show_entries stream=height -of csv=p=0 "$out")" = 240 ] ||
    fail "compress height"

# convert: copy into mkv, re-encode into webm.
out=$("$BIN" tool convert film.mp4 --to mkv 2>&1 >/dev/null)
case $out in *opied*) ;; *) fail "convert to mkv did not copy: $out" ;; esac
out=$(run convert film.mp4 --to webm --from 0 --to 2)
[ "${out##*.}" = webm ] || fail "convert webm name"
near "$(dur "$out")" 2 0.2 || fail "convert range"

# audio: as it is and as mp3.
out=$(run audio film.mp4)
[ "${out##*.}" = m4a ] || fail "audio copy name: $out"
[ "$(streams "$out")" = "audio " ] || fail "audio streams"
out=$(run audio film.mp4 --format mp3)
[ "${out##*.}" = mp3 ] || fail "audio mp3"

# rotate: lossless (also from mkv, which becomes mp4), and baked.
out=$(run rotate film.mp4 --by 90)
[ -s "$out" ] || fail "rotate lossless"
out=$(run rotate film.mkv --by 180)
[ "${out##*.}" = mp4 ] || fail "rotate mkv to mp4: $out"
out=$(run rotate film.mp4 --by 270 --bake)
[ "$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$out")" = 360,640 ] ||
    fail "baked turn size"

# gif.
out=$(run gif film.mp4 --from 1 --to 3 --width 320 --fps 10)
[ "$(ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,width -of csv=p=0 "$out")" = gif,320 ] ||
    fail "gif"

# merge: same format copies, a different one re-encodes.
a=$(run trim film.mp4 --to 4)
b=$(run trim film.mp4 --from 4 --to 8)
out=$(run merge "$a" "$b")
near "$(dur "$out")" 8 0.4 || fail "merge copy length $(dur "$out")"
out=$("$BIN" tool merge film.mp4 other.mp4 2>&1 >/dev/null)
case $out in *re-encoded*) ;; *) fail "merge did not re-encode: $out" ;; esac

# speed, with --json lines.
out=$(run speed film.mp4 --factor 2 --json | tail -n 1)
case $out in *'"done"'*) ;; *) fail "speed json: $out" ;; esac
near "$(dur "$W/film-2x.mp4")" 5 0.2 || fail "speed length"
out=$(run speed film.mp4 --factor 0.5 --mute)
[ "$(streams "$out")" = "video " ] || fail "speed mute"

# A progress file is written and ends as done.
run trim film.mp4 --to 1 --progress-file "$W/p.json" >/dev/null
grep -q '"state":"done"' "$W/p.json" || fail "progress file"

# No part files are left behind.
! ls -a | grep -q '\.part$' || fail "part file left"
echo 'NIRUCLIP tool tests: PASS'
