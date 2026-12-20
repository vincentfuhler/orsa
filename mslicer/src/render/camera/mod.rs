use std::{
    f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU},
    ops::Neg,
    time::{Duration, Instant},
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
    /// mslicer-ai: Ziel, Winkel und Abstand – zum Erkennen von Änderungen.
    pub fn key(&self) -> [f32; 6] {
        let (t, a) = (self.target, self.angle);
        [t.x, t.y, t.z, a.x, a.y, self.distance]
    }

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

/// mslicer-ai: Dauer des Gleitens beim (automatischen oder manuellen) Einpassen.
pub const GLIDE_TIME: Duration = Duration::from_millis(350);
/// mslicer-ai: so lange nach der letzten Kamerabewegung des Nutzers wird nicht automatisch
/// eingepasst.
pub const USER_QUIET_TIME: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug)]
struct Glide {
    start: Instant,
    from: (Vector3<f32>, f32),
    to: (Vector3<f32>, f32),
    /// ORSA: Blickwinkel von → nach (nur bei [`CameraFit::glide_view`])
    angle: Option<(Vector2<f32>, Vector2<f32>)>,
}

/// ORSA: Winkel `a` auf den gleichwertigen Wert höchstens π neben `to` (gleiche Ansicht, kürzester
/// Weg beim Gleiten).
fn near_angle(a: f32, to: f32) -> f32 {
    to + (a - to + PI).rem_euclid(TAU) - PI
}

impl Camera {
    /// ORSA: Blickwinkel, unter dem die Kamera aus Richtung `dir` (Einheitsvektor vom Ziel zur
    /// Kamera) blickt; der Azimut liegt höchstens π neben dem aktuellen (kürzester Weg), die
    /// Höhe bleibt knapp unter ±90° (senkrecht wäre „oben“ unbestimmt).
    pub fn angle_for(&self, dir: Vector3<f32>) -> Option<Vector2<f32>> {
        let d = dir.try_normalize(1e-6)?;
        let x = if d.xy().norm() > 1e-4 { d.y.atan2(d.x) } else { self.angle.x };
        let y = d.z.clamp(-1.0, 1.0).asin().clamp(-MAX_ELEVATION, MAX_ELEVATION);
        Some(Vector2::new(near_angle(x, self.angle.x), y))
    }
}

/// ORSA: größte Höhe des Blickwinkels bei [`Camera::angle_for`] (≈ 83°).
pub const MAX_ELEVATION: f32 = 1.45;

/// mslicer-ai: sanftes Einpassen der Kamera (Ziel und Abstand gleiten mit Ease-out) und
/// Erkennen von Bewegungen durch den Nutzer. Jeden Frame zuerst [`Self::observe`], dann ggf.
/// [`Self::glide_to`], dann [`Self::step`]; jede Änderung der Kamera zwischen zwei `step`
/// stammt vom Nutzer (Maus, Mausrad, Spacenav, Ansichtsknöpfe) und bricht das Gleiten ab.
#[derive(Default)]
pub struct CameraFit {
    glide: Option<Glide>,
    /// Kamera nach dem letzten `step`
    written: Option<[f32; 6]>,
    /// letzte Bewegung durch den Nutzer
    user_at: Option<Instant>,
}

impl CameraFit {
    /// Kamera seit dem letzten `step` verändert → Nutzerbewegung.
    pub fn observe(&mut self, camera: &Camera, now: Instant) {
        if self.written.is_some_and(|w| w != camera.key()) {
            self.user_moved(now);
        }
    }

    /// Der Nutzer bewegt die Kamera (auch Halten beim Ziehen): Gleiten sofort abbrechen.
    pub fn user_moved(&mut self, now: Instant) {
        self.user_at = Some(now);
        self.glide = None;
    }

    /// Hat der Nutzer die Kamera in den letzten [`USER_QUIET_TIME`] bewegt?
    pub fn user_recent(&self, now: Instant) -> bool {
        self.user_at.is_some_and(|t| now.saturating_duration_since(t) < USER_QUIET_TIME)
    }

    /// ORSA: Hat der Nutzer die Kamera nach `t` bewegt?
    pub fn user_since(&self, t: Instant) -> bool {
        self.user_at.is_some_and(|u| u > t)
    }

    /// ORSA: Läuft gerade ein Gleiten?
    #[cfg(test)]
    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    /// Gleiten von der aktuellen Kamera zu `target`/`distance` beginnen (ein laufendes Gleiten
    /// startet von der aktuellen Stelle neu, damit nichts springt).
    pub fn glide_to(&mut self, camera: &Camera, target: Vector3<f32>, distance: f32, now: Instant) {
        let from = (camera.target, camera.distance);
        self.glide = Some(Glide { start: now, from, to: (target, distance), angle: None });
    }

    /// ORSA: wie [`Self::glide_to`], dazu gleitet der Blickwinkel nach `angle` (je Achse auf dem
    /// kürzesten Weg; volle Umdrehungen des Nutzers zählen nicht).
    pub fn glide_view(&mut self, camera: &Camera, target: Vector3<f32>, distance: f32, angle: Vector2<f32>, now: Instant) {
        let from = (camera.target, camera.distance);
        let start = Vector2::new(near_angle(camera.angle.x, angle.x), near_angle(camera.angle.y, angle.y));
        self.glide = Some(Glide { start: now, from, to: (target, distance), angle: Some((start, angle)) });
    }

