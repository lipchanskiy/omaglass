use crate::config::{LayoutConfig, OUTPUT_PREFIX};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::HashSet;
use std::process::Command;

#[derive(Debug, Clone, Deserialize)]
pub struct HyprMonitor {
    pub id: i32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub make: String,
    #[serde(default)]
    pub model: String,
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
    pub scale: f32,
}

fn hyprctl(args: &[&str]) -> Result<String> {
    let out = Command::new("hyprctl")
        .args(args)
        .output()
        .with_context(|| format!("failed running hyprctl {:?}", args))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        bail!("hyprctl {:?} failed: {stderr} {stdout}", args);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn list_monitors() -> Result<Vec<HyprMonitor>> {
    let raw = hyprctl(&["monitors", "-j"])?;
    let monitors: Vec<HyprMonitor> =
        serde_json::from_str(&raw).context("failed parsing hyprctl monitors -j")?;
    Ok(monitors)
}

pub fn find_rokid_output(monitors: &[HyprMonitor]) -> Option<&HyprMonitor> {
    monitors.iter().find(|m| {
        let hay = format!("{} {} {}", m.description, m.make, m.model).to_lowercase();
        hay.contains("rokid")
    })
}

/// Synchronizes Hyprland headless outputs (`OMAGLASS-*`) with `LayoutConfig`.
/// Places virtual monitors side-by-side above the physical display (`y = -height`)
/// so cursor movement between virtual screens is continuous and predictable.
pub fn sync_virtual_monitors(cfg: &LayoutConfig) -> Result<Vec<String>> {
    let existing = list_monitors()?;
    let existing_omaglass: HashSet<String> = existing
        .iter()
        .filter(|m| m.name.starts_with(OUTPUT_PREFIX))
        .map(|m| m.name.clone())
        .collect();

    let desired: Vec<_> = cfg.monitors.iter().filter(|m| m.enabled).collect();
    let desired_names: HashSet<String> = desired.iter().map(|m| m.output_name.clone()).collect();

    // Remove stale OMAGLASS-* outputs no longer in config or disabled.
    for old in existing_omaglass.difference(&desired_names) {
        let _ = hyprctl(&["output", "remove", old]);
    }

    // Create missing OMAGLASS-* headless outputs.
    for mon in &desired {
        if !existing_omaglass.contains(&mon.output_name) {
            hyprctl(&["output", "create", "headless", &mon.output_name])?;
        }
    }

    // Arrange virtual monitors in Hyprland's 2D coordinate space above y=0
    // so they sit logically above the physical primary display (at y=0).
    // In auto-arc mode they form a clean horizontal row; in manual mode,
    // monitors with different pitch bands are placed in upper/lower rows while
    // keeping adjacent monitors non-overlapping for smooth mouse traversal.
    let mut active_names = Vec::with_capacity(desired.len());
    let mut positioned: Vec<(&crate::config::VirtualMonitor, i32, i32, i32, i32)> = Vec::new();

    if cfg.auto_arrange_arc {
        let max_h = desired
            .iter()
            .map(|m| ((m.height as f32) / m.scale.max(0.5)).round() as i32)
            .max()
            .unwrap_or(1080);
        let mut x_cursor: i32 = 0;
        for mon in &desired {
            let logical_w = ((mon.width as f32) / mon.scale.max(0.5)).round() as i32;
            let logical_h = ((mon.height as f32) / mon.scale.max(0.5)).round() as i32;
            let y_pos = -max_h + (max_h - logical_h) / 2;
            positioned.push((mon, x_cursor, y_pos, logical_w, logical_h));
            x_cursor += logical_w;
        }
    } else {
        // Group manual monitors into pitch rows (bucketed every ~20°), sorted top-to-bottom
        // and left-to-right by yaw_deg, so stacked screens map naturally to Hyprland up/down!
        let mut rows: std::collections::BTreeMap<i32, Vec<&crate::config::VirtualMonitor>> =
            std::collections::BTreeMap::new();
        for mon in &desired {
            let row_key = (mon.pitch_deg / 18.0).round() as i32;
            rows.entry(row_key).or_default().push(*mon);
        }
        // Place bottom-most row directly above y=0, and higher pitch rows further negative in Y.
        let mut y_bottom: i32 = 0;
        for (_row_key, mut row_mons) in rows {
            row_mons.sort_by(|a, b| a.yaw_deg.total_cmp(&b.yaw_deg));
            let row_h = row_mons
                .iter()
                .map(|m| ((m.height as f32) / m.scale.max(0.5)).round() as i32)
                .max()
                .unwrap_or(1080);
            let total_w: i32 = row_mons
                .iter()
                .map(|m| ((m.width as f32) / m.scale.max(0.5)).round() as i32)
                .sum();
            let mut x_cursor = -total_w / 2;
            for mon in row_mons {
                let logical_w = ((mon.width as f32) / mon.scale.max(0.5)).round() as i32;
                let logical_h = ((mon.height as f32) / mon.scale.max(0.5)).round() as i32;
                let y_pos = y_bottom - logical_h;
                positioned.push((mon, x_cursor, y_pos, logical_w, logical_h));
                x_cursor += logical_w;
            }
            y_bottom -= row_h;
        }
        // Shift X so leftmost virtual monitor starts at x=0 for predictable alignment.
        let min_x = positioned.iter().map(|p| p.1).min().unwrap_or(0);
        for p in &mut positioned {
            p.1 -= min_x;
        }
    }

    for (mon, x_pos, y_pos, _lw, _lh) in positioned {
        if !mon
            .output_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            bail!("invalid output name '{}'", mon.output_name);
        }
        let mode = format!(
            "{}x{}@{:.0}",
            mon.width,
            mon.height,
            mon.refresh_hz.clamp(30.0, 120.0)
        );
        let position = format!("{x_pos}x{y_pos}");
        let scale = mon.scale.clamp(0.5, 3.0);

        // Hyprland 0.57+ (Omarchy Lua config) uses `hyprctl eval hl.monitor(...)`.
        // Fall back to legacy `hyprctl keyword monitor ...` on older Hyprland versions.
        let lua_cmd = format!(
            "hl.monitor({{ output = \"{}\", mode = \"{}\", position = \"{}\", scale = {:.2} }})",
            mon.output_name, mode, position, scale
        );
        let eval_res = hyprctl(&["eval", &lua_cmd]);
        if eval_res
            .as_ref()
            .map(|s| s.trim() != "ok")
            .unwrap_or(true)
        {
            let legacy_rule = format!("{},{},{},{:.2}", mon.output_name, mode, position, scale);
            let _ = hyprctl(&["keyword", "monitor", &legacy_rule]);
        }
        active_names.push(mon.output_name.clone());
    }

    Ok(active_names)
}

/// Focuses the given Hyprland output.
pub fn focus_monitor(output_name: &str) -> Result<()> {
    let _ = hyprctl(&["dispatch", "focusmonitor", output_name])?;
    Ok(())
}

/// Moves the currently active Hyprland window to the given virtual output.
pub fn move_active_window_to(output_name: &str) -> Result<()> {
    let target = format!("mon:{output_name}");
    let _ = hyprctl(&["dispatch", "movewindow", &target])?;
    Ok(())
}

/// Removes all `OMAGLASS-*` headless outputs from Hyprland.
pub fn teardown_virtual_monitors() -> Result<Vec<String>> {
    let existing = list_monitors()?;
    let mut removed = Vec::new();
    for mon in existing {
        if mon.name.starts_with(OUTPUT_PREFIX) {
            let _ = hyprctl(&["output", "remove", &mon.name]);
            removed.push(mon.name);
        }
    }
    Ok(removed)
}
