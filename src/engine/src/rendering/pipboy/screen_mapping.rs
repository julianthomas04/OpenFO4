//! Where the cursor points on the wrist model's screen: the screen's triangles projected into the
//! window, and the texture coordinate under a window pixel found on the triangle that holds it.

use egui::{Pos2, Rect, Vec2};
use glam::{Mat4, Vec3, Vec4Swizzles};

use super::stage::StageFit;
use crate::assets::types::skinned_mesh::SkinnedPart;

/// Clip-space `w` below which a corner counts as behind the eye.
const MIN_CLIP_W: f32 = 1e-4;

/// A window pixel turned into a stage pixel; `None` when it is not on the stage.
pub trait WindowToStage {
    fn window_to_stage(&self, window_px: Pos2) -> Option<Pos2>;
}

impl WindowToStage for StageFit {
    fn window_to_stage(&self, window_px: Pos2) -> Option<Pos2> {
        Some(StageFit::window_to_stage(self, window_px))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SurfacePoint {
    position: Vec3,
    uv: Vec2,
}

/// The whole texture in texture coordinates.
pub const FULL_UV: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

/// The screen's surface in the model's own space, as triangles with texture coordinates, and the
/// texture coordinates the model leaves in sight (its frame covers the edges of the surface).
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenSurface {
    triangles: Vec<[SurfacePoint; 3]>,
    glass: Rect,
}

impl ScreenSurface {
    /// The triangles of a mesh part, positions in the space its joint carries; `glass` is the part
    /// of its texture coordinates in sight.
    pub fn from_part(part: &SkinnedPart, glass: Rect) -> Self {
        let point = |index: u32| {
            let vertex = &part.vertices[index as usize];
            SurfacePoint {
                position: Vec3::from(vertex.position),
                uv: Vec2::from(vertex.tex_coords),
            }
        };
        Self {
            triangles: part
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|corners| corners.map(point))
                .collect(),
            glass,
        }
    }

    /// A square of side 2 at the origin facing +Z, u to the right and v downwards like a texture.
    #[cfg(test)]
    pub(crate) fn facing_square() -> Self {
        let point = |x, y, u, v| SurfacePoint {
            position: Vec3::new(x, y, 0.0),
            uv: Vec2::new(u, v),
        };
        let (tl, tr, bl, br) = (
            point(-1.0, 1.0, 0.0, 0.0),
            point(1.0, 1.0, 1.0, 0.0),
            point(-1.0, -1.0, 0.0, 1.0),
            point(1.0, -1.0, 1.0, 1.0),
        );
        Self {
            triangles: vec![[tl, bl, br], [tl, br, tr]],
            glass: FULL_UV,
        }
    }

    /// The surface as seen through `view_proj` from a window `window_px` large, the model placed
    /// by `to_world`. Triangles reaching behind the eye are left out.
    pub fn project(&self, to_world: Mat4, view_proj: Mat4, window_px: Vec2) -> ProjectedScreen {
        let clip_from_model = view_proj * to_world;
        let project = |point: &SurfacePoint| {
            let clip = clip_from_model * point.position.extend(1.0);
            (clip.w > MIN_CLIP_W).then(|| {
                let ndc = clip.xy() / clip.w;
                ProjectedPoint {
                    window_px: ndc_to_window(ndc, window_px),
                    inverse_w: clip.w.recip(),
                    uv: point.uv,
                }
            })
        };
        ProjectedScreen {
            glass: self.glass,
            triangles: self
                .triangles
                .iter()
                .filter_map(|[a, b, c]| Some([project(a)?, project(b)?, project(c)?]))
                .collect(),
        }
    }
}

/// Window pixels of a normalized device position, y downwards.
fn ndc_to_window(ndc: glam::Vec2, window_px: Vec2) -> Pos2 {
    Pos2::new(
        f32::midpoint(ndc.x, 1.0) * window_px.x,
        f32::midpoint(1.0, -ndc.y) * window_px.y,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ProjectedPoint {
    window_px: Pos2,
    /// One over clip-space `w`, which is linear across the window: nearer is larger.
    inverse_w: f32,
    uv: Vec2,
}

/// The screen's triangles in window pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectedScreen {
    triangles: Vec<[ProjectedPoint; 3]>,
    glass: Rect,
}

impl Default for ProjectedScreen {
    /// No triangles; the whole texture in sight.
    fn default() -> Self {
        Self {
            triangles: Vec::new(),
            glass: FULL_UV,
        }
    }
}

impl ProjectedScreen {
    /// The texture coordinates in sight on the model, where the stage belongs.
    pub fn glass(&self) -> Rect {
        self.glass
    }

    /// The window pixels the glass (the texture coordinates in sight) covers, as their bounding
    /// rectangle; `None` when no part of it is in front of the eye.
    pub fn glass_window_bounds(&self) -> Option<Rect> {
        let mut bounds: Option<Rect> = None;
        for triangle in &self.triangles {
            for corner in clip_to_uv_rect(triangle.map(ClipVertex::from), self.glass) {
                let pixel = corner.window_px();
                bounds = Some(bounds.map_or(Rect::from_min_max(pixel, pixel), |rect| {
                    rect.union(Rect::from_min_max(pixel, pixel))
                }));
            }
        }
        bounds
    }

    /// The texture coordinate under `window_px` on the nearest triangle holding it, interpolated
    /// perspective-correctly: `uv / w` and `1 / w` are linear across the window, `uv` is not.
    pub fn uv_at(&self, window_px: Pos2) -> Option<Vec2> {
        self.triangles
            .iter()
            .filter_map(|triangle| {
                let weights = barycentric(triangle, window_px)?;
                let (inverse_w, uv_over_w) = triangle.iter().zip(weights).fold(
                    (0.0, Vec2::ZERO),
                    |(inverse_w, uv_over_w), (corner, weight)| {
                        (
                            inverse_w + weight * corner.inverse_w,
                            uv_over_w + corner.uv * (weight * corner.inverse_w),
                        )
                    },
                );
                Some((inverse_w, uv_over_w / inverse_w))
            })
            .max_by(|(near, _), (far, _)| near.total_cmp(far))
            .map(|(_, uv)| uv)
    }
}

/// A corner in the attributes that vary linearly across the model's surface: texture coordinate,
/// clip-space `w` and the window position times `w`.
#[derive(Clone, Copy, Debug)]
struct ClipVertex {
    uv: Vec2,
    w: f32,
    window_times_w: Vec2,
}

impl From<ProjectedPoint> for ClipVertex {
    fn from(point: ProjectedPoint) -> Self {
        let w = point.inverse_w.recip();
        Self {
            uv: point.uv,
            w,
            window_times_w: point.window_px.to_vec2() * w,
        }
    }
}

impl ClipVertex {
    fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            uv: self.uv + (other.uv - self.uv) * t,
            w: self.w + (other.w - self.w) * t,
            window_times_w: self.window_times_w + (other.window_times_w - self.window_times_w) * t,
        }
    }

