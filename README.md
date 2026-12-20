# NIRUCLIP

Screen, region and camera recorder for the NIRUX X11 desktop.

**Status: alpha** · Part of the [NIRUX](https://github.com/nirucon/nirux) suite · [MIT License](LICENSE)

![NIRUCLIP capture profiles in NIRU Launcher](docs/screenshots/main.png)

*Capture profiles as they appear in NIRU Launcher (`nirulauncher --clip`).*

## About

NIRUCLIP is a small native X11 recorder. It owns the recording process and a
versioned state file; ffmpeg does the encoding and `slop` selects a rectangle.
It does not upload anything and runs no background daemon: a recording is one
process that lives exactly as long as the recording.

In NIRUX you normally start it from the recording view of NIRU Launcher, and
NIRUBAR shows the running, paused, interrupted or failed recording.

`niruclip edit` is the editor that goes with it: cut, join and trim
recordings and other videos, add music, titles, simple effects and
transitions, and export to the usual formats, without another program. The
sources are never changed. See [Editing](#editing).

## Features

- Full screen, region, window rectangle, the content of one window
  (`--window-id`, also while it is covered or off screen) or camera-only
  recording.
- Microphone, desktop audio or both (mixed at unity gain with a peak limiter,
  and also kept on tracks of their own, titled Mic and Desktop, so the
  editor can treat the voice alone).
  The microphone can be chosen per recording or profile (the webcam mic, an
  audio interface input) without changing the system default.
- Camera overlay in any corner at three sizes, rounded, circular or square,
  with a thin border in the NIRUX theme colour and optional mirroring; or
  camera only.
- The camera is captured at a proper size (MJPEG 720p for the overlay,
  1080p camera-only) on one shared clock with the screen and microphone, so
  the face stays in sync with the voice.
- Camera health checks: the countdown and the running recording detect a
  privacy image (for example HP's crossed-out camera), a frozen picture, a
  camera that delivers no frames or one that another program is using, and
  say so in a notification, `--status`, NIRUBAR and NIRU Launcher. The
  check runs with every countdown, also a short one.
- Camera recovery: a camera that is unplugged or stops delivering frames
  mid-recording no longer freezes the overlay. A screen recording continues
  without the camera at once and takes it back when it returns within 10 s;
  a camera-only recording waits up to 10 s for it and otherwise saves what
  was recorded. A camera that shows its firmware placeholder is closed and
  reopened in another mode (twice by default) before NIRUCLIP warns. The
  result is always one playable file.
- `--check-camera` and a live `--preview` of the overlay.
- Sound only (`--audio-only`): a podcast or voice note from the microphone,
  the desktop or both, saved as `.mka`, with the microphone treated for
  speech (rumble filter, light noise reduction, de-essing, gentle
  compression) and the raw tracks kept.
- Tutorials: the keys you press (`--show-keys`, shortcuts only or all) and
  your clicks (`--show-clicks`) shown on the screen while you record, a
  cursor and click log beside every screen recording (`NAME.input.json`),
  and a copy that glides in where you click (`--zoom-clicks`).
- Draw on the screen while you record: Super+Alt+A (or
  `niruclip --annotate`) gives a transparent layer with pen, arrow,
  rectangle and ellipse in the NIRUX colours.
- A replay buffer (off by default): `niruclip --replay start` keeps the last
  30 s (5 to 300) in a small ring of pieces, and Super+Alt+Print or
  `niruclip --replay save` writes them to a file.
- Camera background blur (`--camera-blur`, `--blur-background FILE`): what
  is behind you is blurred in a copy made after saving, with a small person
  model built into the program. It runs on the CPU, nothing is downloaded or
  sent anywhere.
- `--export mp4|gif` (with `--from`/`--to` trimming) and `--share` through
  NIRU Share.
- Video tools (`niruclip tool`, and a small window with `niruclip tools`):
  trim (lossless or to the frame), compress to a size or a quality, convert,
  take out the sound, rotate or flip, make a GIF, merge and change the
  speed, without ever overwriting a file.
- `share`, `small` and `quality` presets that never upscale a smaller screen.
- VAAPI hardware encoding when a probe succeeds, with automatic software
  (`libx264`) fallback.
- Pause and resume with a lossless join of the segments on stop.
- Crash-safe output: `.part.mkv` files, validation before rename, and
  `--recover` for interrupted recordings, including a lossless remux after a
  power loss.
- Saved profiles plus six built-ins (including `podcast` and `tutorial`),
  and a configurable default profile.
- Free-space checks: a warning below 2 GB, a clean stop below 500 MB.
- Frame drop/duplication monitoring in `--status` and NIRUBAR.
- Countdown, start and result notifications.

## Requirements

- X11 (Debian, Arch and Void glibc, x86_64). The released binary is a static
  x86_64 musl build.
- `ffmpeg` (with `ffprobe`), `slop` for region capture, `xrandr`.
- For the editor: `mpv` (the preview) and a TrueType font (Nirufont Sans, the
  NIRUX font, or DejaVu or Noto as a fallback);
  `nirudictate` with a speech model for captions.
- For camera and microphone: a V4L2 camera, `v4l2-ctl` (`v4l-utils`) and
  PipeWire's PulseAudio interface.
- Optional: `notify-send`, a VAAPI driver for hardware encoding.

NIRUX installs the matching packages.

## Installation

### With NIRUX

NIRUCLIP is a core component: `nirux install` and `nirux update` install and
update it as part of the pinned suite generation.

### Standalone

```sh
./install.sh            # download the released static binary, verify SHA256SUMS, install to ~/.local/bin
./install.sh --build    # build from this checkout with cargo and install it
```

`NIRUCLIP_PREFIX` changes the prefix (default `~/.local`); `NIRUCLIP_VERSION`
installs another release.

## Usage

```sh
niruclip --full --audio mic
niruclip --region --audio both
niruclip --full --audio mic --mic webcam     # this recording only
niruclip --list-mics
niruclip --full --audio mic --mic UMC1820 --mic-channels 3     # input 3 as mono
niruclip --full --audio mic --mic UMC1820 --mic-channels 1,2   # inputs 1 and 2 as stereo
niruclip --full --webcam corner --corner bottom-right --webcam-size large
niruclip --webcam-only --audio mic
niruclip --profile screen-camera
niruclip --pause
niruclip --resume
niruclip --stop
niruclip --status
niruclip --status --json
niruclip --recover
niruclip --list-profiles
niruclip --full --audio desktop --save-profile demo
niruclip --check-camera
niruclip --preview --camera-shape circle --mirror
niruclip --export mp4
niruclip --export gif --from 3 --to 9
niruclip --share
niruclip --audio-only --audio mic                 # a podcast: NAME.mka
niruclip --profile tutorial                       # keys, clicks and a zoomed copy
niruclip --full --show-keys --show-clicks
niruclip --annotate                               # draw on the screen (Super+Alt+A)
niruclip --replay start                           # keep the last 30 s
niruclip --replay save                            # (Super+Alt+Print)
niruclip --replay stop
niruclip --blur-background ~/Videos/talk.mkv      # NAME-blur.mp4
```

| Option | Values |
|---|---|
| Mode | `--full`, `--region`, `--window`, `--window-id ID`, `--webcam-only` |
| Audio | `--audio none`, `mic`, `desktop`, `both` |
| Microphone | `--mic SOURCE` or `default` (default: the system default source); `--list-mics [--json]` |
| Microphone inputs | `--mic-channels N` (one input as mono), `N,M` (a pair as stereo) or `all` (default: the source as before) |
| Camera | `--webcam off`, `corner`, `only` |
| Corner | `--corner top-left`, `top-right`, `bottom-left`, `bottom-right` |
| Camera size | `--webcam-size tiny`, `small`, `medium` (default), `large`: 16, 20, 26 or 34 % of the video height |
| Camera preview | `--camera-preview`: a small live picture of the camera for a presenter view (path in `--status --json`) |
| Camera device | `--camera DEVICE` or `auto` (default: a plugged-in camera (USB, dock) before the computer's own, infrared sensors skipped) |
| Camera shape | `--camera-shape rounded` (default), `circle`, `rect` |
| Camera border | `--camera-border theme` (default), `none`, or a hex colour such as `8aa87e` |
| Mirroring | `--mirror`, `--no-mirror` (default: not mirrored, so text reads correctly) |
| Camera track | `--camera-track burned` (default: in the picture), `separate` (its own video track; the screen stays clean and the editor places it), `both` |
| Export | `--export mp4\|gif`, `--input FILE`, `--from SECONDS`, `--to SECONDS`; `--share` |
| Preset | `--preset share` (up to 1080p), `small` (up to 720p), `quality` |
| Encoder | `--encoder auto` (default), `software`, `vaapi` |
| Countdown | `--countdown 0..10` |
| Output | `--output PATH` (file or directory) |
| Screen | `--screen OUTPUT` (connected RandR output for full/overlay) |
| Profile | `--profile NAME` |
| Sound only | `--audio-only` with `--audio mic`, `desktop` or `both`; `--voice on` (default) or `off` |
| Keys on screen | `--show-keys shortcuts` (Ctrl, Alt or Super combinations, Enter, Tab, Esc, arrows), `all`, `off` (default) |
| Clicks on screen | `--show-clicks`, `--no-show-clicks` (default) |
| Zoom to clicks | `--zoom-clicks`: after saving, `NAME-zoom.mp4` that glides in where you click |
| Input log | on by default for screen recordings; `--no-input-track` turns it off |
| Draw on screen | `--annotate [on\|off\|toggle]`; Super+Alt+A while recording |
| Replay buffer | `--replay start\|save\|stop\|toggle\|status`, `--replay-seconds 5..300` (30), `--replay-audio none\|mic\|desktop\|both` (desktop) |
| Background blur | `--camera-blur` (a blurred copy after saving), `--blur-background FILE` |
| Notifications | `--no-notify` |

`--full` records the primary RandR output. `--window` records a selected
static rectangle; it does not follow a window that moves or resizes.
`--window-id ID` records the content of one X window through the Composite
extension: the window's own picture, also while other windows cover it or it
is outside every screen, on the same clock as the camera and the microphone.
A resized window is fitted into the size it had at the start, and when the
window closes the recording is saved. NIRUPRES Talk mode uses it to record the
slides without the presenter view. Details in
[docs/REFERENCE.md](docs/REFERENCE.md#window-content---window-id).

Recordings go to `~/Videos/NIRUCLIP-YYYY-MM-DD_HH-MM-SS.mkv` unless
`NIRUCLIP_OUTPUT` or `--output` says otherwise. Existing files are never
overwritten.

### Tutorials, drawing and the replay buffer

`--show-keys` draws the keys you press in a small pill at the bottom of the
screen, so they are in the recording (`shortcuts`, the default value, shows
only combinations and keys such as Enter, never what you type in a text;
`all` shows everything). `--show-clicks` draws a short ring where you click
(the accent colour for the left button, amber for the right). Both are
click-through windows that the recording sees and nothing else does.

Every screen recording also gets `NAME.input.json`: the cursor (20 times a
second), the clicks and the shortcuts, on the recording's own clock (pauses
left out). The editor's auto zoom (G) uses it, and `--zoom-clicks` makes
`NAME-zoom.mp4` with it in the background after saving.

While recording, Super+Alt+A opens a drawing layer over the screen: drag to
draw, 1 to 6 picks a colour, P pen, A arrow, R rectangle, E ellipse, + and -
the width, Z or a right click undoes, C clears. Esc gives the mouse back
and keeps the drawing on the screen; Super+Alt+A again draws more, and Q
clears and closes it. It closes by itself when the recording stops.
`niruclip --annotate` works without a recording too.

`niruclip --replay start` keeps the last 30 seconds of the screen (and the
desktop sound) in a ring of two-second pieces under `~/.cache/niruclip`,
using the hardware encoder when there is one. Super+Alt+Print or
`niruclip --replay save` writes them to `NIRUCLIP-replay-DATE.mkv` without
encoding again; `niruclip --replay stop` removes the ring. It is off until
you start it, and nothing is kept after a stop.

The details of encoding, pause/resume, recovery, the state file, audio mixing,
disk-space checks and exit codes are in [docs/REFERENCE.md](docs/REFERENCE.md).

## Editing

```sh
niruclip edit                      # start empty: open or import from the Videos folder
niruclip edit recording.mkv b.mp4  # these videos on the timeline
niruclip edit film.niruclip        # a saved project
niruclip edit --export film.niruclip --format mp4 --height 1080   # render without a window
niruclip edit --export film.niruclip --limit 10 --captions burn   # fit 10 MB, captions in the picture
niruclip edit --export rec.mkv --auto-zoom --format mp4            # a recording zoomed to its clicks
```

The window has the media you imported on the left, the preview in the
middle with the transport bar under it, the settings of the selected clip
on the right and the timeline at the bottom. The timeline has five lanes:
titles, camera, picture, sound and music. It follows the NIRUX theme and
is made for the keyboard; F1 shows every key.

The transport bar has buttons to go to the start, the previous cut or
marker, play, the next cut or marker and the end, the time with frames
(`00:01:23:12`), and switches for loop, snapping and full screen.

| Keys | What |
|---|---|
| Space, J K L | Play or pause; back 2 s, pause, play (L again: faster) |
| ← →, Shift+← → | One frame, one second |
| ↑ ↓, Home End | Previous or next cut or marker, start or end |
| S | Split the clip at the playhead |
| I, O, X, C | Mark the start and end of a part, cut it out, or keep only it |
| Delete | Remove the chosen clips (or the marked part, or the chosen title or camera) |
| Ctrl+click, Shift+click | Choose more clips; panel changes then apply to all of them |
| Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+A | Copy, cut, paste at the playhead, choose all |
| Alt+← → | Move the clip earlier or later |
| M, T | Mute the chosen clips, write a title over the clip (`|` starts a new line) |
| B | Set or remove a marker (a chapter in the export) |
| E | Place the title and the camera on the picture (drag, wheel to size) |
| A, Shift+A | A keyframe at the playhead (zoom, position, opacity, volume); remove the keyframe there |
| `,` `.` | Previous or next keyframe |
| H | Freeze frame: hold the frame at the playhead for 2 s |
| G, Shift+G | Zoom to the clicks of a recording (1.8 times); auto zoom off |
| Ctrl+T | A title card: text on a colour |
| P | Preview with titles, effects and transitions |
| R, N | Loop the film (or the marked part), snapping on or off |
| F, F11 | The picture full screen (Esc or a double click comes back) |
| Tab | Timeline, settings panel, media list |
| Ctrl+O, Ctrl+I, Ctrl+M | Open, import, add music |
| Ctrl+S, Ctrl+E, Ctrl+Z | Save, export, undo (Ctrl+Y redo) |
| Ctrl+R | Record from the editor |
| Ctrl+F | The whole film: shape (16:9, 9:16, 1:1, 4:5), loudness, music under speech, logo, caption size |
| Ctrl+K | Cut pauses |
| Ctrl+L | Captions from the speech |

With the mouse: drag media from the list to the timeline, drag clips to
reorder them, drag their edges to trim, Shift+drag on the ruler to mark a
part, the wheel scrolls the timeline (Ctrl+wheel zooms).

**The lanes.** The title and the camera of each clip are bars of their own
above the picture, as connected clips: they belong to their clip and move
with it when you cut, move or delete. Drag their ends to change when they
come and go, drag the middle to move them within the clip, click one to see
its settings, double-click to place it on the picture, and Delete removes
the title or turns the camera off (a faint bar is left, double-click it to
turn the camera on again). A double click on the title lane over a clip
writes a title. Each lane has a switch: titles and camera can be hidden and
sound and music muted, in the preview and the export alike.

**Sound.** A line across each clip's sound is its volume: drag it up or
down (a double click sets 100 %). The place where the sound changes from
one clip to the next can be dragged off the cut: to the left the next
clip's sound starts early (a J cut), to the right the previous clip's sound
runs on (an L cut). Sound cut in the panel does the same with numbers.

**Markers** (B) are set at the playhead and shown as flags on the ruler.
Click one to go there, double-click to name it, right-click to remove it.
They follow their clip. In the export they become chapters in MP4, MKV and
WebM files, and a `.chapters.txt` beside the film lists them as a video
site reads them in a description (`0:00 Intro`). As those sites ask, each
chapter is at least 10 seconds.

**What a clip can do**: speed (0.25 to 4 times, the sound follows),
volume and mute, fade in and out, a transition from the clip before (cross
fade, dissolve, through black or white, wipes, slides, circle, pixelize),
brightness, contrast, colour (0 is black and white), a colour look, blur,
sharpen, steady, rotate, mirror and crop, playing backwards, and keyframed
zoom, position, opacity and volume. The panel shows only what applies: the rest of a
group appears once its first setting is in use.

**Keyframes.** Zoom (1 to 8 times), Position X and Y (the centre of the
picture, in percent of the source), Opacity (over black) and Volume (0 to
200 %) can change over a clip. Put the playhead where a change starts and
press A: a keyframe of the setting the panel points at (or of every
animated setting, or of zoom and position) is set there. Move on and change
the value in the panel: while a setting has keyframes, a change at the
playhead sets or moves one (◆ in the panel: on a keyframe, ◇: between
them). Shift+A removes the keyframes at the playhead, `,` and `.` go to
the previous or next one, and Easing chooses how the value moves to the
next keyframe: ease in and out (the default), linear, ease in, ease out or
hold. Keyframes are diamonds along the clip on the timeline and follow
their clip when it is cut, trimmed or moved, as markers do. The live
preview shows the picture without them; P and E show them as exported.

**Auto zoom.** A recording made with NIRUCLIP can have its clicks beside
it (`NAME.input.json`). G (or Auto zoom in the panel: 1.5, 1.8 or 2.5
times) turns them into zoom and position keyframes on every clip of that
recording: clicks less than 2.5 seconds apart are one zoom, it glides in
just before the first click, follows the pointer smoothly while you work
and glides out 1.5 seconds after the last. They are ordinary keyframes and
can be changed. Shift+G removes them. Without a window:
`niruclip edit --export REC.mkv --auto-zoom [--zoom 2.5] [--format mp4]
[--output FILE] [--notify]` writes the zoomed film (the camera as it was
recorded) and leaves the recording as it is.

**Freeze, backwards and steady.** H holds the frame at the playhead as a
clip of its own, 2 seconds and silent (Holds in the panel, or drag its
edges). Direction plays a clip backwards with its sound, up to 120 seconds
of source (split a longer one first). Steady (light or strong) smooths a
shaky clip: with ffmpeg's vidstab it analyses the clip first, as a step of
the export with its own progress, and keeps the analysis in
`~/.cache/niruclip/stab/` for the next export; without vidstab it uses
deshake. Freeze frames and backwards clips play live from a small copy made
in the background.

**Colour looks.** Look gives a clip warm, cool, teal and orange, film,
vintage, high contrast or black and white, with a strength, or a colour
look from a `.cube` LUT file. A LUT that has gone missing is reported in
the panel and left out of the export, which still runs.

**Shapes for phones and feeds.** In Ctrl+F (and A in the export dialog)
the film can be 16:9, 9:16 vertical, 1:1 square or 4:5 portrait instead of
the shape of its first clip; the export sizes follow (1080x1920 for 9:16
at 1080p, the size choice sets the short side). Each clip fills the frame
by default, cropped where Position X and Y (keyframes too) place it;
Framing can instead fit the whole picture on a blurred copy of itself, or
with bars. The preview and E show the frame.

**Editing copies.** A film larger than 2560x1440 (such as 4K) gets a 720p
copy made in the background (with progress in the media list) in
`~/.cache/niruclip/proxy/`, so the preview plays smoothly; the export and
P always use the original.

**Picture in picture.** A recording made with `--camera-track separate`
(the default when you record from the editor) keeps the camera on a video
track of its own: every clip shows it where it was recorded, and per clip
you can move it, size it, give it another shape (rounded, circle,
rectangle), border and a soft shadow, let it fade or slide in, show it only
for part of the clip, or turn it off. Any picture or film of the project
can be shown the same way. Green screen keys out green, blue or the colour
at the edges of the picture (Picked), with a range and a soft edge, so
only the person shows. E opens the placing view: one picture of the
clip as it will be exported, where you drag the camera and the title into
place and change their look with single keys.

**Titles with a look.** Seven looks (a box behind, outline, shadow, plain,
lower third with a bar in an accent colour, neon glow, marker) and five
effects (appear or fade, slide up, slide in, pop, type itself). Templates
set them in one step: heading, name tag, subtitle bar, lower third, neon
heading, marker, pop heading and typewriter. A title can sit in one of
nine places or anywhere you drag it.

**Titles**: any font installed on the computer (the Nirufont families come
first in the list, which shows each name in its own letters; a font without
the letters of the text falls back to the usual one, Nirufont Sans or the
old Noto Sans, DejaVu Sans or Liberation Sans), regular, bold, italic or bold italic, eight colours, a box
behind, an outline, a shadow or plain, nine places, a size, when it starts
and how long it lasts, and a fade. Templates set a heading, a name tag or a
subtitle bar in one go. Several lines are written with `|`. A title card
(Ctrl+T or + Card) is text on a colour of its own, as a clip.

**Sound for speech**: a clip's treatment can be Voice (rumble out, light
noise reduction, softer s sounds, an even level), Voice in a noisy room
(stronger noise reduction) or Even out (for other sound). It is heard live
in the preview. A recording with both microphone and desktop sound has
them on tracks of their own: the treatment then works on the voice alone
and the desktop sound has its own level. Recordings made from the editor
with a microphone get Voice from the start. For the whole film (Ctrl+F):
the loudness, measured first and then levelled in a second pass to
−16 LUFS for speech and the web (the default for new films), −14 for
streaming or −23 for broadcast, with a peak limiter; and the music, which
can be lowered a little or a lot while someone speaks.

**Cut pauses** (Ctrl+K): finds the silences longer than a chosen length
(0.5 to 2 s), below an automatic or a chosen level, marks them red on the
timeline and cuts them with Enter, keeping a little air around the speech.
Ctrl+Z brings them back.

**Captions** (Ctrl+L): made from the speech, in Swedish or English, by
NIRUDICTATE on this computer (nothing leaves it; it needs `nirudictate`
with a model, `nirudictate models install sv-small`). They are made in the
background, cut into readable parts at the pauses, and follow every later
cut, move and speed change. Edit or remove them in the list. At export
they are left out, burnt into the picture, or added as a subtitle track
with an `.srt` file beside the film.

**Zoom and hide**: drag a rectangle on a still of the clip to zoom into
that part (it glides in and out, from a chosen time for a chosen while), or
to blur, pixelate or black out a part, such as an e-mail address or a
password field, for as long as needed.

**Logo**: a picture over the whole film in a corner, with a size and a
strength (Ctrl+F).

**Preview**: the timeline plays live in mpv, on the graphics card, with
every cut, and with the camera where and when each clip shows it (as a
rectangle; its shape, border and shadow show in P and E). The camera plays
from a copy of its track made once in the background and kept in
`~/.cache/niruclip/live/`. Speed changes, titles, effects, transitions,
J and L cuts and music are shown as they will be exported when you press P,
which renders a few seconds around the playhead (or the marked part) in
the background.

**Import**: anything ffmpeg reads. Video: mkv, mp4, m4v, mov, webm, avi,
wmv, flv, mpg, ts, m2ts, 3gp, ogv, gif. Sound: mp3, wav, flac, ogg, opus,
m4a, aac, wma, aiff. Pictures (shown for 5 s, changeable by trimming): png,
jpg, webp, bmp, tif.

**Export**: MP4 (H.264 and AAC), a small MP4 to share, WebM (VP9 and Opus),
MKV (high quality), GIF, and sound only as MP3, WAV, FLAC or Opus; at the
original size or 2160p to 480p. A size limit (8, 10 for Discord, 25 for
mail, 50 or 100 MB) encodes in two passes so the file lands just under it,
and picks a smaller picture when the film is too long for the size. With a
part marked, only that part is exported. The export runs in the background
with progress in the top bar and a notification when it is done.

**Record from the editor**: Ctrl+R (or Record) chooses full screen (and
which screen), a window, an area or the camera only; no sound, the
microphone (and which one), desktop sound or both; the camera in a corner
with its size; a countdown; and whether the film goes at the end or at the
playhead. The editor hides while it records, so it is not in the film.
For a window or an area it waits the countdown first, so you can switch
workspace before you click. Stop as always, from the bar or with
`niruclip --stop`: the editor comes back with the recording on the
timeline. It is NIRUCLIP's own recorder, so the bar, the camera checks and
recovery work as for any recording. The choices are remembered.

**Folders**: Open and Import start in the Videos folder and exports go
there too; both can be changed under Settings and are kept in
`~/.config/niruclip/edit.toml`. A project is a small `.niruclip` file (JSON)
that lists the media and what was done with it.

**Safety**: the sources are only read. Every edit can be undone, an
unsaved project is kept every 20 seconds and offered on the next start, and
an export never overwrites a file (`film-2.mp4`, `film-3.mp4`).

## Video tools

Quick jobs on one video (or a few) without opening the editor. Each tool is
a command, and `niruclip tools` (or the **NIRUCLIP Video Tools** menu entry,
or *Open with* in a file manager) opens a small window that does the same.

```sh
niruclip tool trim film.mp4 --from 1:05 --to 2:30          # lossless, starts at a keyframe
niruclip tool trim film.mp4 --from 1:05 --to 2:30 --exact  # to the frame
niruclip tool compress film.mp4 --size 25M                 # under 25 MB (two passes)
niruclip tool compress film.mp4 --quality medium --height 720
niruclip tool convert film.mkv --to mp4                    # copies the streams when they fit
niruclip tool audio film.mp4                               # the sound as it is (m4a, opus, ...)
niruclip tool audio film.mp4 --format mp3
niruclip tool rotate phone.mp4 --by auto                   # fix a phone video's turn for good
niruclip tool rotate film.mp4 --by 90                      # lossless: sets the turn only
niruclip tool gif film.mp4 --from 4 --to 9 --width 480 --fps 15
niruclip tool merge a.mp4 b.mp4 c.mp4                      # lossless when they match
niruclip tool speed film.mp4 --factor 2 --mute
```

| Tool | What it does |
|---|---|
| `trim` | Keeps a part. By default it copies, so it is instant and lossless, and starts at the keyframe at or before `--from` (it says where). `--exact` re-encodes only the frames from the cut to the next keyframe and from the last keyframe to the end, checks the result, and re-encodes the whole part when that check fails. |
| `compress` | `--size 25M` encodes twice to land under the size and makes the picture smaller when the bits get too few; `--quality high\|medium\|low` picks a quality instead. `--height` caps the height. A part that already fits is not made bigger. |
| `convert` | `--to mp4\|mkv\|webm\|mov\|gif\|mp3\|m4a\|wav\|flac\|opus`. Streams that fit the new container are copied, the rest are re-encoded, and it says which. |
| `audio` | `--format copy` (the default) keeps the sound as it is in a fitting file; `m4a`, `mp3`, `wav`, `flac` or `opus` re-encode. |
| `rotate` | `--by 90\|180\|270` sets the turn in the file without re-encoding (MP4 or MOV; other files become MP4 when the codecs allow). `--bake` re-encodes the turned picture, which every player shows right. `--by auto` bakes the turn a phone stored. `--flip h\|v` mirrors. |
| `gif` | A GIF with its own palette: `--width` (480) and `--fps` (15). |
| `merge` | Joins files end to end. Files with the same codecs, size and rate are joined without re-encoding; otherwise all are re-encoded to match the first. |
| `speed` | `--factor` from 0.25 to 4. The sound keeps its pitch, or `--mute` drops it. |

`--from` and `--to` take seconds or `[hh:]mm:ss[.ms]` and work with trim,
compress, convert, audio, gif and speed. The result goes next to the source
with a name that says what was done (`film-trim.mp4`, `film-25MB.mp4`,
`film-2x.mp4`), or where `-o` says (a folder or a new file name). Nothing is
overwritten: a name in use gets a number (`film-trim-2.mp4`), the source is
never written to, and the result is written to a hidden `.part` file that is
named only when it is complete. The progress is a line in the terminal, or
JSON lines with `--json`; `--notify` sends a desktop notification at the
end. Exit codes: 0 done, 1 failed or cancelled, 2 wrong usage. The tools
work with ffmpeg 4.4 and newer; on an ffmpeg older than 6 a lossless flip is
not possible (use `--bake`).

**The window**: drop a video on it or press Ctrl+O. The preview plays with
Space (J K L), `,` and `.` step a frame, and I and O mark the part, which can
also be dragged on the bar under the preview. Pick a tool with 1 to 8, a
setting with ↑ ↓ and change it with ← →; the name of the result is shown
before you start. Enter starts the job. Jobs run as processes of their own,
so the window can be closed while they work; their progress, Cancel and,
when done, Play, Folder and Use (open the result in the window) are listed
at the bottom. Ctrl+Enter plays the newest result. For a merge, drop or add
several files and order them with Alt+↑ ↓. F1 shows every key and Esc
closes the window.

## Configuration

Profiles live in `${XDG_CONFIG_HOME:-$HOME/.config}/niruclip/config.toml`.
Built-in profiles:

| Profile | Capture |
|---|---|
| `screen-mic` | Full screen and microphone |
| `screen-camera` | Full screen with camera overlay and microphone |
| `camera-mic` | Camera only with microphone |
| `screen-desktop` | Full screen with desktop audio |
| `podcast` | Sound only: the microphone, treated for speech |
| `tutorial` | Full screen and microphone, shortcuts and clicks shown, a zoomed copy |

`--save-profile NAME` saves the current choices (letters, digits, dot, dash and
underscore). A `default_profile` applies when no `--profile` is given;
command-line options still override it.

```toml
schema = 1
default_profile = "screen-mic"
encoder = "auto"            # auto, software or vaapi
mic = "default"             # optional: default, a source name or part of its description
show_keys = "off"           # off, shortcuts, all
show_clicks = false
zoom_clicks = false
camera_blur = false
track_input = true          # NAME.input.json beside screen recordings
voice = true                # sound only: treat the microphone for speech
annotate_key = "super+alt+a"      # "" grabs nothing
replay_seconds = 30         # 5..300
replay_audio = "desktop"    # none, mic, desktop, both
replay_key = "super+alt+Print"    # "" grabs nothing

[profiles.demo]
description = "Custom capture profile"
mode = "full"               # full, region, window, webcam-only, audio
audio = "desktop"           # none, mic, desktop, both
mic = "UMC1820"             # optional; absent means the system default source
mic_channels = "1,2"        # optional: N (mono), N,M (stereo) or all
webcam = "off"              # off, corner, only
corner = "bottom-right"
webcam_size = "medium"      # tiny, small, medium, large
preset = "share"            # share, small, quality
countdown = 3
screen = "DisplayPort-0"    # optional
camera = "/dev/v4l/by-path/pci-0000:c4:00.4-usb-0:1:1.0-video-index0"  # optional
camera_shape = "circle"     # rounded, circle, rect
camera_mirror = false
camera_border = "theme"     # theme, none or RRGGBB
show_keys = "shortcuts"     # also show_clicks, zoom_clicks, camera_blur, voice
```

### Choosing the microphone

`niruclip --list-mics` lists the input sources (sink monitors are left out)
with their PipeWire/Pulse name and description; `*` marks the system default.
`--mic` (or `mic =` at the top of the config or in a profile) takes a source
name, a case-insensitive part of the description such as `webcam` or
`UMC1820`, or `default`. Precedence: `--mic`, then the profile, then the
top-level `mic`; without any of them the system default source is used, as
before. The choice applies to `--audio mic` and to the microphone half of
`--audio both`; the system default is never changed.

A profile with the name of a built-in one changes only the keys it sets, so
this keeps the camera overlay of `screen-camera` and only picks the mic:

```toml
[profiles.screen-camera]
mic = "webcam"
```

If the chosen microphone is not there (unplugged), NIRUCLIP warns with a
notification and records from the system default instead of failing;
`--status` and `session.json` (`mic`) show which source was used and why.

### Inputs of a multichannel interface

An audio interface such as the Behringer UMC1820 shows up as one source with
many channels (18, named AUX0 to AUX17). `--list-mics` prints the channel count
and names under each microphone and, only for sources with more than two
channels, how to pick inputs. `--mic-channels 3` records input 3 alone as
mono, `--mic-channels 1,2` (or `1+2`) records inputs 1 and 2 as left and right.
Inputs are numbered from 1, like the labels on the interface. The key
`mic_channels` works at the top of the config and in profiles, with the same
precedence as `mic`; `all` or no setting records the source as before.

The mapping happens only inside the recording: ffmpeg opens every channel of
the source and keeps the chosen ones. No PipeWire node is created, the system
default and the routing are not changed, and nothing is left behind after the
recording. If the source has fewer inputs than asked for, the channel layout
cannot be read (`pw-dump` from PipeWire), or the chosen microphone is missing,
NIRUCLIP notifies and records the microphone as usual. If the interface
disappears during a recording, the recording continues and is saved; the
chosen inputs are silent from then on.

`camera`, `camera_shape`, `camera_mirror` and `camera_border` can also be set
at the top level as defaults for every recording.

Camera recovery is set at the top level. Every key is optional; a missing
key means its default, so older configs work unchanged:

```toml
camera_reconnect_seconds = 10     # wait for a lost camera; 0 = off (0.4.0 behaviour)
camera_stall_seconds = 2          # no new camera frame this long = lost (0.5..30)
camera_reopen_attempts = 2        # reopens on a placeholder/frozen picture; 0 = only warn
camera_reopen_autosuspend = true  # keep USB autosuspend off while reopening, if allowed without root
``` A `/dev/v4l/by-path/` link
keeps pointing at the same USB port; on some laptops the `by-id` link
`...-video-index0` is the infrared sensor, not the camera.

Notifications are shown when `notify-send` is available; `--no-notify` or
`NIRUCLIP_NOTIFY=0` disables them. With NIRUNOTIFY running, the NIRUX sounds `record-start`
(just before capture begins) and `record-stop` (once capture has stopped) play,
so neither ends up in the recording; switch them in `nirux sounds`, or turn them
off here with `NIRUCLIP_SOUND=0` (notifications off silences them too). Other environment overrides are listed in
the [reference](docs/REFERENCE.md#environment-overrides).

## Files and paths

| Path | Purpose |
|---|---|
| `~/.local/bin/niruclip` | The program |
| `~/.config/niruclip/config.toml` | Profiles, default profile, encoder |
| `~/.local/state/niruclip/session.json` | Recording state (schema 1), read by NIRUBAR and NIRU Launcher |
| `~/.local/state/niruclip/vaapi-probe.json` | Cached VAAPI probe result per boot |
| `~/.local/state/niruclip/camera-cache.json` | Cached camera capabilities per device node and boot |
| `~/Videos/NIRUCLIP-*.mkv` | Recordings (`*.part.mkv` while recording); `--export` writes `.mp4`/`.gif` next to them |
| `~/.config/niruclip/edit.toml` | Editor folders, last export format, recent projects |
| `~/.local/state/niruclip/autosave.niruclip` | The editor's unsaved project, offered on the next start |
| `~/.cache/niruclip/` | Editor thumbnails, sound waves and the live camera copies (safe to delete) |
| `$XDG_RUNTIME_DIR/niruclip-PID.pgm` | A 128x96 grey copy of the current camera frame while recording (tmpfs, removed at the end) |

Recordings, partials and profiles are user data. NIRUCLIP never deletes a
personal recording as cleanup.

## Troubleshooting

- **A recording ended unexpectedly:** run `niruclip --status`, then
  `niruclip --recover`. Segments of a paused recording are joined too.
- **The camera shows a crossed-out camera or a black picture:** that is the
  camera's own privacy image. Press the camera/privacy key (on HP laptops
  often F10 or a key with a camera symbol), open the shutter, or check the
  BIOS camera setting. `niruclip --check-camera` tells you when the picture
  is usable again. NIRUCLIP already closes and reopens the camera (in
  another mode) before it warns; `camera_events` in `--status --json` shows
  what it tried.
- **The camera was unplugged during a recording:** a screen recording goes
  on without it and picks it up again when it is plugged back in within
  `camera_reconnect_seconds`; a camera-only recording is saved when it does
  not come back. The saved file is one video; each switch shows as a short
  jump of about 1-2 s.
- **"Camera is in use by ...":** another program (a browser or a video call)
  is streaming from the camera. Close it, or record without the camera.
- **Choppy camera overlay:** check `--status` for the drop warning. NIRUCLIP
  requests 30 fps. In low light many cameras halve their rate; set
  `camera_steady_framerate = true` to turn their dynamic exposure framerate
  off during capture (not on HP 5MP laptop cameras: they show their privacy
  image then).
- **Hardware encoding not used:** `--status` shows the encoder and any
  fallback. Delete `vaapi-probe.json` after a driver change, or force
  `--encoder software`.
- **Recording refused to start:** less than 500 MB was free in the output
  directory.

## Uninstall

With NIRUX, NIRUCLIP is removed by `nirux uninstall`. A standalone copy is one
file: `rm ~/.local/bin/niruclip`. Configuration and state are in
`~/.config/niruclip` and `~/.local/state/niruclip`; recordings are never
removed.

## Building from source

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
sh tests/lifecycle.sh target/release/niruclip
sh tests/smoke.sh target/release/niruclip
```

The tests use fake ffmpeg/ffprobe and synthetic geometry. The real camera, audio
and display matrix is run on a graphical test machine.

## Status, disclaimer and how it's made

**Status: alpha.** Recording, pause/resume and recovery work on my machines,
but `--window` is still a static rectangle (`--window-id` follows one window's
content) and the camera/audio matrix depends a lot on hardware.

NIRUX and every niru* project are made by me, Nicklas Rudolfsson
([@nirucon](https://github.com/nirucon)), for me. They are tailored to my own
needs, preferences and workflows, on my own machines. If they fit yours too,
that's a nice bonus.

- **Free and open source.** Anyone is free to use, study, change and share
  it under the [MIT License](LICENSE).
- **No guarantees.** There is no warranty of any kind. Use it at your own
  risk, read what you install and keep backups of anything that matters.
- **How it's made.** Some of these projects I built from scratch by hand. In
  more recent releases I have used Claude, Anthropic's AI, to do much of the
  heavy lifting under my direction: I decide what to build and how it should
  behave, and I test it on my own machines. It saves me a lot of time, and
  the result is quite OK.
- **Alpha, beta, dev, and maybe forever.** Most things here are alpha, beta
  or dev, and may stay that way. Maybe one day there will be a real stable
  release, but given how fast development moves, and how I am as a person,
  maybe never :)

| Label | Meaning |
|---|---|
| dev | Under active construction; may not build, install or work yet. |
| alpha | Works on my machines, but incomplete or rough; expect breaking changes. |
| beta | In daily use on my machines and mostly complete; rough edges remain. |

## License

MIT License, see [LICENSE](LICENSE). Copyright (c) 2026 Nicklas Rudolfsson.
