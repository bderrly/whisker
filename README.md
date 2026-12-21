# ratbag-systray

A lightweight Linux system tray applet for viewing and switching `libratbag` / `ratbagd` mouse profiles.

Designed for Wayland compositors (like Hyprland with Waybar/AGS/Ironbar) and any desktop supporting the **StatusNotifierItem (SNI)** + **DBusMenu** protocol.

## Features

- Displays the active profile number directly in a dynamically rendered tray icon badge.
- Shows the device name, active profile, active DPI, and battery status (when supported by `ratbagd`) in the tray tooltip.
- Right-click menu lists all profiles and active-profile DPI presets for each connected ratbag device as radio items (`SetActive` + `Commit`).
- Scroll on the tray icon to cycle through enabled profiles.
- Reacts live to `ratbagd` D-Bus events (profile switches from Piper/`ratbagctl`, device hotplug/unplug, `ratbagd` restarts).
- Includes quick actions to **Open Piper…**, **Refresh**, or **Quit**.

## Build & Install

```bash
cargo build --release
install -Dm755 target/release/ratbag-systray ~/.local/bin/ratbag-systray
```

## Autostart

### Hyprland

Add to `~/.config/hypr/hyprland.conf`:

```ini
exec-once = ~/.local/bin/ratbag-systray
```

### systemd user service

```bash
install -Dm644 contrib/ratbag-systray.service ~/.config/systemd/user/ratbag-systray.service
systemctl --user daemon-reload
systemctl --user enable --now ratbag-systray.service
```

## Logging

Control verbosity with `RUST_LOG`:

```bash
RUST_LOG=ratbag_systray=debug ratbag-systray
```
