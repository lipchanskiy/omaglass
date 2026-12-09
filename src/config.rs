use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const OUTPUT_PREFIX: &str = "OMAGLASS-";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VirtualMonitor {
    pub id: String,
    pub name: String,
    pub output_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_hz: f32,
    pub scale: f32,
    /// Horizontal angle on the virtual arc in degrees (negative = left, positive = right).
    pub yaw_deg: f32,
    /// Vertical angle offset in degrees (positive = above eye line, useful to see main display below).
    pub pitch_deg: f32,
    /// Virtual distance from eyes in meters.
    pub distance_m: f32,
    /// Virtual physical width in meters at `distance_m`.
    pub physical_width_m: f32,
    /// Screen curvature factor: 0.0 = flat, 1.0 = conforms to a cylinder centered on the viewer.
    pub curvature: f32,
    pub enabled: bool,
}

impl VirtualMonitor {
    pub fn aspect(&self) -> f32 {
        (self.width.max(1) as f32) / (self.height.max(1) as f32)
    }

    pub fn physical_height_m(&self) -> f32 {
        self.physical_width_m / self.aspect()
    }

    /// Angular width subtended by this monitor at `distance_m`, in degrees.
    pub fn angular_width_deg(&self) -> f32 {
        let half = (self.physical_width_m * 0.5) / self.distance_m.max(0.3);
        2.0 * half.atan().to_degrees()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LayoutConfig {
    pub version: u32,
    pub active_preset: String,
    pub auto_start_on_plug: bool,
    pub dof_enabled: bool,
    pub smooth_follow: bool,
    pub auto_arrange_arc: bool,
    pub fov_deg: f32,
    pub gap_deg: f32,
    pub global_elevation_deg: f32,
    pub global_distance_m: f32,
    pub monitors: Vec<VirtualMonitor>,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self::preset("triple").expect("built-in triple preset")
    }
}

impl LayoutConfig {
    pub fn preset_names() -> &'static [&'static str] {
        &["triple", "ultrawide", "dual-main", "ring"]
    }

    pub fn preset(name: &str) -> Result<Self> {
        let mut cfg = match name {
            "triple" => Self {
                version: 1,
                active_preset: "triple".into(),
                auto_start_on_plug: true,
                dof_enabled: true,
                smooth_follow: false,
                auto_arrange_arc: true,
                fov_deg: 50.0,
                gap_deg: 3.0,
                global_elevation_deg: 0.0,
                global_distance_m: 2.2,
                monitors: vec![
                    make_monitor(1, "Left", 1920, 1080, 1.55, 2.2, 0.35),
                    make_monitor(2, "Center", 1920, 1080, 1.65, 2.2, 0.35),
                    make_monitor(3, "Right", 1920, 1080, 1.55, 2.2, 0.35),
                ],
            },
            "ultrawide" => Self {
                version: 1,
                active_preset: "ultrawide".into(),
                auto_start_on_plug: true,
                dof_enabled: true,
                smooth_follow: false,
                auto_arrange_arc: true,
                fov_deg: 50.0,
                gap_deg: 3.0,
                global_elevation_deg: 2.0,
                global_distance_m: 2.2,
                monitors: vec![make_monitor(1, "Ultrawide", 3840, 1080, 3.1, 2.2, 0.85)],
            },
            "dual-main" | "dual-tablet" => Self {
                version: 1,
                active_preset: "dual-main".into(),
                auto_start_on_plug: true,
                dof_enabled: true,
                smooth_follow: false,
                auto_arrange_arc: true,
                fov_deg: 50.0,
                gap_deg: 3.5,
                global_elevation_deg: 10.0,
                global_distance_m: 2.2,
                monitors: vec![
                    make_monitor(1, "Work Left", 1920, 1080, 1.65, 2.2, 0.3),
                    make_monitor(2, "Work Right", 1920, 1080, 1.65, 2.2, 0.3),
                ],
            },
            "ring" => Self {
                version: 1,
                active_preset: "ring".into(),
                auto_start_on_plug: true,
                dof_enabled: true,
                smooth_follow: false,
                auto_arrange_arc: true,
                fov_deg: 50.0,
                gap_deg: 2.5,
                global_elevation_deg: 0.0,
                global_distance_m: 2.3,
                monitors: vec![
                    make_monitor(1, "Far Left", 1920, 1080, 1.5, 2.3, 0.6),
                    make_monitor(2, "Main Left", 1920, 1080, 1.55, 2.3, 0.6),
                    make_monitor(3, "Main Right", 1920, 1080, 1.55, 2.3, 0.6),
                    make_monitor(4, "Far Right", 1920, 1080, 1.5, 2.3, 0.6),
                ],
            },
            other => bail!(
                "unknown preset '{other}', expected one of: {}",
                Self::preset_names().join(", ")
            ),
        };
        cfg.recompute_arc();
        Ok(cfg)
    }

