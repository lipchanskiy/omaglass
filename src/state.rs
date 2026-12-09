use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    Idle,
    VirtualOnly,
    Preview,
    Glasses,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RuntimeState {
    pub mode: SessionMode,
    pub daemon_pid: Option<u32>,
    pub glasses_connected: bool,
    pub glasses_model: Option<String>,
    pub glasses_output: Option<String>,
    pub imu_active: bool,
    pub active_outputs: Vec<String>,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub roll_deg: f32,
    pub fps: f32,
    pub last_error: Option<String>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            mode: SessionMode::Idle,
            daemon_pid: None,
            glasses_connected: false,
            glasses_model: None,
            glasses_output: None,
            imu_active: false,
            active_outputs: Vec::new(),
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            fps: 0.0,
            last_error: None,
        }
    }
}

impl RuntimeState {
    pub fn state_path() -> PathBuf {
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let home = std::env::var_os("HOME").unwrap_or_default();
                PathBuf::from(home).join(".local").join("state")
            });
        base.join("omaglass").join("state.json")
    }

    pub fn load_or_default() -> Self {
        let path = Self::state_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut st: Self = serde_json::from_str(&raw).unwrap_or_default();
        // Verify daemon PID is still alive; avoid stale preview/glasses state.
        if let Some(pid) = st.daemon_pid
            && !process_alive(pid)
        {
            st.daemon_pid = None;
            st.imu_active = false;
            st.fps = 0.0;
            if matches!(st.mode, SessionMode::Preview | SessionMode::Glasses) {
                st.mode = if st.active_outputs.is_empty() {
                    SessionMode::Idle
                } else {
                    SessionMode::VirtualOnly
                };
            }
        }
        st
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::state_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }
}

pub fn process_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

pub fn send_signal(pid: u32, sig: i32) -> bool {
    if !process_alive(pid) {
        return false;
    }
    unsafe { libc::kill(pid as libc::pid_t, sig) == 0 }
}
