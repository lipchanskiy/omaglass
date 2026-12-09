# OmaGlass

**OmaGlass** is an open-source 3DoF virtual multi-monitor workspace for AR glasses (targeting **Rokid Max 2**) built for **Omarchy / Hyprland** — supporting both `x86_64` and native **ARM64 (`aarch64`)** Linux laptops, tablets, and handhelds.

No Rokid Station 2, no closed-source vendor SDK blobs, no extra dongles: plug the glasses into USB-C and get configurable virtual monitors floating in 3DoF space around your primary display.

## Features

- **Flexible Virtual Monitor Layouts (`omaglass`)** — create as many Hyprland `HEADLESS` monitors (`OMAGLASS-*`) as you want, use presets (`triple`, `ultrawide`, `dual-main`, `ring`), or freely place screens in 2D/3D space (horizontal arc, stacked rows, custom sizes, curvature, distance, and vertical elevation).
- **Native 3D Wayland Renderer (`omaglassd`)** — captures live `OMAGLASS-*` outputs via `zwlr_screencopy_manager_v1` and renders them in OpenGL ES 3.0 / EGL either as a fullscreen `wlr-layer-shell` overlay on the AR glasses or as an interactive **3D Preview Window** without physical glasses.
- **Open-Source 3DoF IMU Tracking** — reads Rokid Max 2 (`04d2:2002`) / Rokid Max (`04d2:162f`) USB HID streams directly via `hidapi` + 6-axis Madgwick AHRS sensor fusion with one-click recentering.
- **Native Omarchy Bar Widget (`lipchanskiy.omaglass`)** — interactive 2D spatial canvas in the Omarchy bar: drag screens freely to place them, snap back to a symmetric arc, swap order, change resolution/width/curvature/distance/elevation, send the active window to any virtual screen, and toggle 3D Preview.

## Moving Windows to Virtual Monitors

Because `OMAGLASS-*` outputs are real native Hyprland monitors placed logically above your primary display:

1. **Mouse / Touchpad** — drag any window upward past the top edge of your physical display onto the virtual monitors.
2. **Hyprland / Omarchy Keybinds** — use standard monitor movement keybinds or `hyprctl dispatch movewindow mon:OMAGLASS-1`.
3. **OmaGlass Widget & CLI** — select a screen in the bar widget and click **Send Window** (or run `omaglass monitor send-active xr-2` / `omaglass monitor focus xr-2`).
4. **Remote Desktop (RDP)** — launch `xfreerdp3 /multimon` or fullscreen RDP on a single `3840x1080` ultrawide virtual display.

## Quick Start (Including Preview Mode Without Glasses)

```bash
./install.sh
omarchy bar put lipchanskiy.omaglass --section right

# Launch interactive 3D Preview right on your main display:
omaglass preview start
```

Preview Window controls:
- **Left-drag / Arrow keys**: rotate virtual 3DoF head
- **Scroll wheel**: adjust FOV
- **`R` or Right-click**: recenter 3DoF
- **`Esc` / `Q`**: close preview and remove virtual outputs

## Using With Rokid Max 2

1. Install non-root USB HID permissions:
   ```bash
   sudo cp udev/99-rokid-max2.rules /etc/udev/rules.d/
   sudo udevadm control --reload-rules && sudo udevadm trigger
   ```
2. Plug in Rokid Max 2 via USB-C and verify HID detection:
   ```bash
   omaglass imu probe --dump 10
   ```
3. Run glasses mode (or enable `systemd/omaglassd.service` for automatic plug-and-play):
   ```bash
   omaglassd --glasses
   ```