    fn window_px(self) -> Pos2 {
        (self.window_times_w / self.w).to_pos2()
    }
}

/// One coordinate of a texture coordinate.
type UvCoordinate = fn(Vec2) -> f32;

/// The part of a triangle inside `rect` in texture space, as a polygon (Sutherland-Hodgman).
fn clip_to_uv_rect(triangle: [ClipVertex; 3], rect: Rect) -> Vec<ClipVertex> {
    let edges: [(UvCoordinate, f32, bool); 4] = [
        (|uv| uv.x, rect.min.x, true),
        (|uv| uv.x, rect.max.x, false),
        (|uv| uv.y, rect.min.y, true),
        (|uv| uv.y, rect.max.y, false),
    ];
    let mut polygon = triangle.to_vec();
    for (coordinate, limit, keeps_above) in edges {
        let inside = |vertex: &ClipVertex| {
            let value = coordinate(vertex.uv);
            if keeps_above {
                value >= limit
            } else {
                value <= limit
            }
        };
        let mut clipped = Vec::with_capacity(polygon.len() + 1);
        for (index, &current) in polygon.iter().enumerate() {
            let previous = polygon[(index + polygon.len() - 1) % polygon.len()];
            if inside(&current) != inside(&previous) {
                let (from, to) = (coordinate(previous.uv), coordinate(current.uv));
                clipped.push(previous.lerp(current, (limit - from) / (to - from)));
            }
            if inside(&current) {
                clipped.push(current);
            }
        }
        polygon = clipped;
        if polygon.is_empty() {
            break;
        }
    }
    polygon
}

