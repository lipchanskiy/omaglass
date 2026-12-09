use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use omaglass::config::{LayoutConfig, OUTPUT_PREFIX};
use omaglass::hyprland;
use omaglass::imu::{ImuSource, rokid};
use omaglass::state::{RuntimeState, SessionMode, process_alive, send_signal};
use serde::Serialize;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Parser)]
#[command(name = "omaglass", about = "OmaGlass CLI: virtual XR monitors & Rokid Max 2 control for Omarchy")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Print current layout config and runtime state
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Apply a built-in virtual monitor preset (triple, ultrawide, dual-main, ring)
    Preset { name: String },
    /// Manage individual virtual monitors
    Monitor {
        #[command(subcommand)]
        action: MonitorCmd,
    },
    /// Change global XR layout settings
    Setting {
        key: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Create/update Hyprland headless outputs matching layout.json
    Apply,
    /// Stop running session and remove all OMAGLASS-* virtual outputs from Hyprland
    Teardown,
    /// Control 3D Preview Mode (works without physical AR glasses)
    Preview { action: String },
    /// Recenter 3DoF orientation in the active session
    Recenter,
    /// Probe connected Rokid USB HID IMU devices
    Imu {
        #[command(subcommand)]
        action: ImuCmd,
    },
}

#[derive(Debug, Subcommand)]
enum MonitorCmd {
    /// Add a new virtual monitor
    Add {
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
        #[arg(long, default_value_t = 1.65)]
        size: f32,
    },
    /// Remove a virtual monitor by id (e.g. xr-2)
    Remove { id: String },
    /// Swap two virtual monitors by id
    Swap { id_a: String, id_b: String },
    /// Move a virtual monitor left or right in the order
    Move { id: String, direction: String },
    /// Place a virtual monitor manually at (yaw, pitch) degrees (disables auto-arc)
    Place {
        id: String,
        #[arg(allow_hyphen_values = true)]
        yaw: f32,
        #[arg(allow_hyphen_values = true)]
        pitch: f32,
    },
    /// Focus a virtual monitor in Hyprland (creates outputs first if needed)
    Focus { id: String },
    /// Move the currently active Hyprland window onto this virtual monitor
    SendActive { id: String },
    /// Update properties of a virtual monitor
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        width: Option<u32>,
        #[arg(long)]
        height: Option<u32>,
        #[arg(long)]
        size: Option<f32>,
        #[arg(long)]
        distance: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        pitch: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        yaw: Option<f32>,
        #[arg(long)]
        curve: Option<f32>,
        #[arg(long)]
        scale: Option<f32>,
        #[arg(long)]
        enabled: Option<bool>,
    },
}

#[derive(Debug, Subcommand)]
enum ImuCmd {
    /// Detect Rokid Max / Max 2 USB HID interfaces
    Probe {
        /// Optionally read and hex-dump N raw HID packets
        #[arg(long, default_value_t = 0)]
        dump: usize,
    },
}

#[derive(Serialize)]
struct StatusPayload {
    config: LayoutConfig,
    state: RuntimeState,
    rokid_hid_count: usize,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Cmd::Status { json } => cmd_status(json),
        Cmd::Preset { name } => cmd_preset(&name),
        Cmd::Monitor { action } => cmd_monitor(action),
        Cmd::Setting { key, value } => cmd_setting(&key, &value),
        Cmd::Apply => cmd_apply(),
        Cmd::Teardown => cmd_teardown(),
        Cmd::Preview { action } => cmd_preview(&action),
        Cmd::Recenter => cmd_recenter(),
        Cmd::Imu { action } => cmd_imu(action),
    }
}

