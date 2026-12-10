# ormancy-deck

A minimal, filesystem-first TUI music player for Linux. Point it at a directory;
it recursively discovers audio, exposes metadata and physical directories,
and uses libmpv for playback.

## Requirements

- Rust toolchain
- libmpv development files and pkg-config:
  - Void Linux: `doas xbps-install -S mpv-devel pkg-config`
  - Debian/Ubuntu: `sudo apt install libmpv-dev pkg-config`
- PipeWire and FFTW3 development files, a C compiler, and libclang (used by
  the PipeWire bindings at build time). For example, Debian/Ubuntu:
  `sudo apt install libpipewire-0.3-dev libspa-0.2-dev libfftw3-dev libclang-dev`.
- A running PipeWire server is needed for the spectrum. Playback can fall back
  to other outputs; the spectrum then reports why it is unavailable.
  The `cava` executable is no longer required.

## Run

```sh
cargo run -- ~/Music
```

After the first run, the directory is optional and the last successfully scanned
root is used:

```sh
cargo run
```

An explicit directory always overrides the saved one. The selected root is scanned at startup and can be refreshed while running. Supported extensions are MP3,
FLAC, Ogg Vorbis, Opus, M4A, AAC, and WAV. `All music` contains the whole tree.
The Folders panel exposes every directory level with supported audio in its
subtree. Selecting a folder shows its tracks recursively; the player never
creates, moves, or reorganizes music files.

Artist, album artist, title, album, disc/track number, compilation flag, and
duration are read from audio metadata. Unchanged files use an SQLite cache.
Missing titles fall back to the filename; missing artist/album fields remain
blank in the model and are displayed as `—`. Embedded cover art is never read.

## Keys

| Key | Action |
| --- | --- |
| `Tab` / `Shift-Tab` | Switch between Folders, tracks, and Queue |
| `j` / `k`, `↓` / `↑` | Move in the focused panel |
| `Enter` | Activate a folder; in Tracks play the selected track without changing Queue; in Queue play the selected entry |
| `a` | Append the selected track or complete selected folder to Queue |
| `d` | Remove the selected Queue item |
| `J` / `K` | Move the selected Queue item down/up |
| `z` | Toggle shuffle |
| `c` | Cycle repeat off/track/queue |
| `Space` | Pause/resume |
| `h` / `l` | Seek backward/forward 5 seconds |
| `p` / `n` | Restart after 3 seconds, otherwise previous / next queue entry |
| `-` / `+` | Decrease/increase volume by 5% |
| `/` | Live AND filter with `artist:`, `album:`, `path:` and quoted values |
| `:` | Open command palette (`Tab` completes commands and arguments) |
| `s` / `S` | Open sort selector / reverse sort direction |
| `r` / `R` | Rescan the active folder / the complete music tree |
| `w` | Show scan, playlist, persistence, and visualizer warnings |
| `P` | Open playlist manager |
| `Ctrl+L` | Clear the filter |
| `?` | Show in-app help and marker legend |
| `q` | Quit |

## Catalog and playlists