    pub fn config_path() -> PathBuf {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var_os("HOME").unwrap_or_default();
                PathBuf::from(home).join(".config")
            });
        base.join("omaglass").join("layout.json")
    }

    pub fn load_or_create() -> Result<Self> {
        let path = Self::config_path();
        if !path.exists() {
            let cfg = Self::default();
            cfg.save()?;
            return Ok(cfg);
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed reading {}", path.display()))?;
        let mut cfg: Self = serde_json::from_str(&raw)
            .with_context(|| format!("failed parsing {}", path.display()))?;
        if cfg.auto_arrange_arc {
            cfg.recompute_arc();
        }
        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        let body = serde_json::to_string_pretty(self)?;
        fs::write(&tmp, body)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// Recomputes evenly centered `yaw_deg` angles along an arc from monitor widths and `gap_deg`,
    /// resetting individual pitch offsets to 0.
    pub fn recompute_arc(&mut self) {
        if !self.auto_arrange_arc {
            return;
        }
        let enabled_indices: Vec<usize> = self
            .monitors
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| m.enabled.then_some(idx))
            .collect();
        if enabled_indices.is_empty() {
            return;
        }
        let widths: Vec<f32> = enabled_indices
            .iter()
            .map(|&i| self.monitors[i].angular_width_deg())
            .collect();
        let total_span: f32 = widths.iter().sum::<f32>()
            + self.gap_deg * (enabled_indices.len().saturating_sub(1) as f32);
        let mut cursor = -total_span * 0.5;
        for (pos, &idx) in enabled_indices.iter().enumerate() {
            let w = widths[pos];
            self.monitors[idx].yaw_deg = ((cursor + w * 0.5) * 10.0).round() / 10.0;
            self.monitors[idx].pitch_deg = 0.0;
            cursor += w + self.gap_deg;
        }
    }

    /// Manually sets a monitor's 3D angular position `(yaw_deg, pitch_deg)` and switches to manual layout mode.
    pub fn place_monitor(&mut self, id: &str, yaw_deg: f32, pitch_deg: f32) -> Result<()> {
        let m = self.find_mut(id)?;
        m.yaw_deg = (yaw_deg.clamp(-165.0, 165.0) * 10.0).round() / 10.0;
        m.pitch_deg = (pitch_deg.clamp(-45.0, 45.0) * 10.0).round() / 10.0;
        self.auto_arrange_arc = false;
        self.active_preset = "custom".into();
        Ok(())
    }

    pub fn next_monitor_number(&self) -> usize {
        let mut n = 1usize;
        loop {
            let id = format!("xr-{n}");
            let out = format!("{OUTPUT_PREFIX}{n}");
            if !self
                .monitors
                .iter()
                .any(|m| m.id == id || m.output_name == out)
            {
                return n;
            }
            n += 1;
        }
    }

    pub fn add_monitor(
        &mut self,
        name: Option<String>,
        width: u32,
        height: u32,
        physical_width_m: f32,
    ) -> &VirtualMonitor {
        let n = self.next_monitor_number();
        let label = name.unwrap_or_else(|| format!("Screen {n}"));
        let mon = make_monitor(
            n,
            &label,
            width.clamp(640, 7680),
            height.clamp(480, 4320),
            physical_width_m.clamp(0.4, 6.0),
            self.global_distance_m.clamp(0.8, 6.0),
            0.35,
        );
        self.monitors.push(mon);
        self.active_preset = "custom".into();
        self.recompute_arc();
        self.monitors.last().expect("just pushed")
    }

    pub fn remove_monitor(&mut self, id: &str) -> Result<VirtualMonitor> {
        let Some(pos) = self
            .monitors
            .iter()
            .position(|m| m.id == id || m.output_name == id)
        else {
            bail!("monitor '{id}' not found");
        };
        let removed = self.monitors.remove(pos);
        self.active_preset = "custom".into();
        self.recompute_arc();
        Ok(removed)
    }

    pub fn swap_monitors(&mut self, id_a: &str, id_b: &str) -> Result<()> {
        let Some(a) = self
            .monitors
            .iter()
            .position(|m| m.id == id_a || m.output_name == id_a)
        else {
            bail!("monitor '{id_a}' not found");
        };
        let Some(b) = self
            .monitors
            .iter()
            .position(|m| m.id == id_b || m.output_name == id_b)
        else {
            bail!("monitor '{id_b}' not found");
        };
        self.monitors.swap(a, b);
        self.active_preset = "custom".into();
        self.recompute_arc();
        Ok(())
    }

    pub fn move_monitor(&mut self, id: &str, delta: isize) -> Result<()> {
        let Some(pos) = self
            .monitors
            .iter()
            .position(|m| m.id == id || m.output_name == id)
        else {
            bail!("monitor '{id}' not found");
        };
        let target = (pos as isize + delta).clamp(0, self.monitors.len().saturating_sub(1) as isize)
            as usize;
        if target != pos {
            let item = self.monitors.remove(pos);
            self.monitors.insert(target, item);
            self.active_preset = "custom".into();
            self.recompute_arc();
        }
        Ok(())
    }

    pub fn find_mut(&mut self, id: &str) -> Result<&mut VirtualMonitor> {
        self.monitors
            .iter_mut()
            .find(|m| m.id == id || m.output_name == id)
            .with_context(|| format!("monitor '{id}' not found"))
    }
}

