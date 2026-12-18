//! Z-up orbit camera.

use glam::{Mat4, Vec3};
use mesh::Aabb;

const MIN_PITCH: f32 = -89.0_f32.to_radians();
const MAX_PITCH: f32 = 89.0_f32.to_radians();

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbitCamera {
    /// Point the camera orbits around and looks at.
    pub target: Vec3,
    /// Rotation around +Z, radians. 0 looks from +X towards the target.
    pub yaw: f32,
    /// Elevation above the XY plane, radians.
    pub pitch: f32,
    /// Distance from target to eye, mm.
    pub distance: f32,
    /// Vertical field of view, radians.
    pub fov_y: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            yaw: (-60.0f32).to_radians(),
            pitch: 30.0f32.to_radians(),
            distance: 400.0,
            fov_y: 40.0f32.to_radians(),
        }
    }
}

impl OrbitCamera {
    /// A camera looking at the middle of a bed of the given size.
    pub fn for_bed(bed_size: [f32; 2]) -> Self {
        let mut cam = Self::default();
        cam.frame(&Aabb::new([0.0, 0.0, 0.0], [bed_size[0], bed_size[1], 0.0]));
        cam
    }

    pub fn eye(&self) -> Vec3 {
        let (sp, cp) = self.pitch.sin_cos();
        let (sy, cy) = self.yaw.sin_cos();
        self.target + self.distance * Vec3::new(cp * cy, cp * sy, sp)
    }

    pub fn view(&self) -> Mat4 {
        Mat4::look_at_rh(self.eye(), self.target, Vec3::Z)
    }

    pub fn projection(&self, aspect: f32) -> Mat4 {
        let near = (self.distance * 0.01).max(0.01);
        let far = self.distance * 100.0 + 1000.0;
        Mat4::perspective_rh(self.fov_y, aspect.max(1e-3), near, far)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    /// Rotates around the target by a mouse delta in logical pixels.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        const RAD_PER_PX: f32 = 0.008;
        self.yaw -= dx * RAD_PER_PX;
        self.pitch = (self.pitch + dy * RAD_PER_PX).clamp(MIN_PITCH, MAX_PITCH);
    }

    /// Moves the target in the view plane so the scene follows the cursor.
    /// `viewport_height` is in the same units as `dx`/`dy`.
    pub fn pan(&mut self, dx: f32, dy: f32, viewport_height: f32) {
        let world_per_px = 2.0 * self.distance * (self.fov_y * 0.5).tan() / viewport_height.max(1.0);
        let forward = (self.target - self.eye()).normalize();
        let right = forward.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = right.cross(forward);
        self.target += (-right * dx + up * dy) * world_per_px;
    }

    /// Positive `steps` zoom in. One wheel notch is about one step.
    pub fn zoom(&mut self, steps: f32) {
        self.distance = (self.distance * 0.88f32.powf(steps)).clamp(1.0, 20_000.0);
    }

    /// Centres the target on `bounds` and backs off until it fits the view.
    pub fn frame(&mut self, bounds: &Aabb) {
        let c = bounds.center();
        let s = bounds.size();
        self.target = Vec3::new(c[0], c[1], c[2]);
        let radius = 0.5 * (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt();
        self.distance = (radius.max(5.0) / (self.fov_y * 0.5).sin()) * 1.1;
    }

    /// World-space ray through a point of the viewport, for picking.
    /// `x`, `y` are from the top-left, in the same units as `width`/`height`.
    pub fn ray(&self, x: f32, y: f32, width: f32, height: f32) -> (Vec3, Vec3) {
        let ndc_x = 2.0 * x / width.max(1.0) - 1.0;
        let ndc_y = 1.0 - 2.0 * y / height.max(1.0);
        let inv = self.view_proj(width / height.max(1.0)).inverse();
        let near = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (near, (far - near).normalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eye_distance_and_pitch_clamp() {
        let mut c = OrbitCamera::default();
        assert!((c.eye().distance(c.target) - c.distance).abs() < 1e-3);
        c.orbit(0.0, 1e6);
        assert!(c.pitch <= MAX_PITCH);
        assert!(c.eye().z > c.target.z);
    }

    #[test]
    fn centre_ray_points_at_target() {
        let c = OrbitCamera::default();
        let (o, d) = c.ray(400.0, 300.0, 800.0, 600.0);
        let to_target = (c.target - o).normalize();
        assert!(d.dot(to_target) > 0.9999);
    }

    #[test]
    fn pan_keeps_view_direction() {
        let mut c = OrbitCamera::default();
        let before = (c.target - c.eye()).normalize();
        c.pan(30.0, -10.0, 600.0);
        let after = (c.target - c.eye()).normalize();
        assert!(before.dot(after) > 0.99999);
        assert!(c.target != Vec3::ZERO);
    }
}
