# serpantinum-core

A daemon that serves system state, compositor state, network state, brightness, idle inhibition,
screen time and the clipboard history it keeps to the
[Serpantinum](https://github.com/ilyamiro/serpantinum) shell over D-Bus. The same binary is its
command line client, which prints everything as JSON, so the shell reads it from one long-running
process instead of running scripts on a timer. It works on any compositor and needs only a session
bus. The binary links only glibc.

## Usage

```sh
serpantinum-core start                        # the daemon, in the background
serpantinum-core sysinfo                      # one sample
serpantinum-core watch sysinfo --interval 2   # a sample every 2 seconds until stopped
serpantinum-core watch history --interval 2   # the last 60 two-second averages, then each new one
serpantinum-core watch locks                  # Caps Lock and Num Lock, now and on every change
serpantinum-core watch compositor             # Sway, Niri, Mango or Umbriel workspaces, windows and layout
serpantinum-core watch brightness             # brightness in percent and its backend
serpantinum-core watch network                # connectivity, IPv4 addresses and Wi-Fi frequencies
serpantinum-core watch nightlight             # KWin's Night Light, now and on every change
serpantinum-core bluetooth agent              # register a BlueZ pairing agent while running
serpantinum-core brightness set 40            # also get, raise, lower and backend
serpantinum-core watch idle "$XDG_RUNTIME_DIR/serpantinum/lock/locked"
serpantinum-core screentime track             # count screen time while running
serpantinum-core screentime stats 2026-11-06  # a day's screen time statistics
serpantinum-core launcher rank                # launcher scores from screen time and launches
serpantinum-core launcher files notes         # files for the launcher's file search
serpantinum-core monitors                     # outputs in use with their size and refresh rate
serpantinum-core screenshot shot.png          # what KWin shows as a PNG; --output or --geometry for a part
serpantinum-core wallpaper index ~/Pictures/Wallpapers "$XDG_CACHE_HOME/serpantinum/wallpaper"
serpantinum-core presets list "$XDG_STATE_HOME/serpantinum/presets" "$XDG_STATE_HOME/serpantinum/widgets"
serpantinum-core system can-hibernate
serpantinum-core watch clipboard              # keep the clipboard history while running
serpantinum-core clipboard list 0 12          # the newest 12 clipboard entries, pinned ones first
serpantinum-core clipboard text 42            # the whole text of an entry
serpantinum-core clipboard copy 42            # make an entry the clipboard again
serpantinum-core clipboard export             # the history as cliphist list prints it
serpantinum-core clipboard decode 42          # an entry's data, as cliphist decode prints it
serpantinum-core clipboard export-db ~/db     # the history as a new cliphist database
serpantinum-core clipboard pin 42
serpantinum-core clipboard delete 42
serpantinum-core clipboard wipe
serpantinum-core plugins install someone.pomodoro
serpantinum-core notify --app Shot --action default=Open "Saved" "In ~/Pictures"
serpantinum-core notifications claim 4242     # stop mako, dunst and the like so process 4242 can serve notifications
serpantinum-core keymap                       # keyboard layouts, variants and options in use, as XKB codes
serpantinum-core lyrics find --title "Numb" --artist "Linkin Park" --length 187
serpantinum-core lyrics file ~/Music/song.lrc
serpantinum-core quit
```

`serpantinum-core --help` lists every command. Every command except `quit`, `notify`, `lyrics`, `wallpaper`, `presets` and `plugins` starts
the daemon when it is not running, and `watch` starts it again if it goes away.

Feeds cost nothing while nobody watches them: the daemon samples only while a client holds a lease,
and the lease ends when that client exits. When several clients watch the same feed, it samples at
the shortest interval any of them asked for.

Caps Lock and Num Lock follow the keyboards' LED events when `/dev/input` can be read, as for
members of the `input` group, and nothing runs between changes. Otherwise the LEDs in
`/sys/class/leds` are polled every 250 ms while someone watches, since the kernel signals no changes
there. On Hyprland every change is checked against Hyprland's main keyboard, which ignores LED
flicker from other keyboards.

The compositor feed speaks each compositor's own socket: Sway's i3-ipc, Niri's JSON socket,
Mango's IPC socket and Umbriel's, so following them costs no processes. Every watcher passes the
variables that locate its compositor, because the daemon may outlive a login. Of Hyprland, which the
shell reads natively, only the focused window is followed, for screen time. KWin has no socket: a
script loaded into it over D-Bus reports instead.

`monitors` asks the same sockets, and Hyprland's, for the outputs in use. On other compositors it
asks for the Wayland outputs (`wl_output` 4 or later), and without a compositor it lists the
connectors the kernel reports connected.

Brightness drives the first backlight in `/sys/class/backlight`, through logind when its file is
not writable, else Plasma's brightness service when it runs, else the first DDC/CI display through
`ddcutil`. `watch idle` serves
`org.freedesktop.ScreenSaver` while it runs, and with `sleep-lock on` on its standard input holds a
logind sleep delay inhibitor until the lock screen's marker file appears. Screen time counts the
focused app once a second into the shell's sqlite database, and notifies when a daily limit from
the shell's settings is reached.

`notify` sends a notification to whichever server owns `org.freedesktop.Notifications` on the
session bus, with `--app`, `--icon` and `--urgency`. Each `--action NAME=LABEL` adds a button. With
buttons it waits and prints the name of the one clicked, or exits printing nothing when the
notification closes or the server leaves the bus. With `--no-wait` it returns as soon as the
notification is shown and leaves the click to the server, which Serpantinum's notification server
handles for actions named `open-folder:DIR` (DIR percent-encoded) and `open-settings:TAB`. It sends what libnotify's `notify-send` sends for
the same options, icon in the `image-path` hint and app name `notify-send` unless given, which the
tests check against `notify-send` itself.

`lyrics find` searches NetEase and LRCLIB at once for the playing track's synced lyrics, from its
`--title`, `--artist`, `--album` and MPRIS `--length`, and prints the lines as a JSON array of
`{time, text, words}`, `words` holding `{time, endTime, text}` when the lyrics are timed word by
word. Word-timed lyrics from either source, or line-timed lyrics from LRCLIB, are the answer as soon
as they arrive; NetEase's line-timed lyrics answer when nothing else is found, and an empty array
when nothing is. `lyrics file` reads a local LRC, enhanced LRC, YRC or
word-timed JSON file into the same lines.

`watch network` prints NetworkManager's connectivity (`full`, `limited`, `portal`, `none`, or
`unknown` without NetworkManager) and, for every interface, its first IPv4 address and, when it is
connected Wi-Fi, its frequency in MHz. Addresses and frequencies come from the kernel through
rtnetlink and nl80211, so they work under iwd or systemd-networkd too, and their changes arrive as
netlink events, so nothing is polled.