fn refresh_state_with_hyprland() -> Result<RuntimeState> {
    let mut st = RuntimeState::load_or_default();
    if let Ok(monitors) = hyprland::list_monitors() {
        st.active_outputs = monitors
            .iter()
            .filter(|m| m.name.starts_with(OUTPUT_PREFIX))
            .map(|m| m.name.clone())
            .collect();
        if let Some(rokid_out) = hyprland::find_rokid_output(&monitors) {
            st.glasses_connected = true;
            st.glasses_output = Some(rokid_out.name.clone());
        }
        if st.daemon_pid.is_none() {
            st.mode = if st.active_outputs.is_empty() {
                SessionMode::Idle
            } else {
                SessionMode::VirtualOnly
            };
        }
    }
    if let Ok(devs) = rokid::probe_rokid_devices()
        && let Some(first) = devs.first()
    {
        st.glasses_connected = true;
        st.glasses_model = Some(first.model.clone());
    }
    st.save()?;
    Ok(st)
}

fn sync_if_active(cfg: &LayoutConfig) -> Result<()> {
    let st = RuntimeState::load_or_default();
    if !st.active_outputs.is_empty() || st.daemon_pid.is_some() {
        let active = hyprland::sync_virtual_monitors(cfg)?;
        let mut updated = st;
        updated.active_outputs = active;
        updated.save()?;
    }
    Ok(())
}

fn cmd_status(json: bool) -> Result<()> {
    let cfg = LayoutConfig::load_or_create()?;
    let st = refresh_state_with_hyprland()?;
    let rokid_hid_count = rokid::probe_rokid_devices().map(|d| d.len()).unwrap_or(0);

    if json {
        let payload = StatusPayload {
            config: cfg,
            state: st,
            rokid_hid_count,
        };
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "OmaGlass | mode={:?} | preset={} | 3DoF={} | glasses={} | active_outputs={}",
            st.mode,
            cfg.active_preset,
            cfg.dof_enabled,
            st.glasses_model.as_deref().unwrap_or("none"),
            st.active_outputs.len()
        );
        for (i, m) in cfg.monitors.iter().enumerate() {
            println!(
                "  [{}] {} ({}) {}x{} | size={:.2}m @ {:.1}m | yaw={:+.1}° pitch={:+.1}° curve={:.0}% | {}",
                i + 1,
                m.id,
                m.name,
                m.width,
                m.height,
                m.physical_width_m,
                m.distance_m,
                m.yaw_deg,
                m.pitch_deg + cfg.global_elevation_deg,
                m.curvature * 100.0,
                if m.enabled { "on" } else { "off" }
            );
        }
    }
    Ok(())
}

fn cmd_preset(name: &str) -> Result<()> {
    let cfg = LayoutConfig::preset(name)?;
    cfg.save()?;
    sync_if_active(&cfg)?;
    println!("Preset set to '{name}' ({} monitors)", cfg.monitors.len());
    Ok(())
}

