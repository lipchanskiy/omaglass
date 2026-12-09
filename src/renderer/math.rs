use crate::config::VirtualMonitor;

#[derive(Debug, Clone, Copy)]
pub struct Mat4(pub [f32; 16]);

impl Mat4 {
    pub fn identity() -> Self {
        Self([
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    pub fn perspective(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self {
        let f = 1.0 / (fov_y_rad * 0.5).tan();
        let nf = 1.0 / (near - far);
        Self([
            f / aspect.max(0.1), 0.0, 0.0, 0.0,
            0.0, f, 0.0, 0.0,
            0.0, 0.0, (far + near) * nf, -1.0,
            0.0, 0.0, 2.0 * far * near * nf, 0.0,
        ])
    }

    pub fn rotate_x(rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self([
            1.0, 0.0, 0.0, 0.0,
            0.0, c, s, 0.0,
            0.0, -s, c, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    pub fn rotate_y(rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self([
            c, 0.0, -s, 0.0,
            0.0, 1.0, 0.0, 0.0,
            s, 0.0, c, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    pub fn rotate_z(rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self([
            c, s, 0.0, 0.0,
            -s, c, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    pub fn mul(self, rhs: Self) -> Self {
        let a = self.0;
        let b = rhs.0;
        let mut out = [0.0f32; 16];
        for col in 0..4 {
            for row in 0..4 {
                out[col * 4 + row] = a[0 * 4 + row] * b[col * 4 + 0]
                    + a[1 * 4 + row] * b[col * 4 + 1]
                    + a[2 * 4 + row] * b[col * 4 + 2]
                    + a[3 * 4 + row] * b[col * 4 + 3];
            }
        }
        Self(out)
    }

    /// View matrix for a head-centered 3DoF camera looking down -Z.
    pub fn head_view(yaw_deg: f32, pitch_deg: f32, roll_deg: f32) -> Self {
        // Camera rotates by (yaw, pitch, roll), so world rotates by inverse.
        Self::rotate_z(-roll_deg.to_radians())
            .mul(Self::rotate_x(-pitch_deg.to_radians()))
            .mul(Self::rotate_y(yaw_deg.to_radians()))
    }
}

/// Builds a triangle-strip mesh of `(x, y, z, u, v)` vertices for a virtual monitor
/// positioned on a viewer-centered sphere/cylinder.
pub fn build_monitor_mesh(
    mon: &VirtualMonitor,
    global_elevation_deg: f32,
    segments: usize,
) -> Vec<f32> {
    let segs = segments.max(1);
    let mut verts = Vec::with_capacity((segs + 1) * 2 * 5);

    let dist = mon.distance_m.max(0.5);
    let width = mon.physical_width_m.max(0.2);
    let height = mon.physical_height_m().max(0.15);
    let curve = mon.curvature.clamp(0.0, 1.0);

    let center_yaw = mon.yaw_deg.to_radians();
    let total_pitch = (mon.pitch_deg + global_elevation_deg).to_radians();
    let (sp, cp) = total_pitch.sin_cos();

    // Angular span if wrapped on cylinder of radius `dist`.
    let arc_span = width / dist;

    for i in 0..=segs {
        let u = (i as f32) / (segs as f32);
        let t = u - 0.5; // -0.5 .. +0.5

        // Blend between flat panel tangent at `center_yaw` and curved cylinder around viewer.
        let local_x_flat = t * width;
        let local_z_flat = -dist;

        let theta = t * arc_span;
        let local_x_curve = dist * theta.sin();
        let local_z_curve = -dist * theta.cos();

        let lx = local_x_flat * (1.0 - curve) + local_x_curve * curve;
        let lz = local_z_flat * (1.0 - curve) + local_z_curve * curve;

        for (v_coord, ly) in [(0.0f32, height * 0.5), (1.0f32, -height * 0.5)] {
            // Apply elevation pitch around X axis (positive pitch lifts screen upward).
            let py = ly * cp - lz * sp;
            let pz = ly * sp + lz * cp;

            // Apply horizontal yaw placement around Y axis (positive yaw places screen to the right).
            let (sy, cy) = center_yaw.sin_cos();
            let wx = lx * cy - pz * sy;
            let wz = lx * sy + pz * cy;

            verts.extend_from_slice(&[wx, py, wz, u, v_coord]);
        }
    }

    verts
}

/// Builds line segments for a faint spatial floor/horizon reference grid (used only in Preview Mode).
pub fn build_preview_grid() -> Vec<f32> {
    let mut pts = Vec::new();
    let y = -1.15f32;
    let r = 4.0f32;
    for i in -8..=8 {
        let f = (i as f32) * 0.5;
        pts.extend_from_slice(&[f, y, -r, f, y, r]);
        pts.extend_from_slice(&[-r, y, f, r, y, f]);
    }
    pts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LayoutConfig;

    #[test]
    fn center_monitor_sits_along_negative_z() {
        let cfg = LayoutConfig::preset("triple").unwrap();
        let center = &cfg.monitors[1];
        let verts = build_monitor_mesh(center, 0.0, 8);
        assert_eq!(verts.len(), 9 * 2 * 5);
        // Middle vertex should be near x=0, z=-distance
        let mid_idx = 4 * 2 * 5;
        assert!(verts[mid_idx].abs() < 0.05);
        assert!((verts[mid_idx + 2] + center.distance_m).abs() < 0.05);
    }
}