`bluetooth agent` registers an `org.bluez.Agent1` pairing agent (`DisplayYesNo`) on the system bus
as BlueZ's default agent while it runs, and unregisters it on exit. Confirmation, authorization and
displayed passkey/PIN requests are shown as desktop notifications with Accept and Reject buttons
(never auto-accepted, rejected when locked, timed out or dismissed), and the agent automatically
re-registers whenever `org.bluez` starts or restarts. On GNOME and KDE desktops it skips
registration so it does not displace the desktop's own agent.

`wallpaper index` lists the images (JPEG, PNG, WebP, GIF, BMP) and videos in a folder with each
image's average colour and colour bucket, and a poster frame of each video made with `ffmpeg`.
Images the decoders here cannot read go to ImageMagick's `magick` or `convert` when installed.
Files that kept their mtime and size are taken from the previous index, so a second run only
decodes what changed. A lock in the run directory, the third argument, lets one run index a folder
at a time; a run that finds it taken prints the last index and makes the running one index again.

`presets MODE PRESETS_DIR WIDGETS_DIR [PRESET_PATH] [JSON]` manages the shell's settings presets and
prints them as one JSON array, oldest first, each with its file name as `id`. `save` stores the JSON
as the preset `PRESET_PATH` together with the layouts of `WIDGETS_DIR/*/layout.json`, and deletes the
screenshots the old file used and the new one does not. `widgets` replaces the widgets snapshot of
`PRESET_PATH` with the JSON and prints nothing, `delete` removes a preset and its screenshots, and
`list` only lists. Files are written through a temporary file and a rename.