fn make_monitor(
    index: usize,
    name: &str,
    width: u32,
    height: u32,
    physical_width_m: f32,
    distance_m: f32,
    curvature: f32,
) -> VirtualMonitor {
    VirtualMonitor {
        id: format!("xr-{index}"),
        name: name.to_string(),
        output_name: format!("{OUTPUT_PREFIX}{index}"),
        width,
        height,
        refresh_hz: 60.0,
        scale: 1.0,
        yaw_deg: 0.0,
        pitch_deg: 0.0,
        distance_m,
        physical_width_m,
        curvature,
        enabled: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triple_preset_is_symmetric() {
        let cfg = LayoutConfig::preset("triple").unwrap();
        assert_eq!(cfg.monitors.len(), 3);
        assert!(cfg.monitors[0].yaw_deg < -20.0);
        assert!(cfg.monitors[1].yaw_deg.abs() < 0.01);
        assert!(cfg.monitors[2].yaw_deg > 20.0);
        assert!((cfg.monitors[0].yaw_deg + cfg.monitors[2].yaw_deg).abs() < 0.2);
    }

    #[test]
    fn swap_and_move_recompute_arc() {
        let mut cfg = LayoutConfig::preset("triple").unwrap();
        cfg.swap_monitors("xr-1", "xr-3").unwrap();
        assert_eq!(cfg.monitors[0].id, "xr-3");
        assert_eq!(cfg.monitors[2].id, "xr-1");
        assert!(cfg.monitors[0].yaw_deg < 0.0);
        assert!(cfg.monitors[2].yaw_deg > 0.0);

        cfg.move_monitor("xr-3", 1).unwrap();
        assert_eq!(cfg.monitors[1].id, "xr-3");
        // Leftmost is xr-2 (1.65m), rightmost is xr-1 (1.55m), so middle sits near 0°
        assert!(cfg.monitors[1].yaw_deg.abs() < 2.0);
        assert!(cfg.monitors[0].yaw_deg < cfg.monitors[1].yaw_deg);
        assert!(cfg.monitors[1].yaw_deg < cfg.monitors[2].yaw_deg);
    }

    #[test]
    fn add_and_remove_assigns_unique_outputs() {
        let mut cfg = LayoutConfig::preset("ultrawide").unwrap();
        cfg.add_monitor(Some("Side".into()), 1920, 1080, 1.5);
        assert_eq!(cfg.monitors.len(), 2);
        assert_eq!(cfg.monitors[1].output_name, "OMAGLASS-2");
        cfg.remove_monitor("xr-1").unwrap();
        assert_eq!(cfg.monitors.len(), 1);
        assert_eq!(cfg.monitors[0].output_name, "OMAGLASS-2");
    }
}
