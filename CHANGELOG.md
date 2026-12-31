### 0.13.6

- fix(plugins): reject lockScreen as the key of a widget setting
- chore: Nix package installs the v0.13.5 release binary

### 0.13.5

- test(brightness): let another process write the fake ddcutil, so it can always be run
- chore: Nix package installs the v0.13.4 release binary

### 0.13.4

- test(locks): wait for the keyboard pipe to close, which a program started by another test can delay
- fix(plugins): warn about every plugin member that needs shell 2.8.3
- fix(compositor): report which output has the focus on Sway
- feat(plugins): check additions, settings cards and programs, and warn about missing translations
- chore: Nix package installs the v0.13.3 release binary

### 0.13.3

- feat(plugins): check settings tabs in the manifest
- chore: Nix package installs the v0.13.2 release binary

### 0.13.2

- fix(screentime): warn again when a limit is raised after it was reached
- chore: Nix package installs the v0.13.1 release binary

### 0.13.1

- fix(plugins): clean up after killed installs and let installs of the same plugin wait for each other
- chore: Nix package installs the v0.13.0 release binary

### 0.13.0

- fix(plugins): say why a revoked plugin cannot be installed or updated, and explain refused hosts
- chore: name the preview test case type
- feat: stricter plugin manifests, required preview image and new permissions in update checks
- feat: install marketplace plugins at their reviewed commit
- chore: Nix package installs the v0.12.0 release binary
- feat: add plugins commands to install, update, link and browse shell plugins from git

### 0.12.0

- feat(keymap): print the keyboard layouts, variants and options in use
- feat(notifications): add claim to hand org.freedesktop.Notifications from standalone daemons to the shell
- fix(brightness): report ddc only once a display answers, and try every display found
- chore: Nix package installs the v0.11.1 release binary

### 0.11.1

- fix(lyrics): prefer studio recordings over live and remixed takes, and match titles tagged with a year before Remaster
- perf(lyrics): keep each source's connection open between requests instead of running curl for each, so a search pays for one TLS handshake per source
- chore: Nix package installs the v0.11.0 release binary

### 0.11.0

- feat(lyrics): find synced lyrics on NetEase and LRCLIB and read local lyrics files, moved from the shell
- feat(notify): add --no-wait to show a notification with buttons and leave the click to the server
- ci: redeploy serpantinum.dev when the changelog changes
- docs: add changelog for all released versions
- chore: Nix package installs the v0.10.0 release binary

### 0.10.0

- feat(bluetooth): add BlueZ pairing agent with desktop notifications
- chore: Nix package installs the v0.9.1 release binary

### 0.9.1

- fix(mango): report the focused output from the all-monitors stream
- chore: Nix package installs the v0.9.0 release binary

### 0.9.0

- feat(clipboard): hand served entries to a holder on quit and export the history for cliphist
- feat(clipboard): keep the clipboard history in core over data-control instead of cliphist
- chore: Nix package installs the v0.8.2 release binary

### 0.8.2

- feat(presets): delete lockscreen screenshots with their preset
- chore: Nix package installs the v0.8.1 release binary

### 0.8.1

- fix(compositor): keep the lines that arrive with a handshake reply
- chore: Nix package installs the v0.8.0 release binary

### 0.8.0

- feat: keep a per-second CPU, memory and temperature history served by watch history
- chore: Nix package installs the v0.7.0 release binary

### 0.7.0

- feat: follow Umbriel workspaces, windows and keyboard layout over its IPC socket
- chore: Nix package installs the v0.6.1 release binary

### 0.6.1

- fix: link system sqlite in the Nix source build
- chore: Nix package installs the v0.6.0 release binary

### 0.6.0

- feat: manage settings presets with presets list, save, widgets and delete
- fix: restart a daemon left running by an upgrade before serving the client
- chore: Nix package installs the v0.5.0 release binary

### 0.5.0

- feat: follow network state with watch network and index wallpaper folders with wallpaper index
- chore: Nix package installs the v0.4.1 release binary

### 0.4.1

- test: skip the button cases against a notify-send without --action
- test: compare with notify-send per libnotify version, which moved the icon in 0.8.8

### 0.4.0

- ci: run the notify tests against dbus-daemon and notify-send
- docs: describe the notify command
- feat: send desktop notifications and wait for their actions, replacing notify-send
- chore: Nix package installs the v0.3.0 release binary
- chore: Nix package installs the v0.2.0 release binary

### 0.3.0

- feat: list monitors from the compositor socket, wl_output or the connected DRM connectors

### 0.2.0

- docs: describe the compositor, brightness, idle, screen time and launcher commands
- feat: rank launcher apps, log launches, search files and answer hibernate and fingerprint checks
- feat: count screen time from the compositor's focus into the shell's database, with daily limits and stats
- feat: serve org.freedesktop.ScreenSaver and hold the sleep lock for the shell while it watches idle
- feat: serve screen brightness from the backlight or DDC/CI and follow its changes
- feat: follow Sway, Niri and Mango workspaces, windows and keyboard layout over their sockets
- chore: Nix package installs the v0.1.2 release binary

### 0.1.2

- fix: look up the current user's home in the tilde expansion test, so it passes in the Nix sandbox
- chore: Nix package installs the v0.1.1 release binary

### 0.1.1

- fix: follow keyboard LED events when permitted, confirm lock changes on Hyprland and prime samples after a pause
- chore: Nix package installs the v0.1.0 release binary

### 0.1.0

- feat: daemon serving system usage, keyboard locks and clipboard history over D-Bus
