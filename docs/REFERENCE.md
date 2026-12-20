# NIRUCLIP reference

Detailed behaviour of [NIRUCLIP](../README.md): capture geometry, encoding,
pause/resume, output and recovery, state file, audio, disk space and exit
codes.

## Capture geometry and camera

### Which camera and which mode

Without `--camera` (or `camera` in the configuration, or `NIRUCLIP_CAMERA`)
NIRUCLIP queries every `/dev/video*` node with V4L2 ioctls and takes the first
video-capture node that is not an infrared sensor. Metadata nodes are not
capture nodes, and IR sensors (greyscale only, or named "IR") are skipped, so
a laptop with `/dev/video0`-`3` gets its RGB camera.

The capture mode is chosen from what the camera offers, never left to the
driver's last setting (which on most webcams is YUYV 640x480):

- full frame rate first (25 fps or more, or the best the camera has);
- then the smallest size that covers the target: 1280x720 for an overlay,
  1920x1080 for camera-only (1280x720 with `--preset small`), preferring the
  target's aspect ratio; a smaller camera uses its largest mode;
- then uncompressed YUYV when it can do that size at full rate, else MJPEG.

The chosen mode is shown by `--check-camera`, `--status` and in the
session (`camera.mode`).

### Timing and sync

The camera input uses `-ts abs`, and ffmpeg runs with `-copyts`: the camera,
the screen (x11grab) and pulse audio all keep their capture timestamps on the
wall clock, so they line up by when they were captured. The output is shifted
to start at zero as a whole (`-avoid_negative_ts make_zero`). Before 0.4.0
each input was shifted to zero on its own, and because the inputs are opened
one after another the camera overlay ended up about 0.3 s out of sync with
the microphone.

The camera is requested at 30 fps. With `camera_steady_framerate = true` its
`exposure_dynamic_framerate` control is set to 0 during capture (and restored
afterwards), so a 30 fps screen overlay does not show a 15 fps camera in low
light. It is off by default: the HP 5MP laptop camera turns its UVC privacy
control on and shows its crossed-out-camera image about a second after that
control is 0, which looked like the camera switching itself off. When a camera overlay is used, the camera input is opened
before the screen input.

### Overlay

The overlay height is a share of the output height: `tiny` 16 %, `small`
20 %, `medium` 26 % (default), `large` 34 %, at the camera's aspect ratio (a circle is a
centre crop), never wider than 45 % of the video, with a margin of 2.5 % of
the height. Shapes are `rounded` (default), `circle` and `rect`; the border
is a thin ring (about 1 % of the overlay height) in the NIRUX theme accent
(`camera_border = "theme"`), a fixed colour, or `none`. The shape mask and
the ring are generated once per recording, so a shaped overlay costs no more
than a plain one. `--mirror` flips the camera horizontally.

The screen is converted to yuv420p before the overlay and the overlay is
blended in yuv420p (`overlay=…:format=yuv420`). Until 0.13 the overlay ran
with `format=auto`, which blended the whole 1080p picture in RGB and
converted it afterwards: in a 10 s test that cost 25 s of CPU time against 9 s
now, for the same picture (a 1080p30 screen with a camera went from about 4
cores to about 1.6 to 2 cores with software encoding).

`--camera-preview` (for presenter views such as NIRUPRES Talk mode) keeps a
small live colour picture of the camera as it is placed in the recording:
the overlay's framing, 320 pixels wide, as a binary PPM in the runtime
directory (tmpfs, next to the live picture check), replaced atomically for
every camera frame. Its path is the optional `camera_preview` field of the
state file; the file is removed when the recording ends. It needs a camera
overlay drawn into the picture (`--webcam corner` with `burned` or `both`),
and a preview that cannot be written never costs the recording.

### The camera on its own track

`--camera-track separate` (config `camera_track`, also in profiles) keeps
the screen picture clean and records the camera whole, unshaped and
letterboxed to 1280x720, as a second video track titled `Camera`, in the
same ffmpeg run, so it shares the screen's clock. `both` records the overlay
as well. The track carries a `NIRUCLIP_CAMERA` tag with the corner, size,
shape, border and the camera picture's size inside the track, so an export
and the editor put it back as recorded. When the camera is lost the track
goes on in black, made from the screen stream, so every segment has the same
tracks and they join.

In the editor's live preview the camera plays from a copy of that track in
`~/.cache/niruclip/live/`: a stream copy when the camera fills the track, or
cut to the camera picture (x264 ultrafast) when it is letterboxed. mpv plays
an EDL with two streams, the cameras of every clip cut to match (a tiny
black filler where a clip has none) and the film, and a `lavfi-complex`
graph scales the first and lays it over the second for each clip's window.
The overlay is a rectangle; the shape, border, shadow and effects are drawn
by ffmpeg in the rendered preview (P), the placing view (E) and the export.

### Camera health

- **Before recording:** a camera that another program is streaming from is
  detected without opening a stream (re-applying the current format is
  refused with EBUSY), and the programs holding it are named. Camera-only
  recording then fails clearly; a screen recording continues without the
  camera and says so.