`plugins` is the shell's plugin package manager. `install ID` or `install owner/repo[@REF]` clones
the repository with `git` (no hooks, no submodules, a 120 second limit) into the staging directory,
checks its `serpantinum-plugin.json` and the files it points to, and moves it to
`<plugins-dir>/<id>`. `inspect` does the fetch and the checks without installing, `update` moves to
the reviewed commit or, for a named unchecked plugin, follows the branch or tag it was installed
from, `link` points the plugins directory at a folder being developed, and `validate` checks a
folder. `validate` also reads the plugin's code to warn about programs it does not list, missing
translations and features the oldest shell it allows does not have. What came from where is recorded
in the lock file. Every command prints one JSON object, and the directories default to
`$XDG_DATA_HOME/serpantinum/plugins`,
`$XDG_STATE_HOME/serpantinum/plugins.lock.json` and the like. URLs other than GitHub's need
`--allow-any-host`. A plugin fetched from a repository must have a preview image at its root
(`preview.png`, `.jpg`, `.jpeg` or `.webp`, at most 5 MiB); `validate` and `link` only warn without
one.

The marketplace is one registry, `registry.json`, that lists reviewed plugins with the commit that
was reviewed and revokes bad ones. Only that exact commit counts as approved: everything else is
unchecked, and revoked plugins are refused. `plugins registry` prints it. It comes from an https URL
or a file (`--registry` or `SERPANTINUM_PLUGIN_REGISTRY`), is cached under `--registry-cache`
(default `$XDG_CACHE_HOME/serpantinum/plugin-registries`) for 6 hours or until `--refresh`, and is
used stale when it cannot be fetched.

