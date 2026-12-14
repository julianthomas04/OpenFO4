//! A horizontal-only scale of what one egui layer painted, as a Flash clip's `scaleX` scales its
//! children: egui's layer transforms scale both axes alike, so the painted shapes are scaled
//! themselves, text first turned into the glyph mesh it would be drawn as.

use std::sync::Arc;

use egui::epaint::{Mesh, Shape, Tessellator, TextShape};
use egui::layers::ShapeIdx;
use egui::{Context, LayerId, Pos2};

/// How one layer's shapes are scaled: about the vertical line at `origin_x`, by `scale_x`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SquashX {
    pub origin_x: f32,
    pub scale_x: f32,
}

impl SquashX {
    fn x(self, x: f32) -> f32 {
        self.origin_x + (x - self.origin_x) * self.scale_x
    }

    fn point(self, point: Pos2) -> Pos2 {
        Pos2::new(self.x(point.x), point.y)
    }

    /// Scales every shape `layer` painted since its first shape `from`.
    pub fn apply(self, ctx: &Context, layer: LayerId, from: ShapeIdx) {
        #[allow(
            clippy::redundant_closure_for_method_calls,
            reason = "the method path does not take the view's lifetime"
        )]
        let font_size = ctx.fonts(|fonts| fonts.font_image_size());
        let mut tessellator = Tessellator::new(
            ctx.pixels_per_point(),
            ctx.tessellation_options(|options| *options),
            font_size,
            Vec::new(),
        );
        ctx.graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            for index in from.0..list.next_idx().0 {
                list.mutate_shape(ShapeIdx(index), |clipped| {
                    self.shape(&mut clipped.shape, &mut tessellator);
                });
            }
        });
    }

    fn shape(self, shape: &mut Shape, tessellator: &mut Tessellator) {
        match shape {
            Shape::Noop | Shape::Callback(_) => {}
            Shape::Vec(shapes) => {
                for shape in shapes {
                    self.shape(shape, tessellator);
                }
            }
            Shape::Circle(circle) => circle.center = self.point(circle.center),
            Shape::Ellipse(ellipse) => {
                ellipse.center = self.point(ellipse.center);
                ellipse.radius.x *= self.scale_x;
            }
            Shape::LineSegment { points, .. } => {
                for point in points {
                    *point = self.point(*point);
                }
            }
            Shape::Path(path) => {
                for point in &mut path.points {
                    *point = self.point(*point);
                }
            }
            Shape::Rect(rect) => {
                rect.rect.min.x = self.x(rect.rect.min.x);
                rect.rect.max.x = self.x(rect.rect.max.x);
            }
            Shape::Text(text) => {
                *shape = Shape::mesh(self.text_mesh(text, tessellator));
            }
            Shape::Mesh(mesh) => self.mesh(Arc::make_mut(mesh)),
            Shape::QuadraticBezier(curve) => {
                for point in &mut curve.points {
                    *point = self.point(*point);
                }
            }
            Shape::CubicBezier(curve) => {
                for point in &mut curve.points {
                    *point = self.point(*point);
                }
            }
        }
    }

    fn mesh(self, mesh: &mut Mesh) {
        for vertex in &mut mesh.vertices {
            vertex.pos = self.point(vertex.pos);
        }
    }

    fn text_mesh(self, text: &TextShape, tessellator: &mut Tessellator) -> Mesh {
        let mut mesh = Mesh::default();
        tessellator.tessellate_text(text, &mut mesh);
        self.mesh(&mut mesh);
        mesh
    }
}

#[cfg(test)]
mod tests {
    use egui::{Color32, FontId, Id, Order, RawInput, Rect};

    use super::*;

    fn layer() -> LayerId {
        LayerId::new(Order::Foreground, Id::new("squash-test"))
    }

    /// The shapes a frame painted into the test layer, squashed by `squash`.
    fn painted(squash: SquashX) -> Vec<Shape> {
        let ctx = Context::default();
        let mut output = ctx.run_ui(RawInput::default(), |_ui| {
            let painter = ctx.layer_painter(layer());
            let from = ctx.graphics_mut(|graphics| graphics.entry(layer()).next_idx());
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(110.0, 0.0), Pos2::new(130.0, 10.0)),
                0.0,
                Color32::WHITE,
            );
            painter.text(
                Pos2::new(100.0, 20.0),
                egui::Align2::LEFT_TOP,
                "Wide",
                FontId::proportional(20.0),
                Color32::WHITE,
            );
            squash.apply(&ctx, layer(), from);
        });
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect()
    }

    fn x_span(shape: &Shape) -> (f32, f32) {
        let rect = shape.visual_bounding_rect();
        (rect.min.x, rect.max.x)
    }

    #[test]
    fn shapes_and_text_narrow_about_the_origin_and_keep_their_height() {
        let plain = painted(SquashX {
            origin_x: 100.0,
            scale_x: 1.0,
        });
        let squashed = painted(SquashX {
            origin_x: 100.0,
            scale_x: 0.5,
        });

        assert_eq!(x_span(&squashed[0]), (105.0, 115.0));
        assert!(
            matches!(squashed[1], Shape::Mesh(_)),
            "text became its glyphs"
        );
        let (left, right) = x_span(&plain[1]);
        let (squashed_left, squashed_right) = x_span(&squashed[1]);
        assert!((squashed_left - (100.0 + (left - 100.0) * 0.5)).abs() < 0.5);
        assert!((squashed_right - (100.0 + (right - 100.0) * 0.5)).abs() < 0.5);
        assert!(
            (squashed[1].visual_bounding_rect().height()
                - plain[1].visual_bounding_rect().height())
            .abs()
                < 0.5
        );
    }
}
