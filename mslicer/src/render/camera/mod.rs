use std::{
    f32::consts::{FRAC_PI_2, FRAC_PI_4},
    ops::Neg,
};

use egui::{PointerButton, Response, Ui};
use nalgebra::{Matrix4, Vector2, Vector3};

use crate::core::config::render::Projection;

pub mod spacenav;

const EPSILON: f32 = 1e-5;
pub const NEAR: f32 = 0.1;
pub const FAR: f32 = 10_000.0;

#[derive(Clone, Debug)]
pub struct Camera {
    pub target: Vector3<f32>,
    pub angle: Vector2<f32>,
    pub distance: f32,
    pub fov: f32,
}

impl Camera {
    pub fn view_projection_matrix(&self, projection: Projection, aspect: f32) -> Matrix4<f32> {
        match projection {
            Projection::Perspective => {
                Matrix4::new_perspective(aspect, self.fov, NEAR, FAR)
                    * Matrix4::look_at_rh(
                        &(self.position(self.distance) + self.target).into(),
                        &self.target.into(),
                        &self.up(),
                    )
            }
            Projection::Orthographic => {
                let height = self.distance * (self.fov / 2.0).sin();
                let width = aspect * height;

                Matrix4::new_orthographic(-width, width, -height, height, -FAR, FAR)
                    * Matrix4::look_at_rh(
                        &(self.position(FAR / 2.0) + self.target).into(),
                        &self.target.into(),
                        &self.up(),
                    )
            }
        }
    }

    // returns ray pos (camera pos) and ray dir
    pub fn hovered_ray(
        &self,
        projection: Projection,
        aspect: f32,
        uv: Vector2<f32>,
    ) -> (Vector3<f32>, Vector3<f32>) {
        let camera_pos = self.position(self.distance) + self.target;
        let pos = 2.0 * Vector2::new(uv.x, 1.0 - uv.y) - Vector2::repeat(1.0);

        let forward = (self.target - camera_pos).normalize();
        let right = forward.cross(&self.up()).normalize();
        let up = right.cross(&forward).normalize();

        match projection {
            Projection::Perspective => {
                let fov_scale = (self.fov * 0.5).tan();
                let uv = pos.component_mul(&Vector2::new(aspect, 1.0)) * fov_scale;
                let dir = (forward + right * uv.x + up * uv.y).normalize();

                (camera_pos, dir)
            }
            Projection::Orthographic => {
                let height = self.distance * (self.fov / 2.0).sin();
                let width = aspect * height;

                let origin = camera_pos + right * pos.x * width + up * pos.y * height;
                (origin, forward)
            }
        }
    }

    pub fn handle_movement(&mut self, response: &Response, ui: &Ui) -> bool {
        let ctrl_down = ui.input(|x| x.modifiers.command);
        let drag_delta = response.drag_delta() * if ctrl_down { 0.1 } else { 1.0 };

        let mut active = false;
        if response.dragged_by(PointerButton::Primary) {
            self.angle.x -= drag_delta.x * 0.01;
            self.angle.y += drag_delta.y * 0.01;
            active |= true;
        }

        if response.dragged_by(PointerButton::Secondary) {
            let facing = self.position(1.0).neg();
            let right = facing.cross(&self.up()).normalize();
            let up = right.cross(&facing).normalize();
            self.target -= (right * drag_delta.x * 0.1) - (up * drag_delta.y * 0.1);
            active |= true;
        }

        if response.hovered() {
            let scroll = ui.input(|x| x.smooth_scroll_delta);
            self.distance = (self.distance - scroll.y * 0.1).max(EPSILON);
            active |= scroll.y != 0.0;
        }

        active
    }

    pub fn position(&self, distance: f32) -> Vector3<f32> {
        Vector3::new(
            self.angle.x.cos() * self.angle.y.cos(),
            self.angle.x.sin() * self.angle.y.cos(),
            self.angle.y.sin(),
        ) * distance
    }

    pub fn up(&self) -> Vector3<f32> {
        Vector3::z() * self.angle.y.cos().signum()
    }

    /// Updates the view distance so that the sphere centered at the camera
    /// target with radius r is fully visible.
    pub fn visible_sphere(&mut self, aspect: f32, r: f32) {
        // Because the orthographic projection is also based on the fov, the
        // same eq can be used for both:

        let base_size = aspect.min(1.0) * (self.fov / 2.0).sin();
        self.distance = r / base_size;
    }

