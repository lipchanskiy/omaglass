use super::{ImuSample, ImuSource, Madgwick3Dof, Orientation};
use anyhow::{Context, Result, bail};
use hidapi::{HidApi, HidDevice};
use serde::Serialize;
use std::time::Instant;

pub const ROKID_VID: u16 = 0x04d2;
pub const ROKID_MAX2_PID: u16 = 0x2002;
pub const ROKID_MAX_PID: u16 = 0x162f;

#[derive(Debug, Clone, Serialize)]
pub struct RokidDeviceInfo {
    pub vid: u16,
    pub pid: u16,
    pub product: String,
    pub manufacturer: String,
    pub interface_number: i32,
    pub usage_page: u16,
    pub path: String,
    pub model: String,
}

/// Scans USB HID devices for Rokid Max 2 (`04d2:2002`) or Rokid Max/Air (`04d2:162f`).
pub fn probe_rokid_devices() -> Result<Vec<RokidDeviceInfo>> {
    let api = HidApi::new().context("failed initializing hidapi")?;
    let mut found = Vec::new();
    for dev in api.device_list() {
        let vid = dev.vendor_id();
        let pid = dev.product_id();
        if vid != ROKID_VID || (pid != ROKID_MAX2_PID && pid != ROKID_MAX_PID) {
            continue;
        }
        let product = dev.product_string().unwrap_or_default().to_string();
        let manufacturer = dev.manufacturer_string().unwrap_or_default().to_string();
        // VID 04d2 is shared by some unrelated MCUs; verify product string when PID is 162f.
        if pid == ROKID_MAX_PID && !product.to_lowercase().contains("rokid") {
            continue;
        }
        let model = if pid == ROKID_MAX2_PID || product.to_lowercase().contains("max2") {
            "Rokid Max 2".to_string()
        } else if product.to_lowercase().contains("max") {
            "Rokid Max".to_string()
        } else {
            "Rokid AR".to_string()
        };
        found.push(RokidDeviceInfo {
            vid,
            pid,
            product,
            manufacturer,
            interface_number: dev.interface_number(),
            usage_page: dev.usage_page(),
            path: dev.path().to_string_lossy().into_owned(),
            model,
        });
    }
    Ok(found)
}

/// Native open-source USB HID IMU driver for Rokid Max 2 / Rokid Max (works on ARM64 / aarch64).
pub struct RokidImu {
    device: HidDevice,
    model_name: &'static str,
    filter: Madgwick3Dof,
    last_packet: Instant,
    recentered_once: bool,
    buf: [u8; 64],
}

impl RokidImu {
    pub fn open_first() -> Result<Self> {
        let api = HidApi::new().context("failed initializing hidapi")?;
        let devices = probe_rokid_devices()?;
        if devices.is_empty() {
            bail!("no Rokid Max / Max 2 USB HID devices found (VID 04d2, PID 2002 or 162f)");
        }
        // Prefer vendor raw HID interface (typically interface 2 or non-keyboard usage page).
        let preferred = devices
            .iter()
            .find(|d| d.interface_number == 2 || d.usage_page >= 0xff00)
            .unwrap_or(&devices[0]);

        let c_path = std::ffi::CString::new(preferred.path.as_str())
            .context("invalid hidraw path")?;
        let device = api
            .open_path(&c_path)
            .with_context(|| {
                format!(
                    "failed opening {} ({}) — make sure udev/99-rokid-max2.rules is installed",
                    preferred.model, preferred.path
                )
            })?;
        device.set_blocking_mode(false)?;

        let model_name = if preferred.pid == ROKID_MAX2_PID {
            "Rokid Max 2"
        } else {
            "Rokid Max"
        };

        Ok(Self {
            device,
            model_name,
            filter: Madgwick3Dof::default(),
            last_packet: Instant::now(),
            recentered_once: false,
            buf: [0u8; 64],
        })
    }

    /// Reads raw HID packets for diagnostics when bringing up a new firmware revision.
    pub fn read_raw_packet(&mut self, timeout_ms: i32) -> Result<Option<Vec<u8>>> {
        let n = self.device.read_timeout(&mut self.buf, timeout_ms)?;
        if n == 0 {
            Ok(None)
        } else {
            Ok(Some(self.buf[..n].to_vec()))
        }
    }

    /// Parses standard Rokid 64-byte IMU HID report (Report ID 0x11: f32 accel + f32 gyro).
    fn parse_imu_packet(packet: &[u8]) -> Option<([f32; 3], [f32; 3])> {
        if packet.len() < 44 {
            return None;
        }
        // Rokid Max / Max 2 IMU stream uses report ID 0x11 or 0x04 depending on firmware:
        // [0] report_id, [1..9] timestamp_ns, [9..21] accel (3x f32), [21..33] gyro (3x f32)
        // Alternative layout: [0] 0x11, [4..16] accel, [16..28] gyro.
        let (accel_off, gyro_off) = match packet[0] {
            0x11 => (9usize, 21usize),
            0x04 => (9usize, 21usize),
            _ => return None,
        };
        let ax = f32::from_le_bytes(packet[accel_off..accel_off + 4].try_into().ok()?);
        let ay = f32::from_le_bytes(packet[accel_off + 4..accel_off + 8].try_into().ok()?);
        let az = f32::from_le_bytes(packet[accel_off + 8..accel_off + 12].try_into().ok()?);
        let gx = f32::from_le_bytes(packet[gyro_off..gyro_off + 4].try_into().ok()?);
        let gy = f32::from_le_bytes(packet[gyro_off + 4..gyro_off + 8].try_into().ok()?);
        let gz = f32::from_le_bytes(packet[gyro_off + 8..gyro_off + 12].try_into().ok()?);

        if !(ax.is_finite()
            && ay.is_finite()
            && az.is_finite()
            && gx.is_finite()
            && gy.is_finite()
            && gz.is_finite())
        {
            return None;
        }
        Some(([ax, ay, az], [gx, gy, gz]))
    }
}

impl ImuSource for RokidImu {
    fn poll(&mut self) -> Option<Orientation> {
        let mut updated = false;
        // Drain queued HID packets to keep motion-to-photon latency minimal.
        for _ in 0..16 {
            let Ok(n) = self.device.read(&mut self.buf) else {
                break;
            };
            if n == 0 {
                break;
            }
            if let Some((accel, gyro)) = Self::parse_imu_packet(&self.buf[..n]) {
                let now = Instant::now();
                let dt_s = now.duration_since(self.last_packet).as_secs_f32();
                self.last_packet = now;
                self.filter.update(ImuSample {
                    gyro_rad_s: gyro,
                    accel_m_s2: accel,
                    dt_s,
                });
                updated = true;
            }
        }
        if updated {
            if !self.recentered_once {
                self.filter.recenter();
                self.recentered_once = true;
            }
            Some(self.filter.orientation())
        } else {
            None
        }
    }

    fn recenter(&mut self) {
        self.filter.recenter();
    }

    fn name(&self) -> &'static str {
        self.model_name
    }
}