    /// Kamera für `now` setzen; `true`, solange das Gleiten noch läuft.
    pub fn step(&mut self, camera: &mut Camera, now: Instant) -> bool {
        if let Some(glide) = self.glide {
            let t = now.saturating_duration_since(glide.start).as_secs_f32() / GLIDE_TIME.as_secs_f32();
            let t = t.clamp(0.0, 1.0);
            let e = 1.0 - (1.0 - t).powi(3);
            camera.target = glide.from.0.lerp(&glide.to.0, e);
            camera.distance = glide.from.1 + (glide.to.1 - glide.from.1) * e;
            if let Some((from, to)) = glide.angle {
                camera.angle = from.lerp(&to, e);
            }
            if t >= 1.0 {
                camera.target = glide.to.0;
                camera.distance = glide.to.1;
                if let Some((_, to)) = glide.angle {
                    camera.angle = to;
                }
                self.glide = None;
            }
        }
        self.written = Some(camera.key());
        self.glide.is_some()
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

    /// Gleiten: Ease-out von Ziel und Abstand, endet genau am Ziel; Nutzerbewegung bricht ab
    /// und sperrt automatisches Einpassen für [`USER_QUIET_TIME`].
    #[test]
    fn camera_fit_glides_and_aborts() {
        let ms = |x: u64| Duration::from_millis(x);
        let t0 = Instant::now();
        let to = Vector3::new(10.0, 20.0, 30.0);
        let mut camera = Camera::default();
        let mut fit = CameraFit::default();
        fit.observe(&camera, t0);
        assert!(!fit.user_recent(t0));
        fit.glide_to(&camera, to, 50.0, t0);
        assert!(fit.step(&mut camera, t0));
        assert_eq!(camera.target, Vector3::zeros());
        assert_eq!(camera.distance, 150.0);
        // halbe Zeit: ease-out ist schon deutlich über der Hälfte
        let half = t0 + GLIDE_TIME / 2;
        fit.observe(&camera, half);
        assert!(fit.step(&mut camera, half));
        let p = (150.0 - camera.distance) / 100.0;
        assert!((p - 0.875).abs() < 1e-4, "{p}");
        assert!((camera.target - to * p).norm() < 1e-3);
        // Ende: genau am Ziel, danach still
        let end = t0 + GLIDE_TIME + ms(1);
        fit.observe(&camera, end);
        assert!(!fit.step(&mut camera, end));
        assert_eq!((camera.target, camera.distance), (to, 50.0));
        assert!(!fit.user_recent(end));

        // Nutzer dreht während des Gleitens → sofortiger Abbruch, Kamera bleibt beim Nutzer
        let mut camera = Camera::default();
        let mut fit = CameraFit::default();
        fit.glide_to(&camera, to, 50.0, t0);
        fit.step(&mut camera, t0 + ms(100));
        camera.angle.x += 0.3;
        let user = camera.clone();
        let t1 = t0 + ms(120);
        fit.observe(&camera, t1);
        assert!(fit.glide.is_none());
        assert!(!fit.step(&mut camera, t1));
        assert_eq!(camera.key(), user.key());
        // ohne weitere Bewegung keine neue Meldung; Sperre läuft nach 3 s ab
        fit.observe(&camera, t1 + ms(10));
        assert!(fit.user_recent(t1 + USER_QUIET_TIME - ms(1)));
        assert!(!fit.user_recent(t1 + USER_QUIET_TIME));

        // ORSA: Gleiten mit Blickwinkel – kürzester Weg, endet genau auf dem Winkel; volle
        // Umdrehungen des Nutzers (gleiche Ansicht) drehen nicht zurück
        let mut camera = Camera::default();
        camera.angle = Vector2::new(3.0 + TAU, 0.2);
        let mut fit = CameraFit::default();
        let ang = camera.angle_for(Vector3::new(-1.0, -0.1, 0.0)).unwrap();
        assert!((ang.x - (3.0 + TAU)).abs() < PI, "Azimut nahe am aktuellen: {ang:?}");
        fit.glide_view(&camera, Vector3::zeros(), 80.0, ang, t0);
        fit.step(&mut camera, t0 + GLIDE_TIME / 2);
        assert!((camera.angle.x - (3.0 + TAU)).abs() < 0.3, "kein Umweg: {:?}", camera.angle);
        fit.step(&mut camera, t0 + GLIDE_TIME + ms(1));
        assert_eq!(camera.angle, ang);
        let dir = camera.position(1.0);
        assert!((dir - Vector3::new(-1.0, -0.1, 0.0).normalize()).norm() < 1e-4, "{dir:?}");
        // senkrecht von oben: knapp darunter, Azimut bleibt
        let top = camera.angle_for(Vector3::z()).unwrap();
        assert_eq!((top.x, top.y), (camera.angle.x, MAX_ELEVATION));
        assert!(camera.angle_for(Vector3::zeros()).is_none());

        // Halten beim Ziehen (ohne Änderung) zählt ebenfalls
        let mut fit = CameraFit::default();
        fit.glide_to(&camera, to, 50.0, t0);
        fit.user_moved(t0 + ms(50));
        assert!(fit.glide.is_none());
        assert!(fit.user_recent(t0 + ms(60)));
    }
}
