# OmaGlass

**OmaGlass** is an open-source 3DoF virtual multi-monitor workspace for AR glasses (targeting **Rokid Max 2**) built specifically for **Omarchy / Hyprland** — including native **ARM64 (`aarch64`)** Linux tablets like Surface Pro 11.

No Rokid Station 2, no `x86_64` proprietary SDK blobs, no external dongles: plug the glasses into USB-C and get configurable virtual monitors floating in 3DoF space above your physical display.

## Architecture

- **`omaglass` (CLI)** — manages virtual monitor layouts (`~/.config/omaglass/layout.json`), Hyprland `HEADLESS` outputs (`OMAGLASS-*`), presets, preview mode, and Rokid HID diagnostics.
- **`omaglassd` (Daemon & 3D Renderer)** — captures live `OMAGLASS-*` outputs via Wayland `zwlr_screencopy_manager_v1`, renders curved or flat virtual screens in OpenGL ES 3.0 / EGL (`wlr-layer-shell` fullscreen overlay on glasses, or interactive `xdg-shell` 3D Preview Window without glasses), and tracks 3DoF head orientation via native open-source USB HID + Madgwick AHRS sensor fusion.
- **`omarchy-plugin/` (`lipchanskiy.omaglass`)** — native QML bar widget & interactive layout designer popup for `omarchy-shell`: add/remove virtual monitors, drag/swap positions, adjust resolution, virtual width, distance, curvature, elevation, switch presets, recenter 3DoF, and launch 3D Preview.

## Quick Start (Before Glasses Arrive — Preview Mode)

```bash
cargo build --release
mkdir -p ~/.local/bin
ln -sf "$PWD/target/release/omaglass" ~/.local/bin/omaglass
ln -sf "$PWD/target/release/omaglassd" ~/.local/bin/omaglassd

# Link Omarchy bar plugin and add to bar
ln -sfn "$PWD/omarchy-plugin" ~/.config/omarchy/plugins/lipchanskiy.omaglass
omarchy bar put lipchanskiy.omaglass --section right

# Test live 3DoF virtual monitors on screen without glasses:
omaglass preview start
```

Controls in Preview Window:
- **Left-drag / Arrow keys**: rotate virtual 3DoF head
- **Scroll wheel**: adjust FOV
- **`R` or Right-click**: recenter 3DoF
- **`Esc` / `Q`**: close preview and remove virtual outputs

## When Rokid Max 2 Arrives

1. Install non-root USB HID permissions:
   ```bash
   sudo cp udev/99-rokid-max2.rules /etc/udev/rules.d/
   sudo udevadm control --reload-rules && sudo udevadm trigger
   ```
2. Plug in Rokid Max 2 via USB-C and probe IMU packets:
   ```bash
   omaglass imu probe --dump 10
   ```
3. Launch glasses overlay mode (or enable the systemd user service `systemd/omaglassd.service` for automatic plug-and-play):
   ```bash
   omaglassd --glasses
   ```