fn cmd_monitor(action: MonitorCmd) -> Result<()> {
    let mut cfg = LayoutConfig::load_or_create()?;
    match action {
        MonitorCmd::Add {
            name,
            width,
            height,
            size,
        } => {
            let added = cfg.add_monitor(name, width, height, size).clone();
            cfg.save()?;
            sync_if_active(&cfg)?;
            println!(
                "Added {} ({}) {}x{}",
                added.id, added.name, added.width, added.height
            );
        }
        MonitorCmd::Remove { id } => {
            let removed = cfg.remove_monitor(&id)?;
            cfg.save()?;
            sync_if_active(&cfg)?;
            println!("Removed {} ({})", removed.id, removed.name);
        }
        MonitorCmd::Swap { id_a, id_b } => {
            cfg.swap_monitors(&id_a, &id_b)?;
            cfg.save()?;
            sync_if_active(&cfg)?;
            println!("Swapped {id_a} <-> {id_b}");
        }
        MonitorCmd::Move { id, direction } => {
            let delta = match direction.as_str() {
                "left" | "up" | "-1" => -1,
                "right" | "down" | "+1" | "1" => 1,
                other => bail!("invalid direction '{other}', use 'left' or 'right'"),
            };
            cfg.move_monitor(&id, delta)?;
            cfg.save()?;
            sync_if_active(&cfg)?;
            println!("Moved {id} {direction}");
        }
        MonitorCmd::Place { id, yaw, pitch } => {
            cfg.place_monitor(&id, yaw, pitch)?;
            cfg.save()?;
            sync_if_active(&cfg)?;
            println!("Placed {id} at yaw={yaw:+.1}°, pitch={pitch:+.1}°");
        }
        MonitorCmd::Focus { id } => {
            let out_name = cfg.find_mut(&id)?.output_name.clone();
            let st = RuntimeState::load_or_default();
            if !st.active_outputs.contains(&out_name) {
                cmd_apply()?;
            }
            hyprland::focus_monitor(&out_name)?;
            println!("Focused {out_name}");
        }
        MonitorCmd::SendActive { id } => {
            let out_name = cfg.find_mut(&id)?.output_name.clone();
            let st = RuntimeState::load_or_default();
            if !st.active_outputs.contains(&out_name) {
                cmd_apply()?;
            }
            hyprland::move_active_window_to(&out_name)?;
            println!("Moved active window to {out_name}");
        }
        MonitorCmd::Update {
            id,
            name,
            width,
            height,
            size,
            distance,
            pitch,
            yaw,
            curve,
            scale,
            enabled,
        } => {
            let mut manual_yaw = false;
            {
                let m = cfg.find_mut(&id)?;
                if let Some(v) = name {
                    m.name = v.chars().take(32).collect();
                }
                if let Some(v) = width {
                    m.width = v.clamp(640, 7680);
                }
                if let Some(v) = height {
                    m.height = v.clamp(480, 4320);
                }
                if let Some(v) = size {
                    m.physical_width_m = v.clamp(0.4, 6.0);
                }
                if let Some(v) = distance {
                    m.distance_m = v.clamp(0.8, 6.0);
                }
                if let Some(v) = pitch {
                    m.pitch_deg = v.clamp(-45.0, 45.0);
                }
                if let Some(v) = yaw {
                    m.yaw_deg = v.clamp(-175.0, 175.0);
                    manual_yaw = true;
                }
                if let Some(v) = curve {
                    m.curvature = v.clamp(0.0, 1.0);
                }
                if let Some(v) = scale {
                    m.scale = v.clamp(0.5, 3.0);
                }
                if let Some(v) = enabled {
                    m.enabled = v;
                }
            }
            if manual_yaw {
                cfg.auto_arrange_arc = false;
            } else {
                cfg.recompute_arc();
            }
            cfg.active_preset = "custom".into();
            cfg.save()?;
            sync_if_active(&cfg)?;
            println!("Updated monitor {id}");
        }
    }
    Ok(())
}

fn parse_bool(v: &str) -> Result<bool> {
    match v.to_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Ok(true),
        "0" | "false" | "off" | "no" => Ok(false),
        _ => bail!("invalid boolean '{v}'"),
    }
}

fn cmd_setting(key: &str, value: &str) -> Result<()> {
    let mut cfg = LayoutConfig::load_or_create()?;
    match key {
        "dof" => cfg.dof_enabled = parse_bool(value)?,
        "smooth-follow" => cfg.smooth_follow = parse_bool(value)?,
        "auto-start" => cfg.auto_start_on_plug = parse_bool(value)?,
        "auto-arrange" => {
            cfg.auto_arrange_arc = parse_bool(value)?;
            cfg.recompute_arc();
        }
        "elevation" => cfg.global_elevation_deg = value.parse::<f32>()?.clamp(-30.0, 30.0),
        "distance" => {
            let d = value.parse::<f32>()?.clamp(0.8, 6.0);
            cfg.global_distance_m = d;
            for m in &mut cfg.monitors {
                m.distance_m = d;
            }
            cfg.recompute_arc();
        }
        "gap" => {
            cfg.gap_deg = value.parse::<f32>()?.clamp(0.0, 25.0);
            cfg.recompute_arc();
        }
        "fov" => cfg.fov_deg = value.parse::<f32>()?.clamp(30.0, 90.0),
        other => bail!("unknown setting '{other}'"),
    }
    cfg.save()?;
    println!("Set {key} = {value}");
    Ok(())
}