The catalog is watched for filesystem changes; bursts are debounced and reconciled
through the metadata cache. Initial scanning and manual rescans run in a background
worker, report progress in the Tracks title, and never mutate the independent
playback queue snapshot already in use. Enter in Tracks never changes Queue. If the file is already queued it plays the
current matching entry, or otherwise the first matching entry. If absent, it
plays as a single track outside Queue. Only `a` appends tracks.
For a single track, EOF stops playback (repeat track repeats it); repeat queue
does not start Queue. Next returns to the current Queue entry, or the first if
none is current. Previous restarts after three seconds; otherwise it returns to
Queue. Returning to an empty Queue stops playback. Manual navigation preserves
pause. Queue edits do not interrupt a single track. Its state and position are
saved separately and restored paused. Loading a playlist stops either mode.
A completed queue is retained so
`Previous` can resume its last track.
Volume is observed through libmpv, so changes made by another mpv client are reflected
by the same short notification as the `-`/`+` bindings.
libmpv is initialized without user config, scripts, or input bindings.
Video output and embedded cover-art display are disabled; playback is audio-only.
Track markers distinguish the currently playing track (`▶`, or `Ⅱ` while paused)
and the selected row (`>`). The dim number beside the marker is the one-based
position in the current folder view after filtering and sorting. At widths of
110 columns and above, Folders, Tracks, and Queue are shown together, with the
Cava spectrum below Tracks and Queue. Below 110 columns the focused panel fills
the available space and Cava spans the terminal width. The spectrum is bound to
the unique PipeWire node created by this ormancy-deck process, so audio from
other applications is not mixed into it. If mpv selects PulseAudio, ALSA, or
another output, playback continues and the panel shows that PipeWire is required.
Capture and DSP stop when the panel is disabled or hidden in a terminal shorter
than 17 rows, unless a spectrum socket client is connected. libmpv prefers
PipeWire and retains automatic fallback to other audio outputs.

Shuffle visits every Queue item once per cycle. `Previous` follows the actual
shuffle history, and `Next` walks that history forward before choosing another
random item. Repeat track applies on EOF only; manual navigation still moves
through Queue. Repeat queue starts a new sequential or shuffled cycle at the end.
Duplicate files are independent Queue items and each participates in shuffle.

JSON playlists live in
`$XDG_CONFIG_HOME/ormancy-deck/playlists/*.json` (or the `~/.config` fallback):

```json
{"version":1,"name":"Night drive","tracks":["Albums/song.flac"]}
```

Paths must be UTF-8 and relative to the active music root. Order and duplicates
are preserved. Same-filesystem renames are resolved through filesystem identity.
Use `:playlist night-drive` (the JSON filename without `.json`) to replace Queue
without starting playback. Missing entries are skipped and reported as warnings.
If `playlists/` does not exist, the legacy `collections/` directory is read with
a migration warning; files are never moved automatically.

Open `:playlists` or press `P` to manage playlists. In the list, `Enter` previews
a document, `l` loads it, `n` saves Queue as a new playlist, and `s` saves Queue
to the explicitly named target shown below the actions. Confirmations name the
saved playlist. `:queue save` and `:queue save-as NAME` provide the same operations.

The preview contains only actions on the opened document: `r` renames it, `d`
removes an entry, `b` relinks a path, and `B` binds the root. These edits save
immediately, as labelled. Saving Queue is available only after returning to the
list; opening A never redirects a save from a Queue bound to B. `R` reloads the
list and `Esc` goes back. Loading stops playback; saving and renaming do not.

Replacing or clearing an unsaved nonempty Queue asks to save and continue,
replace/clear, or cancel. A manual, unbound Queue is unsaved until saved as a
playlist. Saving it from the confirmation asks for a name; cancellation or a write
error preserves Queue and playback. Empty or unchanged saved queues can be replaced
immediately. Clear removes the playlist binding and leaves a separately playing
single track uninterrupted. Shuffle, playback position and navigation are not edits.

`:queue shuffle-tracks` replaces Queue with the visible Tracks (current folder and
filter), detaches its playlist binding, enables shuffle, and starts a random entry.
It uses the same replacement confirmation and preserves repeat mode. An empty or
invalid filtered view leaves Queue untouched. Subsequent catalog changes do not
rebuild this independent queue.

Search previews edits live: Enter applies a valid query, Esc restores the last
applied query, and Ctrl+L or `:filter-clear` clears it. Invalid queries remain in
the editor. Command errors keep the palette and input open; Up/Down selects a
suggestion and Tab inserts the selected suggestion.

Contextual hints and help show the effective key bindings. On terminals below
110 columns, opening a folder moves focus to Tracks. Selected and playing rows
have separate markers; Active identifies panel focus even in monochrome. Track,
pause state and playback source remain visible while notifications appear below.
In dialogs use Esc Back/Cancel. `q` exits only on the main screen and remains text
inside editors; Ctrl+C exits from every context. Local dialog navigation keys are
fixed and labelled separately from configurable main-screen bindings.

