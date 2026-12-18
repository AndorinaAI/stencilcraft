//! The Measure tool: drag a line on the design to read its length, its horizontal and
//! vertical extent and its angle. The measurement stays on the canvas until the next drag or
//! another tool; it is never part of the document.

use eframe::egui;
use stencilcraft_engine::document::{DocumentCommand, DocumentEffect, Measurement};
use stencilcraft_engine::{Command, Effect};
use stencilcraft_geom::Point;

use crate::{ActiveTool, StencilApp, panels};

impl StencilApp {
    /// The engine's measurement of `from` → `to` (millimetres).
    pub fn measure(&mut self, from: Point, to: Point) -> Option<Measurement> {
        match self
            .engine
            .run(Command::Document(DocumentCommand::MeasureDistance {
                from: [from.x, from.y],
                to: [to.x, to.y],
            })) {
            Ok(Effect::Document(DocumentEffect::Measure(m))) => Some(m),
            _ => None,
        }
    }

    /// One line of text for a measurement, in the person's units.
    pub fn measure_text(m: &Measurement) -> String {
        format!(
            "{}  (W {}, H {})  {:.1}°",
            panels::len(m.distance_mm),
            panels::len(m.dx_mm.abs()),
            panels::len(m.dy_mm.abs()),
            // The page is y-down; read the angle the way the screen shows it.
            -m.angle_degrees
        )
    }

    pub(crate) fn measure_canvas(
        &mut self,
        gesture: &crate::framework::CanvasInput,
        painter: &craft_ui::primitives::ContentPainterCx<'_>,
    ) {
        if gesture.started
            && let Some(press) = gesture.origin
        {
            let p = self.snap_world_point(self.view.screen_to_world(press.to_vec2()));
            self.measure_line = Some((p, p));
        }
        if gesture.dragging
            && let (Some(pointer), Some((from, _))) = (gesture.at, self.measure_line)
        {
            let to = self.snap_world_point(self.view.screen_to_world(pointer.to_vec2()));
            let to = crate::line_end(from, to, crate::DragMods::from(gesture.pointer.mods));
            self.measure_line = Some((from, to));
        }
        let Some((from, to)) = self.measure_line else {
            return;
        };
        if self.active_tool != ActiveTool::Measure {
            return;
        }
        let colour = stencilcraft_ui_egui::Palette::for_theme(self.theme).selection;
        let (a, b) = (
            self.view.world_to_screen(from),
            self.view.world_to_screen(to),
        );
        painter.with_draw(|draw| {
            use craft_ui::primitives::{DataWidth, PaintShape};
            let width = DataWidth::points(1.5);
            let ink = craft_ui::style::DataColor::from(colour);
            draw.stroke(&PaintShape::Path(vec![a, b]), width, ink);
            for end in [a, b] {
                draw.stroke(&PaintShape::Circle(end, 3.0), width, ink);
            }
        });
        if let Some(m) = self.measure(from, to) {
            let text = Self::measure_text(&m);
            if gesture.stopped {
                self.status = format!("measured {text}");
            }
            let at = a.lerp(b, 0.5) + egui::vec2(8.0, -18.0);
            painter.with_draw(|draw| {
                let run = craft_ui::primitives::TextRun::new(text)
                    .role(craft_theme::TypeRole::Caption)
                    .data_color(colour.into());
                let layout = draw.layout(&run, f32::INFINITY);
                let rect = egui::Rect::from_min_size(at, layout.size()).expand(3.0);
                draw.surface(
                    rect,
                    craft_ui::style::SurfaceKind::Sunken,
                    craft_ui::style::Corners::All,
                );
                draw.galley(at, &layout);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measuring_reads_length_extent_and_screen_angle() {
        let mut app = StencilApp::new(None);
        let m = app
            .measure(Point::new(0.0, 0.0), Point::new(30.0, -40.0))
            .expect("measured");
        assert!((m.distance_mm - 50.0).abs() < 1e-9);
        let text = StencilApp::measure_text(&m);
        assert!(
            text.contains("53.1°"),
            "up and right reads positive: {text}"
        );
        // Nothing is added to the document.
        assert!(app.engine.doc.shapes().next().is_none());
        assert!(!app.engine.can_undo());
    }
}