fn cmd_apply() -> Result<()> {
    let cfg = LayoutConfig::load_or_create()?;
    let active = hyprland::sync_virtual_monitors(&cfg)?;
    let mut st = RuntimeState::load_or_default();
    st.active_outputs = active.clone();
    if st.daemon_pid.is_none() {
        st.mode = if active.is_empty() {
            SessionMode::Idle
        } else {
            SessionMode::VirtualOnly
        };
    }
    st.save()?;
    println!("Applied {} virtual outputs: {}", active.len(), active.join(", "));
    Ok(())
}

fn cmd_teardown() -> Result<()> {
    let mut st = RuntimeState::load_or_default();
    if let Some(pid) = st.daemon_pid
        && process_alive(pid)
    {
        send_signal(pid, libc::SIGTERM);
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let removed = hyprland::teardown_virtual_monitors()?;
    st.daemon_pid = None;
    st.mode = SessionMode::Idle;
    st.active_outputs.clear();
    st.imu_active = false;
    st.fps = 0.0;
    st.save()?;
    println!("Removed {} virtual outputs", removed.len());
    Ok(())
}

fn resolve_daemon_bin() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("omaglassd");
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from("omaglassd")
}

fn cmd_preview(action: &str) -> Result<()> {
    let st = RuntimeState::load_or_default();
    let running_pid = st.daemon_pid.filter(|&pid| process_alive(pid));

    match action {
        "start" => {
            if running_pid.is_some() {
                println!("OmaGlass daemon already running");
                return Ok(());
            }
            let daemon = resolve_daemon_bin();
            Command::new(&daemon)
                .arg("--preview")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("failed launching {}", daemon.display()))?;
            println!("Started OmaGlass 3D Preview");
        }
        "stop" => {
            if let Some(pid) = running_pid {
                send_signal(pid, libc::SIGTERM);
                println!("Stopped OmaGlass daemon (pid {pid})");
            } else {
                let _ = cmd_teardown();
            }
        }
        "toggle" => {
            if running_pid.is_some() {
                cmd_preview("stop")?;
            } else {
                cmd_preview("start")?;
            }
        }
        other => bail!("invalid preview action '{other}', expected start|stop|toggle"),
    }
    Ok(())
}

fn cmd_recenter() -> Result<()> {
    let st = RuntimeState::load_or_default();
    if let Some(pid) = st.daemon_pid
        && send_signal(pid, libc::SIGUSR1)
    {
        println!("Sent recenter signal to omaglassd (pid {pid})");
    } else {
        println!("No active omaglassd session to recenter");
    }
    Ok(())
}

fn cmd_imu(action: ImuCmd) -> Result<()> {
    match action {
        ImuCmd::Probe { dump } => {
            let devs = rokid::probe_rokid_devices()?;
            if devs.is_empty() {
                println!("No Rokid Max / Max 2 HID devices found (VID 04d2, PID 2002 / 162f).");
                println!("When glasses arrive, install udev/99-rokid-max2.rules and re-run.");
                return Ok(());
            }
            println!("{}", serde_json::to_string_pretty(&devs)?);
            if dump > 0 {
                let mut imu = rokid::RokidImu::open_first()?;
                println!("Reading {dump} raw HID packets from {}...", imu.name());
                for i in 0..dump {
                    match imu.read_raw_packet(1000)? {
                        Some(pkt) => {
                            let hex: Vec<String> = pkt.iter().map(|b| format!("{b:02x}")).collect();
                            println!("[{i:02}] ({:2}B): {}", pkt.len(), hex.join(" "));
                        }
                        None => println!("[{i:02}] timeout"),
                    }
                }
            }
        }
    }
    Ok(())
}