New playlists use version 2 with UUIDs independent of names, a music-root binding,
and per-entry IDs, paths, filesystem identities and optional SHA-256 hashes.
Version 1 remains readable and migrates on explicit save. Names may contain spaces
and Unicode. Renaming preserves both the playlist ID and filename.

Missing entries remain in the document and are skipped during playback. Saving
Queue preserves them before their next surviving original neighbor, or at the end
if none remains. Remove them explicitly from the preview. Queue shuffle and
playback history do not reorder the document. Unsaved Queue changes and their
playlist binding survive restart; playlist files change only on explicit save.

Opening or loading a playlist hashes its files in a cancellable background worker.
Known filesystem identities resolve local renames; saved whole-file SHA-256 hashes
resolve exact copies within the current catalog, including transfers between disks.
Ambiguous copies need manual relinking. Hashes learned in the background are
persisted by saving Queue from the list or `:queue save`; moves before initial hashing, simultaneous tag changes
and cross-disk moves, or transcoding can require manual relinking. The metadata
cache is not required for version 2 recovery. A replacement file at an old path is
not silently accepted when its saved identity differs.

Writes use an advisory writer lock, a synced temporary file and atomic replacement.
External edits or deletion block saving over the original; reload the document or
create a new playlist from Queue. Incomplete catalogs disable playlist editing.
Run `python3 scripts/playlist_smoke.py` after a release build for the TUI regression.

## Saved settings and session

Global settings are stored in `$XDG_CONFIG_HOME/ormancy-deck/config.toml`, or
`~/.config/ormancy-deck/config.toml` when `XDG_CONFIG_HOME` is unset. The file
contains the last music directory, volume, sort key, and sort direction.

Key bindings can be overridden per action. Invalid entries fall back only for
that action and are reported in the warnings overlay:

```toml
[keys]
quit = ["q", "ctrl+c"]
next_track = ["n"]
volume_up = ["+", "="]
```

Conflicts are scoped to the normal input context; filter and overlay controls
keep their own bindings.

The command palette uses the same actions as keyboard bindings. `:play` resumes
and `:pause` pauses idempotently; `:activate` performs the focus-dependent Enter
action. Other commands include `:next`, `:previous`, `:volume 50`, `:shuffle on`,
`:repeat queue`, `:playlist ID`, `:rescan all`, `:filter QUERY`, `:sort album`,
`:queue clear`, `:help`, and `:quit`. Panels can be changed at runtime with
`:panel folders|cava|queue on|off|toggle`.

Filtering derives an in-memory Unicode search key using NFKC normalization and
full case folding. Displayed metadata and filesystem paths are never rewritten.

Themes use semantic roles and support `default`, `dark`, `light`, and `mono`
presets. Colors accept ANSI names, `indexed:N`, or `#RRGGBB`; RGB degrades to the
256-color cube when `COLORTERM` does not advertise truecolor. `NO_COLOR` forces
the marker- and modifier-based mono theme in automatic mode. `TERM=dumb` is also
treated as colorless. An explicit interface mode can override detection:

```toml
[interface]
color = "auto" # auto, always, or never
show_folders = true
show_cava = true
show_queue = true
```

Panel visibility is saved globally. Tracks is always visible; hiding the focused
Folders or Queue panel moves focus to Tracks. Optional custom bindings can use
the `toggle_folders`, `toggle_cava`, and `toggle_queue` action names under
`[keys]`; none has a default key.

```toml
[theme]
preset = "dark"
primary = "cyan"
playing = "green"
warning = "yellow"
error = "red"
selection_fg = "black"
selection_bg = "#00bcd4"
```

Per-directory UI and playback sessions are stored in
`$XDG_STATE_HOME/ormancy-deck/state.toml`, or
`~/.local/state/ormancy-deck/state.toml`. The active folder, cursors, queue,
current track, and playback position are restored after the initial scan. A
restored track is always paused until `Space` is pressed.