The clipboard history is kept by the daemon while `watch clipboard` runs. It follows the clipboard of
the compositor in the watcher's `WAYLAND_DISPLAY` over `ext-data-control-v1`, or
`wlr-data-control-unstable-v1` where only that is offered, reading every new selection without
blocking: a source gets 5 seconds and 64 MiB, and each type it sent whole is kept. Of a copy it keeps
the text, the files (`text/uri-list` with file managers' copy or cut markers), the HTML and one
image, and copying an entry back serves all of them under every name they answer to, from the
daemon, which keeps serving it after the watcher leaves. Selections marked as a password manager's
secret (`x-kde-passwordManagerHint`) and the primary selection are never read, and copies the
daemon serves itself are not recorded again. A copy seen before moves up instead of repeating.

When the daemon quits while it serves an entry, it first hands the entry to a
`serpantinum-core clipboard hold` process of its own session, which serves it until something else
is copied, so stopping or upgrading the daemon never empties the clipboard. `clipboard copy` starts
such a holder itself when the daemon follows no clipboard.

Recording needs only a `watch clipboard` running, so core works as a clipboard manager without the
shell: start `serpantinum-core watch clipboard` with the compositor. `clipboard export`, `decode` and
`export-db` read the history file themselves and need no daemon. `export` prints `cliphist list`
lines and `decode` takes one, so pickers made for cliphist work, and `copy` takes one too, keeping
every type of the entry:

```sh
serpantinum-core clipboard copy "$(serpantinum-core clipboard export | fuzzel --dmenu)"
serpantinum-core clipboard export | fuzzel --dmenu | serpantinum-core clipboard decode | wl-copy
```

`export-db PATH` writes a cliphist database that cliphist 0.7 and later read, renumbered oldest
first with the time and type of every entry, and never overwrites a file.

The history is `$XDG_STATE_HOME/serpantinum/clipboard/history.sqlite`, readable by its owner only,
with deleted entries overwritten in the file. It keeps the newest 750 unpinned entries, within 512 MiB.
The first `clipboard list` imports cliphist's history once, reading its bbolt database directly, with
the pins the shell kept for it. Images are written into `--cache-dir`, by default
`$XDG_CACHE_HOME/serpantinum/clipboard`, for the shell to show.

## D-Bus

| Object       | Interface                        | Members                                                                                                         |
|--------------|----------------------------------|-----------------------------------------------------------------------------------------------------------------|
| `/`          | `org.serpantinum.Core`           | `Quit()`, `Version`                                                                                             |
| `/sysinfo`   | `org.serpantinum.Core.SysInfo`   | `Subscribe(u interval_ms)`, `Unsubscribe()`, `Cpu`, `RamPercent`, `RamGb`, `Temp`, `NetRx`, `NetTx`, `DiskPercent`, `DiskUsedGb`, `DiskTotalGb`, `Samples` |
| `/locks`     | `org.serpantinum.Core.Locks`     | `Subscribe(u interval_ms)`, `Unsubscribe()`, `CapsLock`, `NumLock`                                              |
| `/clipboard` | `org.serpantinum.Core.Clipboard` | `Subscribe(a{ss} env)`, `Unsubscribe()`, `List(s cache_dir, u offset, u limit) → s`, `Text(s id) → s`, `Copy(s id) → b`, `TogglePin(s cache_dir, s id)`, `Delete(s cache_dir, s id)`, `Wipe(s cache_dir)`, `Backend`, `Revision`, `Ready` |
| `/compositor` | `org.serpantinum.Core.Compositor` | `Subscribe(a{ss} session)`, `Unsubscribe()`, `Name`, `Ready`, `Workspaces`, `Windows`, `Keyboard` (the last three JSON text) |
| `/brightness` | `org.serpantinum.Core.Brightness` | `Subscribe()`, `Unsubscribe()`, `Get() → i`, `Set(u percent) → i`, `Step(b up) → i`, `Backend`, `Percent`, `Ready` |
| `/idle` | `org.serpantinum.Core.Idle` | `Subscribe(s marker)`, `Unsubscribe()`, `SetSleepLock(b)`, `Inhibited`; signals `Sleep`, `Wake`, `Log(s)` |
| `/network` | `org.serpantinum.Core.Network` | `Subscribe()`, `Unsubscribe()`, `Connectivity`, `Interfaces` (JSON text), `Ready` |
| `/bluetooth` | `org.serpantinum.Core.Bluetooth` | `Subscribe(a{ss} env)`, `Unsubscribe()` |
| `/screentime` | `org.serpantinum.Core.ScreenTime` | `Subscribe(a{ss} env)`, `Unsubscribe()` |
| `/org/freedesktop/ScreenSaver`, `/ScreenSaver` | `org.freedesktop.ScreenSaver` | `Inhibit`, `UnInhibit`, `SimulateUserActivity`, `GetActive`, while `watch idle` runs |

Properties signal `PropertiesChanged`. `Samples` counts samples, so each sample signals a change
even when the values stay the same.

```sh
busctl --user call org.serpantinum.Core /sysinfo org.serpantinum.Core.SysInfo Subscribe u 1000
busctl --user get-property org.serpantinum.Core /sysinfo org.serpantinum.Core.SysInfo Cpu
```

## Building

```sh
nix-shell        # or any Rust toolchain with edition 2024
cargo build --release
packaging/stage.sh /tmp/stage   # lays out usr/bin, the D-Bus service file and the licence
```

On NixOS, `pkgs.callPackage ./default.nix { }` installs the latest release binary, and
`{ fromSource = true; }` compiles this checkout. Adding the package to `services.dbus.packages`
lets D-Bus start the daemon on first use.

## License

AGPL-3.0-or-later
