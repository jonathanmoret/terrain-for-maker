//! Caméra qui tourne autour d'un point du terrain. L'axe Z est vers le haut.

use glam::{Mat4, Vec2, Vec3, camera::rh};

const FOV_Y: f32 = 0.6;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub target: Vec3,
    /// Direction horizontale de la caméra, en radians.
    pub yaw: f32,
    /// Hauteur de la caméra au-dessus de l'horizon, en radians.
    pub pitch: f32,
    pub distance: f32,
    /// Vue de dessus, sans perspective : le plan se lit comme une carte.
    pub flat: bool,
}

/// Hauteur de l'œil dans la vue de dessus, au-delà de tout relief.
const FLAT_ALTITUDE: f32 = 5_000.0;

impl Camera {
    /// Vue d'ensemble d'un terrain.
    pub fn framing(width_mm: f32, depth_mm: f32) -> Self {
        Self {
            target: Vec3::new(width_mm * 0.5, depth_mm * 0.5, 0.0),
            yaw: -std::f32::consts::FRAC_PI_2 - 0.5,
            pitch: 0.65,
            distance: width_mm.hypot(depth_mm) * 1.6,
            flat: false,
        }
    }

    /// Vue de dessus de tout le terrain.
    pub fn plan(width_mm: f32, depth_mm: f32, aspect: f32) -> Self {
        let half = (depth_mm * 0.5).max(width_mm * 0.5 / aspect.max(0.01));
        Self {
            target: Vec3::new(width_mm * 0.5, depth_mm * 0.5, 0.0),
            distance: half * 1.15 / (FOV_Y * 0.5).tan(),
            flat: true,
            ..Self::framing(width_mm, depth_mm)
        }
    }

    /// Demi-hauteur visible dans la vue de dessus, en mm.
    fn half_height(&self) -> f32 {
        self.distance * (FOV_Y * 0.5).tan()
    }

    /// Axes de l'écran : vers la droite et vers le haut.
    fn axes(&self) -> (Vec3, Vec3) {
        if self.flat {
            return (Vec3::X, Vec3::Y);
        }
        let forward = (self.target - self.eye()).normalize();
        let right = forward.cross(Vec3::Z).normalize();
        (right, right.cross(forward))
    }

    pub fn eye(&self) -> Vec3 {
        if self.flat {
            return self.target.with_z(FLAT_ALTITUDE);
        }
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        self.target + self.distance * Vec3::new(cp * cy, cp * sy, sp)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        if self.flat {
            let half = self.half_height();
            let wide = half * aspect.max(0.01);
            let far = FLAT_ALTITUDE * 2.0;
            return rh::proj::directx::orthographic(-wide, wide, -half, half, 0.0, far)
                * rh::view::look_at_mat4(self.eye(), self.target.with_z(0.0), Vec3::Y);
        }
        let (near, far) = (self.distance * 0.02, self.distance * 4.0 + 2000.0);
        rh::proj::directx::perspective(FOV_Y, aspect.max(0.01), near, far)
            * rh::view::look_at_mat4(self.eye(), self.target, Vec3::Z)
    }

    /// Taille à l'écran, en pixels, d'un objet de 1 mm placé à 1 mm.
    fn pixels_per_mm_at_unit(&self, viewport_height: f32) -> f32 {
        viewport_height * 0.5 / (FOV_Y * 0.5).tan()
    }

    /// Pixels par mm à une distance donnée de l'œil. La vue de dessus garde
    /// la même échelle partout.
    pub fn pixels_per_mm(&self, viewport_height: f32, distance: f32) -> f32 {
        let distance = if self.flat { self.distance } else { distance };
        self.pixels_per_mm_at_unit(viewport_height) / distance
    }

    /// Rayon qui part de l'œil. `ndc` va de -1 à 1, Y vers le haut.
    pub fn ray(&self, ndc: Vec2, aspect: f32) -> (Vec3, Vec3) {
        let eye = self.eye();
        let (right, up) = self.axes();
        if self.flat {
            let half = self.half_height();
            let shift = right * (ndc.x * half * aspect) + up * (ndc.y * half);
            return (eye + shift, Vec3::NEG_Z);
        }
        let forward = (self.target - eye).normalize();
        let half = (FOV_Y * 0.5).tan();
        let dir = forward + right * (ndc.x * half * aspect) + up * (ndc.y * half);
        (eye, dir.normalize())
    }

    pub fn orbit(&mut self, delta_px: Vec2) {
        self.yaw -= delta_px.x * 0.006;
        self.pitch = (self.pitch + delta_px.y * 0.006).clamp(0.03, 1.56);
    }

    pub fn pan(&mut self, delta_px: Vec2, viewport_height: f32) {
        let (right, up) = self.axes();
        let scale = self.distance / self.pixels_per_mm_at_unit(viewport_height);
        self.target += (up * delta_px.y - right * delta_px.x) * scale;
    }

    /// Rapproche (`factor` < 1) ou éloigne la vue, vers `focus` s'il existe.
    pub fn zoom(&mut self, factor: f32, focus: Option<Vec3>) {
        let distance = (self.distance * factor).clamp(5.0, 5000.0);
        let applied = distance / self.distance;
        if let Some(focus) = focus {
            self.target = focus + (self.target - focus) * applied;
        }
        self.distance = distance;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ray_matches_the_projection() {
        let mut camera = Camera::framing(200.0, 150.0);
        camera.orbit(Vec2::new(130.0, 40.0));
        camera.zoom(0.5, Some(Vec3::new(20.0, 30.0, 5.0)));
        let ndc = Vec2::new(0.3, -0.6);
        let (eye, dir) = camera.ray(ndc, 1.7);
        let back = camera.view_proj(1.7).project_point3(eye + dir * 150.0);
        assert!((back.truncate() - ndc).length() < 1e-3, "{back}");
        assert!(back.z > 0.0 && back.z < 1.0);
    }

    #[test]
    fn the_flat_view_reads_like_a_map() {
        let mut camera = Camera::plan(200.0, 100.0, 1.5);
        let corner = camera
            .view_proj(1.5)
            .project_point3(Vec3::new(200.0, 100.0, 30.0));
        assert!(corner.x > 0.8 && corner.x < 1.0 && corner.y > 0.0 && corner.y < 1.0);
        assert!(corner.z > 0.0 && corner.z < 1.0);
        let focus = Vec3::new(20.0, 70.0, 12.0);
        let before = camera.view_proj(1.5).project_point3(focus);
        let (origin, dir) = camera.ray(before.truncate(), 1.5);
        assert_eq!(dir, Vec3::NEG_Z);
        assert!((origin.truncate() - focus.truncate()).length() < 1e-2);
        camera.zoom(0.3, Some(focus));
        let after = camera.view_proj(1.5).project_point3(focus);
        assert!((before.truncate() - after.truncate()).length() < 1e-3);
        // Le plan suit la souris quand on le déplace.
        let scale = camera.pixels_per_mm(900.0, 0.0);
        let x = camera.target.x;
        camera.pan(Vec2::new(10.0, 0.0), 900.0);
        assert!((x - camera.target.x - 10.0 / scale).abs() < 1e-3);
    }

    #[test]
    fn zooming_keeps_the_focus_in_place() {
        let mut camera = Camera::framing(200.0, 200.0);
        let focus = Vec3::new(40.0, 60.0, 0.0);
        let before = camera.view_proj(1.0).project_point3(focus);
        camera.zoom(0.7, Some(focus));
        let after = camera.view_proj(1.0).project_point3(focus);
        assert!((before.truncate() - after.truncate()).length() < 1e-3);
    }
}