Missing queue entries are skipped. Files renamed or moved on the same Linux
filesystem are recognized by filesystem identity; a move to another filesystem
is treated as removal. If the current track is gone, the next surviving queue
entry is selected, falling back to the previous entry at the end of the queue.
State is written atomically, with playback position updates limited to once every
five seconds and a final save on normal shutdown.

The disposable metadata cache is stored at
`$XDG_CACHE_HOME/ormancy-deck/metadata.sqlite3`, or
`~/.cache/ormancy-deck/metadata.sqlite3`. Filesystem data remains authoritative;
cache failures fall back to uncached scanning.

## Now-playing socket

```sh
ormancy-deck --now-playing-socket /run/user/$(id -u)/ormancy-now.sock ~/Music
```

The optional read-only Unix socket publishes one complete JSON object per line.
It is disabled by default, can run alongside `--spectrum-socket`, and accepts no
playback commands. Parent directories must exist; an existing path is never
removed on startup. Each player instance needs its own path. Socket permissions
are `0600`; shutdown removes only the endpoint created by that instance.

```json
{"version":1,"type":"now_playing","state":"playing","playback_id":42,"track":{"path":"/music/album/song.flac","title":"Song","artist":"Artist","album":"Album"},"position_ms":12450,"duration_ms":213000}
```

| Field | Meaning |
| --- | --- |
| `version`, `type` | Protocol `1`, message type `now_playing`. |
| `state` | `loading`, `playing`, `paused` or `stopped`. |
| `playback_id` | Process-local ID for each load request, including repeats of the same file. Pause/seek preserve it; gaps are allowed. IDs from different player runs must not be compared. |
| `track` | Absolute path and nullable title/artist/album tags from libmpv. Missing title is null rather than a filename fallback. During loading only the path is known. |
| `position_ms`, `duration_ms` | Nonnegative integer milliseconds, rounded down. Unknown/invalid values are null. Position is observed playback time, never a planned seek target. |

In `loading`, both times and unobserved tags are null. In `stopped`, track, ID and
both times are null. Queue and standalone playback use the same contract. Restored
sessions load normally and then become paused. EOF/terminal failure stops the
snapshot; a replacement may go directly to loading the next file.

New subscribers immediately receive the latest snapshot. State/confirmed seek
changes publish without the 100 ms position throttle; changed playback positions
publish approximately every 100 ms. Unchanged paused/stopped states have no
heartbeat. A slow client can miss intermediate snapshots, including loading, and
gets the latest available complete snapshot after its pending line is finished.
There are at most 16 clients; a stalled writer is dropped after five seconds
without progress. Subscribers may shut down their write half.

On disconnect, clear the displayed state immediately and wait for a new snapshot
after reconnecting. A final stopped message on application exit is best-effort;
EOF is authoritative. Minimal Python consumer (`path` is the socket pathname):

```python
import json, socket, time
state = None
while True:
    try:
        with socket.socket(socket.AF_UNIX) as connection:
            connection.connect(path)
            with connection.makefile("r", encoding="utf-8") as lines:
                for line in lines:
                    state = json.loads(line)
                    render(state)  # Your integration's display function.
    except (OSError, ValueError):
        pass
    finally:
        state = None
        render(state)  # Clear stale information on EOF/error.
    time.sleep(1)
```

Run `python3 scripts/now_playing_smoke.py` after a release build for a real libmpv
lifecycle/metadata/reconnect check with both sockets enabled. Integrations remain
independent companion programs; no external service dependencies are added.

## Reliability and contributor checks

A partial or inaccessible initial scan starts a temporary session, labelled
`Temporary session — changes not saved`. Browsing and playback remain available;
the saved queue is protected from replacement. After a successful full rescan,
temporary playback stops and the saved queue and position are restored, paused.
Later partial rescans retain catalog entries that could not be checked.

Next, Previous, and removing the current queue entry preserve pause. Enter on a
track starts playback. Absolute `:play` and `:pause` commands update the backend
even when its observed state has not caught up. Failed queue entries are tried
at most once during recovery, including with repeat queue enabled.

