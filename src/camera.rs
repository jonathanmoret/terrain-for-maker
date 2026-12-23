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
}

impl Camera {
    /// Vue d'ensemble d'un terrain.
    pub fn framing(width_mm: f32, depth_mm: f32) -> Self {
        Self {
            target: Vec3::new(width_mm * 0.5, depth_mm * 0.5, 0.0),
            yaw: -std::f32::consts::FRAC_PI_2 - 0.5,
            pitch: 0.65,
            distance: width_mm.hypot(depth_mm) * 1.6,
        }
    }

    pub fn eye(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        self.target + self.distance * Vec3::new(cp * cy, cp * sy, sp)
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let (near, far) = (self.distance * 0.02, self.distance * 4.0 + 2000.0);
        rh::proj::directx::perspective(FOV_Y, aspect.max(0.01), near, far)
            * rh::view::look_at_mat4(self.eye(), self.target, Vec3::Z)
    }

    /// Taille à l'écran, en pixels, d'un objet de 1 mm placé à 1 mm.
    pub fn pixels_per_mm_at_unit(&self, viewport_height: f32) -> f32 {
        viewport_height * 0.5 / (FOV_Y * 0.5).tan()
    }

    /// Rayon qui part de l'œil. `ndc` va de -1 à 1, Y vers le haut.
    pub fn ray(&self, ndc: Vec2, aspect: f32) -> (Vec3, Vec3) {
        let eye = self.eye();
        let forward = (self.target - eye).normalize();
        let right = forward.cross(Vec3::Z).normalize();
        let up = right.cross(forward);
        let half = (FOV_Y * 0.5).tan();
        let dir = forward + right * (ndc.x * half * aspect) + up * (ndc.y * half);
        (eye, dir.normalize())
    }

    pub fn orbit(&mut self, delta_px: Vec2) {
        self.yaw -= delta_px.x * 0.006;
        self.pitch = (self.pitch + delta_px.y * 0.006).clamp(0.03, 1.56);
    }

    pub fn pan(&mut self, delta_px: Vec2, viewport_height: f32) {
        let eye = self.eye();
        let forward = (self.target - eye).normalize();
        let right = forward.cross(Vec3::Z).normalize();
        let up = right.cross(forward);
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
    fn zooming_keeps_the_focus_in_place() {
        let mut camera = Camera::framing(200.0, 200.0);
        let focus = Vec3::new(40.0, 60.0, 0.0);
        let before = camera.view_proj(1.0).project_point3(focus);
        camera.zoom(0.7, Some(focus));
        let after = camera.view_proj(1.0).project_point3(focus);
        assert!((before.truncate() - after.truncate()).length() < 1e-3);
    }
}