/// The weights of `point` in the triangle's window-space corners; `None` outside it or for a
/// triangle seen edge-on.
fn barycentric(triangle: &[ProjectedPoint; 3], point: Pos2) -> Option<[f32; 3]> {
    let [a, b, c] = triangle.map(|corner| corner.window_px);
    let (ab, ac, ap) = (b - a, c - a, point - a);
    let area = ab.x * ac.y - ab.y * ac.x;
    if area.abs() <= f32::EPSILON {
        return None;
    }
    let wb = (ap.x * ac.y - ap.y * ac.x) / area;
    let wc = (ab.x * ap.y - ab.y * ap.x) / area;
    let wa = 1.0 - wb - wc;
    [wa, wb, wc]
        .iter()
        .all(|weight| *weight >= 0.0)
        .then_some([wa, wb, wc])
}

/// The wrist screen as the stage's window: window pixels reach the stage through the texture
/// coordinate the cursor points at and the stage's fit onto the texture.
#[derive(Clone, Copy, Debug)]
pub struct ScreenMapping<'a> {
    pub projected: &'a ProjectedScreen,
    /// The stage's fit onto the screen texture.
    pub texture_fit: StageFit,
    pub texture_px: Vec2,
}

impl WindowToStage for ScreenMapping<'_> {
    fn window_to_stage(&self, window_px: Pos2) -> Option<Pos2> {
        let uv = self.projected.uv_at(window_px)?;
        let texture_px = Pos2::new(uv.x * self.texture_px.x, uv.y * self.texture_px.y);
        Some(self.texture_fit.window_to_stage(texture_px))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Vec2 = Vec2::new(800.0, 600.0);

    fn square() -> ScreenSurface {
        ScreenSurface::facing_square()
    }

    fn camera_looking(eye: Vec3, target: Vec3) -> Mat4 {
        Mat4::perspective_infinite_reverse_rh(1.0, WINDOW.x / WINDOW.y, 0.1)
            * Mat4::look_at_rh(eye, target, Vec3::Y)
    }

    fn camera_at(eye: Vec3) -> Mat4 {
        camera_looking(eye, Vec3::ZERO)
    }

    fn assert_near(actual: Option<Vec2>, expected: Vec2) {
        let actual = actual.expect("on the screen");
        assert!(
            (actual - expected).length() < 1e-3,
            "{actual} vs {expected}"
        );
    }

    #[test]
    fn the_glass_bounds_are_the_window_pixels_of_the_texture_coordinates_in_sight() {
        let surface = ScreenSurface {
            glass: Rect::from_min_max(Pos2::new(0.25, 0.5), Pos2::new(1.0, 1.0)),
            ..square()
        };
        let view_proj = camera_looking(Vec3::new(0.7, 0.4, 3.0), Vec3::ZERO);
        let projected = surface.project(Mat4::IDENTITY, view_proj, WINDOW);
        let pixel_of = |x: f32, y: f32| {
            let clip = view_proj * Vec3::new(x, y, 0.0).extend(1.0);
            ndc_to_window(clip.xy() / clip.w, WINDOW)
        };
        // Texture (0.25, 0.5) to (1, 1) is the square from (-0.5, 0) to (1, -1).
        let corners = [
            pixel_of(-0.5, 0.0),
            pixel_of(1.0, 0.0),
            pixel_of(-0.5, -1.0),
            pixel_of(1.0, -1.0),
        ];
        let expected = corners.iter().fold(Rect::NOTHING, |rect, &corner| {
            rect.union(Rect::from_min_max(corner, corner))
        });
        let bounds = projected.glass_window_bounds().expect("in sight");
        assert!(
            (bounds.min - expected.min).length() < 1e-2
                && (bounds.max - expected.max).length() < 1e-2,
            "{bounds:?} vs {expected:?}"
        );
    }

    #[test]
    fn a_screen_behind_the_eye_has_no_glass_bounds() {
        let projected = square().project(
            Mat4::IDENTITY,
            camera_looking(Vec3::Z * 3.0, Vec3::Z * 6.0),
            WINDOW,
        );
        assert_eq!(projected.glass_window_bounds(), None);
    }

    #[test]
    fn the_window_centre_points_at_the_middle_of_a_screen_seen_head_on() {
        let projected = square().project(Mat4::IDENTITY, camera_at(Vec3::Z * 3.0), WINDOW);
        assert_near(projected.uv_at(Pos2::new(400.0, 300.0)), Vec2::splat(0.5));
    }

    #[test]
    fn a_placed_screen_maps_its_projected_corners_to_the_texture_corners() {
        let to_world = Mat4::from_translation(Vec3::new(10.0, 2.0, -4.0))
            * Mat4::from_rotation_y(0.4)
            * Mat4::from_scale(Vec3::splat(0.5));
        let view_proj = camera_looking(Vec3::new(11.0, 3.0, 2.0), Vec3::new(10.0, 2.0, -4.0));
        let surface = square();
        let projected = surface.project(to_world, view_proj, WINDOW);
        for corner in surface.triangles.iter().flatten() {
            let clip = view_proj * to_world * corner.position.extend(1.0);
            let ndc = clip.xy() / clip.w;
            let window = ndc_to_window(ndc, WINDOW);
            let inside = window + (Pos2::new(400.0, 300.0) - window) * 1e-3;
            assert_near(projected.uv_at(inside), corner.uv);
        }
    }

    #[test]
    fn a_pixel_beside_the_screen_or_a_screen_behind_the_eye_points_at_nothing() {
        let projected = square().project(Mat4::IDENTITY, camera_at(Vec3::Z * 3.0), WINDOW);
        assert_eq!(projected.uv_at(Pos2::new(5.0, 5.0)), None);
        let behind = square().project(
            Mat4::from_translation(Vec3::Z * 10.0),
            camera_at(Vec3::Z * 3.0),
            WINDOW,
        );
        assert_eq!(behind.uv_at(Pos2::new(400.0, 300.0)), None);
    }

    #[test]
    fn where_two_layers_overlap_the_nearer_one_is_pointed_at() {
        let far = ScreenSurface {
            triangles: square()
                .triangles
                .iter()
                .map(|triangle| {
                    triangle.map(|corner| SurfacePoint {
                        position: corner.position - Vec3::Z,
                        uv: corner.uv * 0.0,
                    })
                })
                .collect(),
            glass: FULL_UV,
        };
        let mut both = square();
        both.triangles.extend(far.triangles);
        let projected = both.project(Mat4::IDENTITY, camera_at(Vec3::Z * 3.0), WINDOW);
        assert_near(projected.uv_at(Pos2::new(400.0, 300.0)), Vec2::splat(0.5));
    }

    #[test]
    fn the_stage_pixel_follows_the_texture_coordinate_and_the_stage_fit() {
        let projected = square().project(Mat4::IDENTITY, camera_at(Vec3::Z * 3.0), WINDOW);
        let mapping = ScreenMapping {
            projected: &projected,
            texture_fit: StageFit::new(Vec2::new(400.0, 200.0), Vec2::new(800.0, 400.0), 1.0),
            texture_px: Vec2::new(800.0, 400.0),
        };
        let stage = mapping.window_to_stage(Pos2::new(400.0, 300.0)).unwrap();
        assert!(
            (stage - Pos2::new(200.0, 100.0)).length() < 0.5,
            "{stage:?}"
        );
    }

    #[test]
    fn a_screen_seen_obliquely_maps_a_point_inside_a_triangle_perspective_correctly() {
        let to_world = Mat4::from_rotation_y(1.2);
        let view_proj = camera_at(Vec3::Z * 2.0);
        let projected = square().project(to_world, view_proj, WINDOW);
        let uv = Vec2::new(0.25, 0.35);
        let on_square = Vec3::new(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0);
        let clip = view_proj * to_world * on_square.extend(1.0);
        let window = ndc_to_window(clip.xy() / clip.w, WINDOW);
        assert_near(projected.uv_at(window), uv);
    }
}