Help and warnings support `j/k` or arrow-key scrolling. `q` quits from help,
warnings, and sort selection; Ctrl+C quits from every input context. SIGTERM,
SIGINT, and SIGHUP use normal shutdown and restore terminal settings. Invalid
persistent files are backed up as `ormancy-recovery-*.toml` beside the original
before defaults replace them; backup failure prevents replacement.

Run contributor checks with:

```sh
cargo test
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
python3 -m unittest discover -s scripts -p 'test_*.py'
python3 scripts/regression.py
```

The Rust suite includes real libmpv event tests using null audio, without an
active audio server. The Linux PTY script checks permission-loss recovery and
signal shutdown in isolated temporary XDG directories. Run it as an ordinary
user so filesystem permission tests are meaningful. To compare five 15-second
CPU samples on a generated 10,000-file catalog and queue, add
`--baseline /path/to/previous/release/binary`. PipeWire/Cava and physical-device
checks remain separate manual integration checks.

The PTY suite also checks help scrolling across terminal resizes, modal Quit,
Ctrl+C in editors, and filter correction through keyboard input and the command
palette. It checks decoded ANSI screen contents with deadlines. Add
`--snapshots verification` to save text captures of the Unicode folder panel
and scrolled help at 80×12 and 40×12.


## Spectrum socket

```sh
cargo run -- --spectrum-socket /run/user/$(id -u)/ormancy-spectrum.sock ~/Music
```

The optional Unix socket publishes read-only JSON Lines, not playback commands.
It is disabled unless `--spectrum-socket PATH` is supplied. Its parent directory
must exist. The endpoint has mode 0600; an existing path is never replaced.
Separate player instances must use separate socket paths. Only the endpoint
created by this process is removed at shutdown.

Every complete line contains `version: 1`, `type: "spectrum"`, `sequence`,
`generation`, `timestamp_us`, `state`, and `levels` (128 integers from 0 to 1000).
`timestamp_us` is monotonic microseconds since the spectrum service started.
States are `idle`, `waiting`, `running`, `paused`, and `unavailable`; an optional
`message` explains a failure. Source reconnection/reset changes `generation`.
A new subscriber immediately gets the latest snapshot. Up to 30 frames/second
follow; clients must accept gaps in sequence numbers. The limit is 16 clients;
a client making no write progress for five seconds is disconnected.

The shared producer targets only this player's PipeWire output node. Captured
48 kHz stereo S16 PCM is averaged to mono and processed by vendored cavacore
(upstream revision recorded in `vendor/cavacore/UPSTREAM`) with system FFTW3.
One DSP worker publishes a latest-frame snapshot for both the TUI and subscribers.
Slow clients never hold up playback or DSP. Without a visible panel or clients,
no capture connection or FFT plan remains active. Pause fades the shared frame
before suspending capture; resume restarts it. PipeWire failure retries after
1.5 seconds without interrupting playback.

Run the real capture/isolation regression separately with an active PipeWire
server (it plays a quiet generated test tone):

```sh
cargo test real_pipewire -- --ignored --nocapture
```

If libclang is installed outside the default search path, set `LIBCLANG_PATH`.
A mismatched LLVM installation may also require `BINDGEN_EXTRA_CLANG_ARGS`
to point at its C resource headers. These affect building, not running the player.

For a real spectrum/process-tree smoke comparison, save a pre-migration release
binary and run `python3 scripts/spectrum_smoke.py --baseline /path/to/binary`.
Without `--baseline`, the script checks only the new producer and subscriber
lifecycle. It generates a quiet tone, uses isolated XDG paths, and verifies that
capture ends when both the panel and the last subscriber disappear.

Audio is stopped and libmpv released before final session/config writes and worker
joins on shutdown. Run `python3 scripts/enter_queue_smoke.py` for playback-source
regressions and `python3 scripts/shutdown_audio_smoke.py` to measure real PipeWire
output teardown (the latter plays a quiet generated tone).