- **With every countdown** (also 0 or 1 s): a separate short ffmpeg reads
  tiny greyscale frames (128x96, 5 per second, in memory only) in parallel
  with the countdown and judges the frames after the first second. When the
  countdown is shorter than the check (about 1.5-2 s), the start waits for
  it (at most 4 s from its start) instead of skipping it. The camera's
  capabilities (formats, sizes, rates) are enumerated once per device node
  and boot and cached in `camera-cache.json`; a replugged camera gets a new
  node and is enumerated again.
- **While recording:** ffmpeg also writes a 128x96 greyscale copy of every
  camera frame to one tmpfs file (atomically replaced); NIRUCLIP looks at it
  twice a second, and also reads the UVC privacy control when the camera has
  one.

A picture is reported as a **privacy image** when it is still (mean change
between frames half a second apart below 0.2 grey levels) and looks like a
symbol on black (90 % of the pixels at most 24, some above 140). It is
**frozen** when every frame is bit-identical. A dark room is never reported:
a real sensor, however dark, has noise, so its frames are never identical
and their mean change stays far above 0.2. **No frames** means the camera
stopped delivering for 6 seconds (only when loss recovery is off; see below). Problems and
recovery are notified once each, stored as `camera.status`/`camera.message`
in the session (`ok`, `checking`, `privacy`, `frozen`, `no-frames`, `busy`,
`missing`) and shown by `--status`, NIRUBAR (`● rec 00:12 · cam off`) and
NIRU Launcher.

### Camera recovery

A camera counts as **lost** when its device node disappears, ffmpeg logs a
camera input error (`VIDIOC_DQBUF`, "No such device", an error on the camera
input), no new camera frame reaches the live check for
`camera_stall_seconds` (default 2), the recording itself stops producing
frames for that long, or, camera-only, ffmpeg reaches the end of the camera
stream. The loss is notified at once, the current segment is closed (a
segment that ffmpeg could not finish is remuxed losslessly, an empty one is
removed), and then:

- **Screen with camera overlay:** a new segment records the screen without
  the camera right away. While it runs, NIRUCLIP looks for the camera every
  half second (the same explicit device, or for `auto` a camera with the
  same name and USB port). When it is back, a separate short probe must get
  frames from it first, so a camera that is present but silent never costs
  screen time; then a new segment with the camera starts and "Camera is
  back" is notified. After `camera_reconnect_seconds` (default 10) without
  it, NIRUCLIP says so and the recording continues screen-only.
- **Camera only:** there is nothing to record without the camera. NIRUCLIP
  waits up to `camera_reconnect_seconds` (the state stays `recording`,
  `camera.status` is `missing`);
  a returned camera continues the recording in a new segment, at the size of
  the first one (scaled and padded if the mode differs). Otherwise the
  recording is saved and the notification says why.

A camera that is lost more than three times within a minute is given up on
(overlay: screen-only from then on; camera-only: saved). All segments are
joined losslessly into one file on stop, as for pause and resume; the switch
itself is a jump of about 1-2 s. `camera_reconnect_seconds = 0` turns this
off (the 0.4.0 behaviour: the last frame stays and "no frames" is reported).

**Placeholder reopen.** When the pre-check or the live check sees the
firmware placeholder (privacy image) or a frozen picture, and the UVC privacy
control is not on, NIRUCLIP closes and reopens the camera, up to
`camera_reopen_attempts` times (default 2): first the same size in another
pixel format, then the nearest other full-rate size of the same aspect. In a
recording each reopen is a new segment. When a reopen gives a live picture
nothing is notified; when the attempts are used up, the 0.4.0 warning is
shown. The pre-check and the recording share the attempts; a picture that
stays live for a minute makes them available again. When
`camera_reopen_autosuspend` is true (default) and this user may write the
camera's USB `power/control` file, autosuspend is switched off ("on") for the
rest of the recording and restored afterwards; normally that file is
root-only, and NIRUCLIP only logs that it left it alone (it never uses sudo).

Every step is logged in the session as `camera_events` (time and text, the
last 40), shown by `--status` (last five) and printed on stderr.

`--check-camera` lists the cameras, the chosen modes and the privacy
control, checks for another user and looks at the picture for 2.5 s; it exits
1 when the camera is not usable. `--preview` opens a live window (ffplay)
showing the camera exactly as the overlay will look; it closes with q or Esc
and after two minutes.

`--full` and an overlay use the primary connected RandR output at its real X11
origin; `--screen OUTPUT` chooses another connected output. `--region` asks for
a rectangle with `slop`. `--window` records a selected static rectangle; it
does not follow a window that moves or resizes. `--webcam-only` does not need
a usable X11 screen geometry.

### Window content (`--window-id`)

`--window-id ID` (decimal or `0x` hex, as `xdotool` or `xwininfo` print it)
records the content of one X window instead of a part of the screen. It is
what NIRUPRES Talk mode uses to record the slides without the presenter view.

