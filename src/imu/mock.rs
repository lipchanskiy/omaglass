use super::{ImuSource, Orientation};

/// Software-driven simulated 3DoF IMU for Preview Mode before AR glasses arrive.
/// Allows testing yaw/pitch/roll with mouse drag or keyboard arrows.
#[derive(Debug, Default)]
pub struct MockImu {
    target: Orientation,
    current: Orientation,
}

impl MockImu {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_delta(&mut self, dyaw: f32, dpitch: f32, droll: f32) {
        self.target.yaw_deg = (self.target.yaw_deg + dyaw).clamp(-175.0, 175.0);
        self.target.pitch_deg = (self.target.pitch_deg + dpitch).clamp(-75.0, 75.0);
        self.target.roll_deg = (self.target.roll_deg + droll).clamp(-45.0, 45.0);
    }

    pub fn set_target(&mut self, orientation: Orientation) {
        self.target = orientation;
    }

    pub fn step(&mut self, smoothing: f32) -> Orientation {
        let a = smoothing.clamp(0.05, 1.0);
        self.current.yaw_deg += (self.target.yaw_deg - self.current.yaw_deg) * a;
        self.current.pitch_deg += (self.target.pitch_deg - self.current.pitch_deg) * a;
        self.current.roll_deg += (self.target.roll_deg - self.current.roll_deg) * a;
        self.current
    }
}

impl ImuSource for MockImu {
    fn poll(&mut self) -> Option<Orientation> {
        Some(self.step(0.35))
    }

    fn recenter(&mut self) {
        self.target = Orientation::default();
    }

    fn name(&self) -> &'static str {
        "Mock 3DoF Simulator"
    }
}
