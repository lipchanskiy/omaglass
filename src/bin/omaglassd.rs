use anyhow::Result;
use clap::Parser;
use omaglass::config::LayoutConfig;
use omaglass::hyprland;
use omaglass::imu::rokid;
use omaglass::renderer::{RenderTarget, run_session};
use omaglass::state::{RuntimeState, SessionMode};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static STOP_FLAG: AtomicBool = AtomicBool::new(false);
static RECENTER_FLAG: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_stop(_sig: libc::c_int) {
    STOP_FLAG.store(true, Ordering::Relaxed);
}

extern "C" fn handle_recenter(_sig: libc::c_int) {
    RECENTER_FLAG.store(true, Ordering::Relaxed);
}

fn install_signal_handlers() {
    unsafe {
        libc::signal(libc::SIGINT, handle_stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, handle_stop as *const () as libc::sighandler_t);
        libc::signal(
            libc::SIGUSR1,
            handle_recenter as *const () as libc::sighandler_t,
        );
    }
}

#[derive(Debug, Parser)]
#[command(name = "omaglassd", about = "OmaGlass 3DoF XR Virtual Monitor Daemon")]
struct Args {
    /// Run interactive 3D Preview window on the current screen (no AR glasses needed)
    #[arg(long)]
    preview: bool,

    /// Run fullscreen XR overlay on connected AR glasses
    #[arg(long)]
    glasses: bool,

    /// Explicit Hyprland/Wayland output name for glasses (e.g., DP-1)
    #[arg(long)]
    output: Option<String>,

    /// Watch for Rokid Max 2 plug/unplug events and manage XR sessions automatically
    #[arg(long)]
    watch: bool,

    /// Preview window width
    #[arg(long, default_value_t = 1280)]
    width: u32,

    /// Preview window height
    #[arg(long, default_value_t = 720)]
    height: u32,

    /// Do not remove virtual OMAGLASS-* outputs when exiting
    #[arg(long)]
    keep_outputs: bool,
}

fn main() -> Result<()> {
    install_signal_handlers();
    let args = Args::parse();

    let stop = Arc::new(AtomicBool::new(false));
    let recenter = Arc::new(AtomicBool::new(false));

    // Mirror C signal atomics into the session Arc flags.
    let stop_bridge = Arc::clone(&stop);
    let recenter_bridge = Arc::clone(&recenter);
    std::thread::spawn(move || {
        loop {
            if STOP_FLAG.load(Ordering::Relaxed) {
                stop_bridge.store(true, Ordering::Relaxed);
                break;
            }
            if RECENTER_FLAG.swap(false, Ordering::Relaxed) {
                recenter_bridge.store(true, Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });

    if args.watch {
        run_watcher(stop, recenter)?;
    } else if args.glasses {
        run_glasses_once(args.output, args.keep_outputs, stop, recenter)?;
    } else {
        // Default to Preview Mode if no flag is specified.
        run_preview(args.width, args.height, args.keep_outputs, stop, recenter)?;
    }

    Ok(())
}

fn run_preview(
    width: u32,
    height: u32,
    keep_outputs: bool,
    stop: Arc<AtomicBool>,
    recenter: Arc<AtomicBool>,
) -> Result<()> {
    let cfg = LayoutConfig::load_or_create()?;
    let active_outputs = hyprland::sync_virtual_monitors(&cfg)?;

    let mut st = RuntimeState {
        mode: SessionMode::Preview,
        daemon_pid: Some(std::process::id()),
        active_outputs: active_outputs.clone(),
        imu_active: cfg.dof_enabled,
        ..Default::default()
    };
    st.save()?;

    let res = run_session(
        RenderTarget::PreviewWindow { width, height },
        cfg,
        stop,
        recenter,
    );

    if !keep_outputs {
        let _ = hyprland::teardown_virtual_monitors();
        st.active_outputs.clear();
        st.mode = SessionMode::Idle;
    } else {
        st.mode = SessionMode::VirtualOnly;
    }
    st.daemon_pid = None;
    st.imu_active = false;
    st.fps = 0.0;
    if let Err(ref e) = res {
        st.last_error = Some(e.to_string());
    }
    let _ = st.save();

    res
}

fn run_glasses_once(
    explicit_output: Option<String>,
    keep_outputs: bool,
    stop: Arc<AtomicBool>,
    recenter: Arc<AtomicBool>,
) -> Result<()> {
    let cfg = LayoutConfig::load_or_create()?;
    let monitors = hyprland::list_monitors()?;
    let output_name = match explicit_output {
        Some(o) => o,
        None => hyprland::find_rokid_output(&monitors)
            .map(|m| m.name.clone())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no Rokid display detected in Hyprland monitors (pass --output DP-1 to force)"
                )
            })?,
    };

    let active_outputs = hyprland::sync_virtual_monitors(&cfg)?;
    let mut st = RuntimeState {
        mode: SessionMode::Glasses,
        daemon_pid: Some(std::process::id()),
        glasses_connected: true,
        glasses_model: Some("Rokid Max 2".into()),
        glasses_output: Some(output_name.clone()),
        imu_active: cfg.dof_enabled,
        active_outputs,
        ..Default::default()
    };
    st.save()?;

    let res = run_session(
        RenderTarget::GlassesOverlay { output_name },
        cfg,
        stop,
        recenter,
    );

    if !keep_outputs {
        let _ = hyprland::teardown_virtual_monitors();
        st.active_outputs.clear();
        st.mode = SessionMode::Idle;
    } else {
        st.mode = SessionMode::VirtualOnly;
    }
    st.daemon_pid = None;
    st.glasses_connected = false;
    st.glasses_output = None;
    st.imu_active = false;
    st.fps = 0.0;
    let _ = st.save();

    res
}

fn run_watcher(stop: Arc<AtomicBool>, recenter: Arc<AtomicBool>) -> Result<()> {
    eprintln!("omaglassd: watching for Rokid Max 2 connection...");
    while !stop.load(Ordering::Relaxed) {
        let cfg = LayoutConfig::load_or_create().unwrap_or_default();
        let rokid_hid = rokid::probe_rokid_devices().unwrap_or_default();
        let monitors = hyprland::list_monitors().unwrap_or_default();
        let rokid_out = hyprland::find_rokid_output(&monitors);

        let mut st = RuntimeState::load_or_default();
        st.glasses_connected = !rokid_hid.is_empty() || rokid_out.is_some();
        st.glasses_model = rokid_hid.first().map(|d| d.model.clone());
        st.glasses_output = rokid_out.map(|m| m.name.clone());
        let _ = st.save();

        if cfg.auto_start_on_plug
            && let Some(out) = rokid_out
        {
            eprintln!("omaglassd: detected Rokid display on {}", out.name);
            let _ = run_glasses_once(
                Some(out.name.clone()),
                false,
                Arc::clone(&stop),
                Arc::clone(&recenter),
            );
        }

        std::thread::sleep(Duration::from_secs(2));
    }
    Ok(())
}