- The window is redirected with the X Composite extension (`Automatic`, so it
  still shows on screen exactly as before and no compositor is needed) and
  its off-screen pixmap is read with MIT-SHM (plain GetImage without it).
  The picture is the window's own, also while it is covered by other windows,
  on a hidden workspace, partly or wholly outside every screen, or with a
  presenter view on top of it. Its child windows (an embedded mpv) are part
  of it. Once a window is redirected its owner is asked to repaint with a
  synthetic Expose, so a window that was covered does not start with stale
  content.
- The X Damage extension tells NIRUCLIP when the window changed: a still slide
  is read once, not 30 times a second.
- A grabber thread follows the window and publishes the newest picture; a
  writer thread sends one raw `bgr0` frame every 1/30 s to ffmpeg through a
  FIFO in the state directory (`-f rawvideo -use_wallclock_as_timestamps 1`,
  a 32-packet queue). The frames carry wall-clock timestamps like x11grab,
  `-ts abs` (camera) and pulse, so window, camera and microphone share one
  clock. A busy X server only repeats the last picture; it never starves
  ffmpeg. Every ffmpeg segment (pause and resume, a camera reconnect) opens
  the FIFO again.
- The stream keeps the window's size at the start (rounded down to even
  values; the `share` and `small` presets scale it like a screen). A window
  that is resized later is fitted into that size, centred with black bars,
  so the recording never changes size halfway. A window that is unmapped
  keeps its last picture.
- When the window is destroyed (or the X connection breaks) the recording
  stops and is saved like after `--stop`, with the reason in the state file.
  If NIRUCLIP itself is killed, ffmpeg sees the end of the FIFO and finishes
  the file, which `--recover` then keeps.