    /// mslicer-ai: „Alles anzeigen“ in einen Teil der Ansicht. Die Kugel (`center`, `r`) soll
    /// vollständig im Rechteck `free` liegen (normierte Bildschirmkoordinaten, -1..1, y nach
    /// oben); dazu werden Abstand und Zielpunkt gesetzt (Ziel seitlich versetzt, damit die
    /// Kugel in der Mitte des freien Bereichs erscheint). Ungültige Eingaben (Seitenverhältnis
    /// 0/NaN, leerer Bereich) ändern nichts und liefern `false`.
    pub fn fit_sphere(
        &mut self,
        projection: Projection,
        aspect: f32,
        center: Vector3<f32>,
        r: f32,
        free: [Vector2<f32>; 2],
    ) -> bool {
        let [lo, hi] = free;
        let half = (hi - lo) / 2.0;
        let mid = (hi + lo) / 2.0;
        let valid = |x: f32| x.is_finite() && x > 0.0;
        if !(valid(aspect) && valid(half.x) && valid(half.y) && r.is_finite() && center.iter().all(|x| x.is_finite())) {
            return false;
        }
        let r = r.max(1.0);
        let half_fov = self.fov / 2.0;
        // Halbe Ausdehnung des sichtbaren Bereichs in Höhe/Breite je Abstand 1
        let (distance, unit) = match projection {
            Projection::Perspective => {
                let t = half_fov.tan();
                // kleinster Öffnungswinkel des freien Bereichs (Tangens)
                let tan = (half.y * t).min(half.x * aspect * t);
                (r * (1.0 + tan * tan).sqrt() / tan, t)
            }
            Projection::Orthographic => {
                let s = half_fov.sin();
                (r / (s * half.y.min(half.x * aspect)), s)
            }
        };
        if !valid(distance) {
            return false;
        }
        let forward = -self.position(1.0).normalize();
        let right = forward.cross(&self.up()).normalize();
        let up = right.cross(&forward).normalize();
        let offset = right * (mid.x * aspect * unit * distance) + up * (mid.y * unit * distance);
        if !offset.iter().all(|x| x.is_finite()) {
            return false;
        }
        self.distance = distance;
        self.target = center - offset;
        true
    }
}

impl Projection {
    pub const ALL: [Projection; 2] = [Projection::Perspective, Projection::Orthographic];

    pub fn name(&self) -> &'static str {
        match self {
            Projection::Perspective => "Perspective",
            Projection::Orthographic => "Orthographic",
        }
    }
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            target: Vector3::zeros(),
            angle: Vector2::new(-FRAC_PI_2, FRAC_PI_4),
            distance: 150.0,
            fov: FRAC_PI_2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// „Alles anzeigen“: Kugel landet mittig im freien Bereich und ragt nicht hinaus; ungültige
    /// Seitenverhältnisse (erster Frame) ändern nichts.
    #[test]
    fn fit_sphere_into_free_area() {
        let center = Vector3::new(10.0, -5.0, 20.0);
        let r = 30.0;
        // frei: rechts von der Objekte-Karte, links von der Ergebnis-Karte, ganze Höhe
        let free = [Vector2::new(-0.5, -0.9), Vector2::new(0.4, 0.9)];
        for projection in Projection::ALL {
            let aspect = 16.0 / 9.0;
            let mut camera = Camera::default();
            assert!(camera.fit_sphere(projection, aspect, center, r, free));
            let vp = camera.view_projection_matrix(projection, aspect);
            let ndc = |p: Vector3<f32>| {
                let c = vp * p.push(1.0);
                c.xy() / c.w
            };
            let mid = ndc(center);
            assert!((mid - Vector2::new(-0.05, 0.0)).norm() < 0.02, "{} {mid:?}", projection.name());
            for d in [Vector3::x(), Vector3::y(), Vector3::z()] {
                for s in [-1.0, 1.0] {
                    let p = ndc(center + d * r * s);
                    assert!(p.x >= -0.5 - 1e-3 && p.x <= 0.4 + 1e-3, "{} {p:?}", projection.name());
                    assert!(p.y >= -0.9 - 1e-3 && p.y <= 0.9 + 1e-3, "{} {p:?}", projection.name());
                }
            }
        }
        let mut camera = Camera::default();
        for aspect in [0.0, f32::NAN, f32::INFINITY] {
            assert!(!camera.fit_sphere(Projection::Perspective, aspect, center, r, free));
        }
        assert_eq!(camera.distance, Camera::default().distance);
    }
}
