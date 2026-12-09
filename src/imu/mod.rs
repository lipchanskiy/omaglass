pub mod mock;
pub mod rokid;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Orientation {
    /// Yaw in degrees (+ = looking right, - = looking left)
    pub yaw_deg: f32,
    /// Pitch in degrees (+ = looking up, - = looking down)
    pub pitch_deg: f32,
    /// Roll in degrees (+ = tilting head right)
    pub roll_deg: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ImuSample {
    /// Angular velocity in rad/s (x, y, z)
    pub gyro_rad_s: [f32; 3],
    /// Linear acceleration in m/s^2 (x, y, z)
    pub accel_m_s2: [f32; 3],
    /// Delta time since previous sample in seconds
    pub dt_s: f32,
}

pub trait ImuSource: Send {
    fn poll(&mut self) -> Option<Orientation>;
    fn recenter(&mut self);
    fn name(&self) -> &'static str;
}

/// Compact 6-axis Madgwick AHRS filter for low-latency 3DoF head tracking
/// with reference quaternion recentering (eliminates accumulated yaw drift on demand).
#[derive(Debug, Clone)]
pub struct Madgwick3Dof {
    q: [f32; 4],        // [w, x, y, z]
    zero_inv: [f32; 4], // inverse of reference orientation on recenter
    beta: f32,
    gyro_bias: [f32; 3],
    bias_samples: u32,
}

impl Default for Madgwick3Dof {
    fn default() -> Self {
        Self::new(0.04)
    }
}

impl Madgwick3Dof {
    pub fn new(beta: f32) -> Self {
        Self {
            q: [1.0, 0.0, 0.0, 0.0],
            zero_inv: [1.0, 0.0, 0.0, 0.0],
            beta,
            gyro_bias: [0.0; 3],
            bias_samples: 0,
        }
    }

    pub fn update(&mut self, sample: ImuSample) -> Orientation {
        let dt = sample.dt_s.clamp(0.0005, 0.05);

        // Quick initial stillness bias estimation for first ~200 samples (~0.5s at 400Hz).
        let gyro_mag = (sample.gyro_rad_s[0].powi(2)
            + sample.gyro_rad_s[1].powi(2)
            + sample.gyro_rad_s[2].powi(2))
        .sqrt();
        if self.bias_samples < 200 && gyro_mag < 0.08 {
            let n = self.bias_samples as f32;
            for i in 0..3 {
                self.gyro_bias[i] = (self.gyro_bias[i] * n + sample.gyro_rad_s[i]) / (n + 1.0);
            }
            self.bias_samples += 1;
        }

        let gx = sample.gyro_rad_s[0] - self.gyro_bias[0];
        let gy = sample.gyro_rad_s[1] - self.gyro_bias[1];
        let gz = sample.gyro_rad_s[2] - self.gyro_bias[2];

        let [mut q0, mut q1, mut q2, mut q3] = self.q;

        // Rate of change of quaternion from gyroscope
        let mut qdot1 = 0.5 * (-q1 * gx - q2 * gy - q3 * gz);
        let mut qdot2 = 0.5 * (q0 * gx + q2 * gz - q3 * gy);
        let mut qdot3 = 0.5 * (q0 * gy - q1 * gz + q3 * gx);
        let mut qdot4 = 0.5 * (q0 * gz + q1 * gy - q2 * gx);

        // Gradient descent corrective step from accelerometer (when non-zero)
        let [mut ax, mut ay, mut az] = sample.accel_m_s2;
        let a_norm = (ax * ax + ay * ay + az * az).sqrt();
        if a_norm > 1e-4 {
            ax /= a_norm;
            ay /= a_norm;
            az /= a_norm;

            let _2q0 = 2.0 * q0;
            let _2q1 = 2.0 * q1;
            let _2q2 = 2.0 * q2;
            let _2q3 = 2.0 * q3;
            let _4q0 = 4.0 * q0;
            let _4q1 = 4.0 * q1;
            let _4q2 = 4.0 * q2;
            let _8q1 = 8.0 * q1;
            let _8q2 = 8.0 * q2;
            let q0q0 = q0 * q0;
            let q1q1 = q1 * q1;
            let q2q2 = q2 * q2;
            let q3q3 = q3 * q3;

            let s0 = _4q0 * q2q2 + _2q2 * ax + _4q0 * q1q1 - _2q1 * ay;
            let s1 = _4q1 * q3q3 - _2q3 * ax + 4.0 * q0q0 * q1 - _2q0 * ay - _4q1
                + _8q1 * q1q1
                + _8q1 * q2q2
                + _4q1 * az;
            let s2 = 4.0 * q0q0 * q2 + _2q0 * ax + _4q2 * q3q3 - _2q3 * ay - _4q2
                + _8q2 * q1q1
                + _8q2 * q2q2
                + _4q2 * az;
            let s3 = 4.0 * q1q1 * q3 - _2q1 * ax + 4.0 * q2q2 * q3 - _2q2 * ay;
            let s_norm = (s0 * s0 + s1 * s1 + s2 * s2 + s3 * s3).sqrt();
            if s_norm > 1e-6 {
                qdot1 -= self.beta * (s0 / s_norm);
                qdot2 -= self.beta * (s1 / s_norm);
                qdot3 -= self.beta * (s2 / s_norm);
                qdot4 -= self.beta * (s3 / s_norm);
            }
        }

        q0 += qdot1 * dt;
        q1 += qdot2 * dt;
        q2 += qdot3 * dt;
        q3 += qdot4 * dt;

        let norm = (q0 * q0 + q1 * q1 + q2 * q2 + q3 * q3).sqrt().max(1e-6);
        self.q = [q0 / norm, q1 / norm, q2 / norm, q3 / norm];
        self.orientation()
    }

    pub fn recenter(&mut self) {
        // Conjugate of unit quaternion is its inverse.
        self.zero_inv = [self.q[0], -self.q[1], -self.q[2], -self.q[3]];
    }

    pub fn orientation(&self) -> Orientation {
        let rel = quat_mul(self.zero_inv, self.q);
        quat_to_euler_deg(rel)
    }
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
        a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
    ]
}

fn quat_to_euler_deg(q: [f32; 4]) -> Orientation {
    let [w, x, y, z] = q;
    let sinr_cosp = 2.0 * (w * x + y * z);
    let cosr_cosp = 1.0 - 2.0 * (x * x + y * y);
    let roll = sinr_cosp.atan2(cosr_cosp);

    let sinp = (2.0 * (w * y - z * x)).clamp(-1.0, 1.0);
    let pitch = sinp.asin();

    let siny_cosp = 2.0 * (w * z + x * y);
    let cosy_cosp = 1.0 - 2.0 * (y * y + z * z);
    let yaw = siny_cosp.atan2(cosy_cosp);

    Orientation {
        yaw_deg: -yaw.to_degrees(),
        pitch_deg: pitch.to_degrees(),
        roll_deg: roll.to_degrees(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recenter_zeroes_orientation() {
        let mut filter = Madgwick3Dof::default();
        for _ in 0..100 {
            filter.update(ImuSample {
                gyro_rad_s: [0.0, 0.0, 0.5],
                accel_m_s2: [0.0, 0.0, 9.81],
                dt_s: 0.01,
            });
        }
        assert!(filter.orientation().yaw_deg.abs() > 10.0);
        filter.recenter();
        let after = filter.orientation();
        assert!(after.yaw_deg.abs() < 0.05);
        assert!(after.pitch_deg.abs() < 0.05);
        assert!(after.roll_deg.abs() < 0.05);
    }
}