- The optional state field `window` holds the window id, and
  `capture_started` the Unix time of the first recorded frame (the zero of the
  recording's timeline; `started` is when the countdown began). NIRUPRES
  measures its slide chapters from it.
- Only 24 and 32 bit windows (the usual TrueColor visuals) are supported; the
  root window is refused (use `--full`).

Cost at 1080p30 with software encoding (a still window, measured in Xvfb on
an i7-1165G7): the capture threads use about 6 to 10 % of one core, ffmpeg
about 135 % without and 156 % with a camera overlay; recording the same
screen with x11grab costs about 141 % and 197 %. A window whose content
changes every frame adds the X server's copy (about 10 %).

The `share` (up to 1080p) and `small` (up to 720p) presets avoid upscaling a
smaller screen. `quality` keeps the screen dimensions, rounded down to even
values. Camera-only capture is capped at 1920 pixels wide (1280 with `small`)
and keeps the camera aspect.

## Encoding

`--encoder auto` (or `encoder = "auto"` in `config.toml`) uses VAAPI
(`h264_vaapi`) when a render node `/dev/dri/renderD*` exists **and** a one-frame
synthetic probe encode succeeds within 3 seconds. The probe result is cached per
boot, ffmpeg binary and render node in
`${XDG_STATE_HOME}/niruclip/vaapi-probe.json`. VAAPI uses constant QP mapped
from the preset (`share` 25, `small` 30, `quality` 22). `software` always uses
`libx264 -preset veryfast` with the preset CRF (23/28/20). `vaapi` skips the
probe but still needs a render node; `NIRUCLIP_VAAPI_DEVICE` selects a node
explicitly.

Software encoding is the guaranteed fallback: when the hardware encoder stops
before the first frame, NIRUCLIP retries once in software, marks that node as
failed for the rest of the boot, and records `encoder` and `fallback` in the
state and the start notification. `--status` shows the encoder in use.

## Pause and resume

`niruclip --pause` closes the current ffmpeg segment cleanly and the state
becomes `paused`; no ffmpeg runs and the recorder sleeps without polling.
`niruclip --resume` starts a new segment with the same capture settings and
encoder. On stop the segments are joined losslessly with the concat demuxer
(stream copy, no re-encode); the join is validated for length before the
segment files are removed. If a join fails, or segments ended up with different
encoders after a VAAPI fallback, every segment is saved as its own file instead
(`NAME.mkv`, `NAME-2.mkv`, ...), so nothing is lost. A resume that cannot start
keeps and saves what was already recorded. The segment list is stored in
`session.json` (`segments`), so `--recover` joins them after a crash. `--stop`
works while paused.

## Output and recovery

The default destination is `~/Videos/NIRUCLIP-YYYY-MM-DD_HH-MM-SS.mkv`.
`NIRUCLIP_OUTPUT` changes the directory and `--output` selects a file or an
existing/created directory. Existing output and partial files are never
overwritten; a numeric suffix is chosen instead. MKV is written as `.part.mkv`
(in one-second clusters, so a killed ffmpeg loses at most about a second)
and renamed only after it contains a usable video stream.

- A controlled stop finalizes a valid partial as a normal saved recording.
- An unexpected encoder failure with a valid partial is `interrupted`: the
  partial is kept and `niruclip --recover` validates and restores it.
- A failed startup with no usable media is `failed`, not recoverable.
- If ffmpeg itself was killed (a power loss), the partial has no duration or
  index; `--recover` remuxes it losslessly (stream copy) and replaces the
  unfinished partial only after the copy validates.
- A crash leaves stale state; the next status/stop check does not signal a
  reused PID.

A recording is only announced as started after FFmpeg has produced its first
frame, and a source that never delivers frames fails clearly instead of leaving
a false "recording" state.

## State and status

State is stored at `${XDG_STATE_HOME:-$HOME/.local/state}/niruclip/session.json`
(`NIRUCLIP_STATE_DIR` overrides the directory) and published atomically with
schema version 1. NIRUBAR and NIRU Launcher read the same file and show the
active or paused recording, an interrupted recovery, or a failure. Since 0.5.0
the optional `camera_events` list records what the camera recovery did, and
since 0.6.0 the optional `mic` object the microphone in use (see
[Microphone selection](#microphone-selection)); no new states were added.

While recording, the state carries an optional `performance` object with
encoded frames, fps, dropped/duplicated frames and encoder speed.
`niruclip --status` shows the state, mode (with camera corner, audio and
preset), the microphone, recorded time (excluding pauses), size so far, encoder and fallback,
fps and the performance counters, a drop warning, the output path, the number of
segments and the reason. It warns when the captured stream is losing more than
2 % frames or duplicating more than 5 %; NIRUBAR shows the same warning.

Since 0.14 the optional `window`, `capture_started` and `camera_preview`
fields describe a window recording, the start of the timeline and the
camera preview (see [Window content](#window-content---window-id)).

`--status --json` prints the stored session plus the derived
`elapsed_seconds`, `size_bytes` and `drop_warning` fields (all optional).

## Audio

### Microphone selection

The microphone is resolved once, when the recording starts (before the
countdown), and only for `--audio mic` or `both`. NIRUCLIP lists the sources
with `ffmpeg -sources pulse` (the same Pulse connection the recording uses,
answered by PipeWire's pipewire-pulse; no `pactl` needed, two-second limit) and
picks, in order:

1. a source whose name is exactly the setting (a monitor's exact name too);
2. a microphone whose name or description equals it, ignoring case;
3. the first microphone whose description contains it, ignoring case;
4. the first microphone whose name contains it.

Sink monitors (`*.monitor`, "Monitor of …") are not microphones: they are
hidden by `--list-mics` and only match by exact name. Desktop audio stays
`@DEFAULT_MONITOR@`.

With no setting or `default` the recording opens `@DEFAULT_SOURCE@` exactly as
before 0.6.0; the name and description of the default are still recorded when
the listing worked. A chosen source is passed to ffmpeg's pulse input by name
for this recording only; the system default is not changed. Pause/resume
segments and the software retry reuse the resolved source.

**Missing microphone: fall back, do not stop.** If the setting matches no
source (unplugged) or the sources cannot be listed, the recording uses the
system default source, prints the reason, and notifies "Microphone "…" not
found; recording from the system default (…)". A recording is never refused
because of the microphone: losing the take is worse than recording the wrong
mic, and the notification arrives during the countdown. `--list-mics` exits
with status 1 when the sources cannot be listed.

`session.json` gets an optional `mic` object: `requested` (`default` or the
setting), `source` (what ffmpeg opened: a name or `@DEFAULT_SOURCE@`), `name`
and `description` when known, and `fallback` (the reason) when the requested
one was not used. `--status` prints `mic: <description> (<name>)`, with
", system default" when the default was used, and a warning line after a
fallback. A system default that is itself a monitor is noted on stderr.

### Inputs of a multichannel source

`--mic-channels N|N,M|all` (config `mic_channels`, top level or per profile,
precedence `--mic-channels`, profile, top level) picks inputs of the resolved
microphone: one input recorded as mono, or a pair as stereo (left, right).
Inputs are 1-based (input 1 is AUX0) and go up to 32. `all`, `default` or no
setting keeps the 0.6 behaviour.

Channel layouts come from `pw-dump` (`NIRUCLIP_PW_DUMP` overrides the command;
three-second limit): for each `Audio/Source*` node the negotiated `Format`,
else the first `EnumFormat`, the DSP `PortConfig`, or the `audio.channels` and
`audio.position` properties. `--list-mics` adds an indented line per
microphone, `N channels: AUX0 AUX1 ...`, and for sources with more than two
channels a hint for `--mic-channels`. `--list-mics --json` adds `channels`,
`channel_names` and `multichannel` (more than two channels) when known, for
menus that should show an input choice only for multichannel interfaces.
Without `pw-dump` the listing is as before.

How it records: the pulse input gets `-channels <count of the source>` and
ffmpeg runs with `PULSE_PROP=stream.dont-remix=true` (appended to an existing
`PULSE_PROP`), so PipeWire hands the channels over one to one instead of
mapping AUX positions onto FL/FR (without it, only AUX0 and AUX1 arrive and
the other inputs are silent). A `pan` filter keeps the chosen inputs
(`pan=mono|c0=c2` for input 3, `pan=stereo|c0=c0|c1=c1` for 1,2). With
`--audio both` a mono input is put on both sides before the mix. The property
applies to this ffmpeg process only; no node is created and no default or
link is changed. Since 0.7.0 the audio filters run as their own filter graph,
apart from the video graph (an audio chain in the video graph raised the
dropped/duplicated frame counters).

**Fallback, never refuse.** When the source has fewer inputs than requested,
its layout is unknown, `pw-dump` fails, or the chosen microphone is missing
(the system default is then used and the input choice is dropped), NIRUCLIP
prints and notifies "... so inputs N were not used; recording the microphone as
usual" and records as in 0.6.

**A source that disappears mid-recording.** As with a chosen microphone,
PipeWire moves the stream to another source and the recording continues and is
saved. With an input choice the chosen inputs are usually silent from then on
(the stream keeps its channel layout). A resume after the interface vanished
reopens the source by name, which PipeWire answers with the default source.

`session.json` `mic` gains optional `channels` (the source's count),
`inputs` (`3` or `1,2`), `input_names` (`["AUX2"]`) and `inputs_fallback`
(the reason). `--status` shows `mic: <description> (<name>), input 3 of 18
(AUX2) as mono` and a warning line after a fallback.

### Mixing

`--audio both` mixes the microphone and desktop audio at unity gain
(`amix normalize=0`, so neither source is attenuated) and then applies a peak
limiter (`alimiter=limit=0.95:level=0`). The limiter only engages when the sum of
both sources would clip; it adds no automatic gain.

## Sound only

`--audio-only` (mode `audio` in a profile) records no picture. The file is
Matroska audio, `NAME.mka` (while recording `NAME.part.mkv`), AAC 192 kb/s,
and pause, resume, recovery and the disk checks work as for video.

| `--audio` | Tracks, in order |
|---|---|
| `mic` | Voice (treated), Mic (raw) |
| `desktop` | Desktop |
| `both` | Mix (treated voice and desktop, peak limited), Mic (raw), Desktop |

The treatment is the editor's voice chain (high-pass at 80 Hz, light noise
reduction, de-essing and a gentle compressor); `--voice off` or `voice = false`
records the microphone as it is. A camera choice is ignored.

## Input tracking and on-screen overlays

Screen recordings (not `--window-id`) start a small input thread: XInput 2
raw events on the root window for buttons and keys (all devices), and the
pointer read 20 times a second. It costs well under one per cent of a core.

`NAME.input.json` is written beside the saved recording (schema 1):

```json
{"schema":1,"video":[1920,1080],"fps":30,
 "cursor":[[0.001,960,540],[2.428,400,300]],
 "clicks":[[2.707,400,300,1]],
 "keys":[[3.025,"Ctrl+S"]]}
```

Times are seconds on the recording's timeline (a pause is left out, and a
click while paused is not kept); positions are pixels of the recorded
picture, so a region or a scaled preset is already accounted for. `keys` is
present only with `--show-keys` and holds what was shown. `--no-input-track`
or `track_input = false` writes no file.

`--show-keys` draws a rounded pill at the bottom centre in the NIRUX theme
(background, text and an accent line). `shortcuts` shows combinations with
Ctrl, Alt or Super, and Enter, Tab, Escape, Backspace, Delete, the arrows and
function keys; plain typing is never shown. `all` shows typing as text. A
key repeated within a second becomes `×N`; the pill fades after 1.8 s.
`--show-clicks` draws a ring for 380 ms at each click: the accent colour for
the left and middle button, the warning colour for the right. Both overlays
are override-redirect windows with an empty input shape, so clicks go
through them.

`--zoom-clicks` runs `niruclip edit --export NAME.mkv --auto-zoom --format
mp4 --output NAME-zoom.mp4 --notify` at low priority after saving; the
recording itself is never changed.

## Drawing on the screen

`niruclip --annotate [on|off|toggle]` (Super+Alt+A while a screen recording
runs; `annotate_key` changes or turns off the key) covers the screen with a
transparent window whose shape is the drawing itself, so only the strokes
are drawn over the desktop and recorded.

| Key | Action |
|---|---|
| drag | draw with the current tool |
| 1 to 6 | accent, error, warning, success, white, black |
| P, A, R, E | pen, arrow, rectangle, ellipse |
| + / - | wider / thinner |
| Z, right click | undo |
| C | clear |
| Esc | keep the drawing, give the mouse and keyboard back |
| Q | clear and close |

While drawing, NIRUCLIP holds the pointer and keyboard; after Esc the
drawing stays and input goes to the desktop again. Super+Alt+A or
`--annotate` toggles back to drawing. The layer is closed when the
recording that opened it stops. Its pid is in
`$XDG_RUNTIME_DIR/niruclip-annotate.pid`.

## Replay buffer

`niruclip --replay start` runs one ffmpeg that writes the screen (scaled to
the share preset) as two-second MPEG-TS pieces in a ring,
`$XDG_CACHE_HOME/niruclip/replay-PID/`, with ceil(seconds / 2) + 3 pieces
(VAAPI when it works, else x264 ultrafast; AAC for the sound). A forced key
frame every two seconds makes each piece start cleanly.

`--replay save`, SIGUSR1 or Super+Alt+Print (`replay_key`) copies the newest
pieces, joins them without encoding and writes
`NIRUCLIP-replay-YYYY-MM-DD_HH-MM-SS.mkv` in the output directory, a little
longer than the chosen length. `--replay stop` (or SIGTERM) ends it and
removes the ring. `--replay status` prints whether it runs; the state is in
`$XDG_STATE_HOME/niruclip/replay.json`. A replay buffer and a recording can
run at the same time; they are separate captures.

## Background blur

`--blur-background FILE` (and `--camera-blur` after a recording) writes
`NAME-blur.mp4`. The person mask comes from MediaPipe Selfie Segmentation
(landscape, 256x144, Apache 2.0, about 250 KB), built into the program and
run by NIRUCLIP's own small interpreter on the CPU (about 35 ms a mask on one
core; a mask every other frame, smoothed over time). The masks are written as
a small lossless video, then ffmpeg blends a blurred copy of the picture
behind the person (`gblur` and `maskedmerge`) and the camera is put back in
its corner as recorded.

A recording with the camera on its own track gets only the camera blurred;
any other file is treated as a camera picture and blurred whole.
`--camera-blur` puts the camera on its own track when it would otherwise be
burned into the picture, so the blurred copy can be made; the `.mkv` then
has the clean screen and the camera track, as with
`--camera-track separate`. The blur is not applied live while recording.

## Disk space

Before a recording starts, and every 30 seconds while recording (one `statvfs`
call in the recorder loop, no extra process), NIRUCLIP checks the free space in
the output directory. Below 2 GB it warns once with a notification. Below 500 MB
it does not start, or stops a running recording cleanly with a "disk almost
full" notification; the file is finalized and validated like a normal stop, and
the reason is kept in the state. `NIRUCLIP_TEST_FREE_BYTES_FILE` and
`NIRUCLIP_TEST_DISK_INTERVAL_MS` are test hooks for `tests/lifecycle.sh`.

## Export and share

`--export mp4` writes `NAME.mp4` next to the last saved recording (or
`--input FILE`): a lossless remux with `+faststart` when there is no trim,
so it is instant and plays in browsers and chat apps. `--from` and `--to`
(seconds) trim, which re-encodes so the cut is frame-accurate. `--export gif`
makes a 12 fps GIF up to 720 pixels wide with an optimised palette, at most
the first 30 seconds unless `--to` says otherwise. The MKV is never changed
and existing files are never overwritten. `--share` exports the MP4 and opens
NIRU Share (`nirulauncher --share`) with it. A recording with the camera on
its own track is exported with the camera put back in its corner, as it was
recorded.

## Editor

The editor (`niruclip edit`) keeps a project as JSON in a `.niruclip`
file. Schema 5 adds keyframes, freeze frames, backwards and steadied clips,
colour looks, green screen and film shapes. Every new field is optional,
has a default and is left out of the file while it is unused, so a schema 4
project opens unchanged and saves as small as before.

### Keyframes

A clip's `motion` holds the fixed values (`zoom` 1 to 8, `x` and `y` the
centre of the picture in percent of the source, `opacity` 0 to 1) and lists
of keys per property: `zoom_keys`, `x_keys`, `y_keys`, `opacity_keys` and
`volume_keys` (0 to 2, that is 0 to 200 %). A key is
`{"at": SOURCE_SECONDS, "v": VALUE, "ease": E}`. Keys are placed in source
time, so they follow cuts, trims and moves like markers; on a backwards
clip the curve runs the other way. With keys, the property follows them;
before the first and after the last key it holds that key's value.

`ease` says how the value moves to the next key, with `u` running 0 to 1
between them:

| ease | name | curve |
|---|---|---|
| 0 | ease in and out (default) | `u*u*(3-2*u)` |
| 1 | linear | `u` |
| 2 | ease in | `u*u` |
| 3 | ease out | `u*(2-u)` |
| 4 | hold | the value stays until the next key |

The export turns a curve into one nested ffmpeg expression,
`if(lt(T,t1),v0,if(lt(T,t2),v1+(v2-v1)*EASE(u),...))` with
`u = (T-t1)/(t2-t1)`; segments that do not change fold to constants. The
variable is the one each filter has: zoom and position go to `zoompan`
(`z`, `x`, `y` in `it`, the input time), framing crops use `crop` with `t`,
volume uses `volume='EXPR':eval=frame` with `t`. Opacity is a black plate
made from a 2x2 picture scaled up, whose alpha follows the curve, laid over
the clip: no per-pixel expression over the full frame. All of these exist
in ffmpeg 4.4 and later.

### Freeze frames and backwards clips

A freeze frame is a clip with `hold` (seconds) above 0: it shows the frame
at `start` (`trim=end_frame=1` and `tpad=stop_mode=clone`) and has no
sound. A clip with `reverse` plays from `end` back to `start`: the source
is read as inputs of at most 2 seconds each, each one turned with
`reverse` and `areverse`, then joined with `concat`, which keeps the memory
ffmpeg needs small. Up to 120 seconds of source can play backwards.

The live preview plays both from small copies made in the background in
`~/.cache/niruclip/live/`.

### Stabilisation

`stabilise` is 0 (off), 1 (light) or 2 (strong). When ffmpeg has vidstab
(`vidstabdetect`, checked once; `NIRUCLIP_VIDSTAB=0` pretends it has not),
the export first runs `vidstabdetect` over the clip as a step of its own
(with its share of the progress bar) into
`~/.cache/niruclip/stab/KEY-START-END-LEVEL.trf`, written under a
temporary name and renamed when complete, and then
`vidstabtransform` with smoothing 15 (light) or 30 (strong), `optzoom=1`
and bicubic interpolation. A later export of the same part reuses the file.
Without vidstab, `deshake` (search range 32 or 64, mirrored edges) is used
in one pass.

### Colour looks

`effects.look` picks a built-in look (warm, cool, teal and orange, film,
vintage, high contrast, black and white; colorbalance, curves and hue) or 8,
a 3D LUT from `effects.lut` (`lut3d`, `.cube`). `effects.look_strength`
(0 to 1) blends the look over the untouched picture. A LUT file that is
missing is left out of the export and shown as missing in the panel.

### Green screen

A clip's picture in picture has `key` (0 off, 1 green `0x00b140`, 2 blue
`0x0047bb`, 3 the colour picked from the edges of the picture,
`key_colour`), `key_similarity` and `key_blend`. `chromakey` makes a mask
that is multiplied into the shape's alpha (rounded, circle), so the shape,
border and shadow still apply.

### Film shape and framing

The project's `aspect` is 0 (as the first clip), 1 16:9, 2 9:16, 3 1:1 or
4 4:5. The export height choice sets the short side: 1080p makes 1920x1080,
1080x1920, 1080x1080 or 1080x1350. A clip's `frame` is 0 automatic (fill in
a film of its own shape, as before otherwise), 1 fill (scaled to cover and
cropped, the crop centred on Position X and Y, keyframes too), 2 fit on a
blurred, darkened copy of the picture, or 3 fit with black bars.

### Editing copies

A video larger than 2560x1440 gets a 720p H.264 copy (ultrafast, a key
frame every 15 frames, sound copied in) in
`~/.cache/niruclip/proxy/KEY-720.mkv`, made in the background with its
progress in the media list. Only the live preview uses it; P and the export
read the original.

### Auto zoom and the click file

`niruclip edit --export FILE --auto-zoom [--zoom LEVEL] [--format F]
[--output OUT] [--notify]` takes a project or a recording. A recording
becomes a one-clip project (the camera on its own track is put back where
it was recorded). Every recording in it with a click file gets zoom and
position keys; LEVEL is 1.1 to 4 (default 1.8). Without a click file it
says so and exits with status 1 without writing anything. The output is
named `NAME-zoom.EXT` beside the source unless `--output` says otherwise,
and never overwrites a file. `--notify` sends a notification ("Saved PATH"
or the error) at the end, unless `NIRUCLIP_NOTIFY=0`.

The click file is `NAME.input.json` beside `NAME.mkv`:

```json
{"schema": 1, "video": [1920, 1080], "fps": 30,
 "cursor": [[0.00, 812, 440], [0.05, 815, 441]],
 "clicks": [[2.31, 900, 515, 1]]}
```

`t` is seconds on the recording's own timeline (pauses removed), `x` and
`y` are pixels of the recorded picture (clamped when outside), the pointer
is sampled about 20 times a second and the last click field is the button
(1, 2 or 3). Unknown fields are ignored. Clicks less than 2.5 seconds apart
form one zoom: it starts gliding in 0.15 s before the first click and takes
0.7 s, follows the pointer (smoothed, a key every 0.5 s, ease in and out)
and glides out 1.5 s after the last click. In the editor the same is G
(1.8 times) or Auto zoom in the panel.

## Video tools

`niruclip tool NAME FILE... [OPTIONS]` runs one job; `niruclip tools
[FILE...]` (or `niruclip tool` alone) opens the window. `niruclip tool --help`
and `niruclip tool NAME --help` print the options.

| Tool | Options | Without re-encoding when |
|---|---|---|
| `trim` | `--from T --to T [--exact]` | always, unless `--exact` (then only the edges up to the nearest keyframes) |
| `compress` | `--size N[K\|M\|G] \| --quality high\|medium\|low`, `[--height H]` | never |
| `convert` | `--to FORMAT` (or `--to-format`): mp4, mkv, webm, mov, gif, mp3, m4a, wav, flac, opus | per stream, when it fits the container |
| `audio` | `[--format copy\|m4a\|mp3\|wav\|flac\|opus]` | `copy` (the default) |
| `rotate` | `--by 90\|180\|270\|auto`, `[--flip h\|v]`, `[--bake]` | without `--bake` and `auto` |
| `gif` | `[--width 480] [--fps 15]` | never |
| `merge` | `FILE FILE [FILE...]` | the files share codecs, size, rate and sound layout |
| `speed` | `--factor 0.25..4`, `[--mute]` | never |

Common options: `-o`/`--output PATH` (a folder, or a file name that does not
exist yet), `--from T` and `--to T` (seconds or `[hh:]mm:ss[.ms]`, for trim,
compress, convert, audio, gif and speed), `--json` (progress as
`{"progress":F,"stage":S}` lines and the end as
`{"done":true,"output":P,"note":N}` or `{"error":E}`),
`--notify` (a desktop notification at the end) and `--progress-file FILE`
(the job's state as one JSON object, rewritten atomically: `pid`, `tool`,
`title`, `inputs`, `output`, `fraction`, `stage`, `state` = running, done,
failed or cancelled, `message`, `started`, `updated`).

Details:

- **Names**: the result goes next to the first source (or the Videos folder
  when that folder cannot be written) as `NAME-trim`, `-NNMB`, `-high`,
  `-medium`, `-small`, `-converted`, `-rotated`, `-merged` or `-2x` with the
  new extension. A name in use gets `-2`, `-3`, ... The source is never a
  target. The job writes `.NAME.PID.part` and links it into place only when
  complete, so an existing file is never replaced, even in a race.
- **Trim**: the lossless cut starts at the keyframe at or before `--from`
  and the note says where the result really starts. `--exact` encodes the
  head (from the cut to the next keyframe) and the tail (from the last
  keyframe before `--to`) with libx264 in the source's pixel format and
  profile, copies the middle, joins the pieces and re-encodes only the
  sound. The result is checked (frame count within 2.5 frames, a clean
  decode); if the check fails or the codec is not H.264, the whole part is
  re-encoded.
- **Compress to a size**: 6 % is kept for the container, the sound gets 64
  to 128 kbit/s, two libx264 passes follow and a result over the size is
  encoded once more (up to three times) a little smaller. When the bits per
  pixel get too few, the picture is scaled down (1080p, 720p, 540p, 480p,
  360p). A part that already fits gets 80 % of the source's own rate.
- **Rotate**: lossless sets the display matrix (`-display_rotation` on
  ffmpeg 6 and newer, the `rotate` tag on older ffmpeg) and checks that it
  stuck; a flip needs ffmpeg 6 or `--bake`. Baking clears the stored turn.
  Matroska and WebM keep no turn, so those become MP4 when the codecs fit.
- **Merge**: a mismatch is named in the note (for example `other.mp4 is
  640×480`); the re-encode scales and pads to the first file's size and
  rate, and adds silence for a file without sound.
- **Cancel**: SIGINT, SIGTERM and SIGHUP stop ffmpeg, remove the `.part`
  file and exit 1 with the state `cancelled`.

The window keeps its jobs' progress files in
`$XDG_RUNTIME_DIR/niruclip-tools/` and lists them, also those of an earlier
window; finished jobs are forgotten after a day. Each job is a `niruclip
tool ... --notify --progress-file F` process in a session of its own, so it
continues when the window closes. The window's class is `niruclip-tools`.
`NIRUCLIP_TOOL_DEBUG=1` prints every ffmpeg command line.

## Exit codes

- `0`: recording saved, countdown cancelled by an explicit stop, or a
  profile/status operation succeeded.
- `1`: capture failed, a controlled stop left only an interrupted partial, or no
  active session was available to stop.
- Usage problems are reported on stderr with a non-zero status
  (`niruclip tool`: 2).

## Environment overrides

| Variable | Purpose |
|---|---|
| `NIRUCLIP_OUTPUT` | Output directory |
| `NIRUCLIP_CONFIG` | Configuration file instead of `~/.config/niruclip/config.toml` |
| `NIRUCLIP_STATE_DIR` | State directory |
| `NIRUCLIP_CAMERA` | Camera device (default: the first non-infrared capture camera) |
| `NIRUCLIP_VAAPI_DEVICE` | VAAPI render node |
| `NIRUCLIP_NOTIFY=0` | Disable notifications (and the record sounds, and `edit --export --notify`) |
| `NIRUCLIP_VIDSTAB=0` | The editor stabilises with deshake even when ffmpeg has vidstab |
| `NIRUCLIP_SOUND=0` | Do not ask NIRUNOTIFY for the `record-start` / `record-stop` sounds |
| `NIRUCLIP_FFMPEG`, `NIRUCLIP_FFPROBE`, `NIRUCLIP_FFPLAY`, `NIRUCLIP_SLOP`, `NIRUCLIP_XRANDR`, `NIRUCLIP_V4L2CTL`, `NIRUCLIP_NOTIFY_SEND`, `NIRUCLIP_LAUNCHER` | Alternative helper programs (used by the tests) |
| `NIRUCLIP_CAMERA_MODES`, `NIRUCLIP_TEST_CAMERA_BUSY`, `NIRUCLIP_TEST_PRIVACY`, `NIRUCLIP_PROBE_DIR`, `NIRUCLIP_DEV_DIR` | Test hooks for camera modes, a busy camera, the privacy control, the live-check directory and the device directory |
| `NIRUCLIP_TEST_CAMERA_FORMAT`, `NIRUCLIP_TEST_CAMERA_PROTOCOL`, `NIRUCLIP_SYSFS` | Test hooks: read the "camera" with another ffmpeg demuxer and protocol (a file or socket stand-in that can be removed to simulate an unplug), and a fake sysfs tree for USB power control |
