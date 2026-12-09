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

    // Place virtual monitors cleanly in a horizontal row above y=0 (at y = -max_h)
    // so they sit logically above the Surface tablet screen (eDP-1 at 0x0).
    let max_h = desired
        .iter()
        .map(|m| ((m.height as f32) / m.scale.max(0.5)).round() as i32)
        .max()
        .unwrap_or(1080);

    let mut x_cursor: i32 = 0;
    let mut active_names = Vec::with_capacity(desired.len());
    for mon in &desired {
        if !mon
            .output_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            bail!("invalid output name '{}'", mon.output_name);
        }
        let logical_w = ((mon.width as f32) / mon.scale.max(0.5)).round() as i32;
        let logical_h = ((mon.height as f32) / mon.scale.max(0.5)).round() as i32;
        let y_pos = -max_h + (max_h - logical_h) / 2;
        let mode = format!("{}x{}@{:.0}", mon.width, mon.height, mon.refresh_hz.clamp(30.0, 120.0));
        let position = format!("{x_cursor}x{y_pos}");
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
        x_cursor += logical_w;
        active_names.push(mon.output_name.clone());
    }

    Ok(active_names)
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
