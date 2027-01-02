//! Interactive Region Fill (paint-bucket) tool and batch extraction of enclosed regions
//! from open, compound, or self-intersecting paths.

use eframe::egui;
use stencilcraft_engine::{Command, Effect};
use stencilcraft_geom::{ExtractedRegion, Point, RegionOptions};

use crate::{ActiveTool, StencilApp, i18n};

/// Cached region-detection state for the interactive Region Fill tool.
#[derive(Clone, Debug)]
pub struct RegionFillState {
    pub fill_hex: String,
    pub close_gap_mm: f64,
    pub cut_outline: bool,
    cache_key: Option<(u64, u64, u64)>,
    cached_regions: Vec<ExtractedRegion>,
}

impl Default for RegionFillState {
    fn default() -> Self {
        Self {
            fill_hex: "#4363d8".to_string(),
            close_gap_mm: 0.0,
            cut_outline: false,
            cache_key: None,
            cached_regions: Vec::new(),
        }
    }
}

impl StencilApp {
    /// Source shapes inspected by Region Fill: the unlocked, visible selection when non-empty,
    /// otherwise empty (meaning all visible, unlocked, non-guide shapes in the document).
    pub(crate) fn region_fill_source_ids(&self) -> Vec<u64> {
        self.selected_shapes
            .iter()
            .copied()
            .filter(|&id| {
                self.engine
                    .doc
                    .get_shape(id)
                    .is_some_and(|shape| !shape.hidden && !self.engine.doc.shape_locked(id))
            })
            .collect()
    }

    fn refresh_region_fill_cache(&mut self) {
        let gap = if self.region_fill.close_gap_mm.is_finite() {
            self.region_fill.close_gap_mm.clamp(0.0, 500.0)
        } else {
            0.0
        };
        let key = (
            self.engine.instance_id(),
            self.engine.revision(),
            gap.to_bits(),
        );
        if self.region_fill.cache_key == Some(key) {
            return;
        }
        let paths: Vec<stencilcraft_geom::BezPath> = self
            .engine
            .doc
            .shapes()
            .filter(|shape| {
                !shape.hidden
                    && !self.engine.doc.shape_locked(shape.id)
                    && self.engine.doc.layer_of_shape(shape.id).is_none_or(|idx| {
                        self.engine.doc.layers.get(idx).is_some_and(|l| l.visible)
                    })
                    && shape.production.send != Some(stencilcraft_doc::SendAssign::Ignore)
                    && !self
                        .engine
                        .doc
                        .operation_of_shape(shape.id)
                        .is_some_and(|op| op.kind.is_guide())
            })
            .map(|shape| shape.path.clone())
            .collect();
        let refs: Vec<&stencilcraft_geom::BezPath> = paths.iter().collect();
        let options = RegionOptions {
            close_gap_mm: gap,
            ..RegionOptions::default()
        };
        self.region_fill.cached_regions =
            stencilcraft_geom::extract_enclosed_regions(&refs, options).unwrap_or_default();
        self.region_fill.cache_key = Some(key);
    }

    /// Return the smallest enclosed region containing `world`, refreshing the cache if needed.
    pub fn region_fill_at(&mut self, world: Point) -> Option<ExtractedRegion> {
        if !(world.x.is_finite() && world.y.is_finite()) {
            return None;
        }
        self.refresh_region_fill_cache();
        self.region_fill
            .cached_regions
            .iter()
            .filter(|region| region.contains_point(world))
            .min_by(|a, b| a.area_mm2.total_cmp(&b.area_mm2))
            .cloned()
    }

    /// Handle hover preview and click extraction for `ActiveTool::RegionFill`.
    pub(crate) fn region_fill_canvas(
        &mut self,
        ui: &egui::Ui,
        gesture: &crate::framework::CanvasInput,
        painter: &craft_ui::primitives::ContentPainterCx<'_>,
        clip: egui::Rect,
    ) {
        if self.active_tool != ActiveTool::RegionFill {
            return;
        }
        if gesture.hover.is_some() {
            craft_ui::runtime::cursor::request(
                ui.ctx(),
                craft_behavior::CursorIcon::Crosshair.into(),
                craft_behavior::CursorPriority::Tool,
            );
        }
        let cursor = gesture.hover.or(gesture.pointer.pick_pos);
        if let Some(screen_pt) = cursor {
            let world = self.view.screen_to_world(screen_pt.to_vec2());
            if let Some(region) = self.region_fill_at(world) {
                let fallback = stencilcraft_ui_egui::Palette::for_theme(self.theme).selection;
                let base = stencilcraft_ui_egui::parse_hex_colour(&self.region_fill.fill_hex)
                    .unwrap_or(fallback);
                let fill = egui::Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(), 90);
                let path = region.to_bez_path();
                let preview_stroke = self.region_fill.cut_outline.then_some(fallback);
                stencilcraft_ui_egui::paint_preview_fill(
                    painter,
                    &self.view,
                    clip,
                    &path,
                    fill,
                    preview_stroke,
                );
            }
        }
        if let Some(click) = gesture.click {
            let world = self.view.screen_to_world(click.to_vec2());
            let close_gap_mm = if self.region_fill.close_gap_mm.is_finite() {
                self.region_fill.close_gap_mm.clamp(0.0, 500.0)
            } else {
                0.0
            };
            let fill_color = Some(self.region_fill.fill_hex.clone());
            match self.engine.run(Command::PathExtractRegions {
                ids: Vec::new(),
                point_mm: Some([world.x, world.y]),
                close_gap_mm,
                fill_color,
                keep_original: true,
                assign_operation: self.region_fill.cut_outline,
            }) {
                Ok(Effect::ShapesAdded { .. }) => {
                    self.status = i18n::t("filled enclosed region");
                }
                Ok(_) => {}
                Err(error) => self.status = error.to_string(),
            }
        }
    }

    /// Fill every enclosed region using the active Region Fill colour. In Region Fill mode
    /// it inspects all visible unlocked shapes; otherwise it uses the selection (or all
    /// eligible shapes when nothing is selected).
    pub fn fill_all_enclosed_regions_action(&mut self) {
        let close_gap_mm = if self.region_fill.close_gap_mm.is_finite() {
            self.region_fill.close_gap_mm.clamp(0.0, 500.0)
        } else {
            0.0
        };
        let ids = if self.active_tool == ActiveTool::RegionFill {
            Vec::new()
        } else {
            self.region_fill_source_ids()
        };
        match self.engine.run(Command::PathExtractRegions {
            ids,
            point_mm: None,
            close_gap_mm,
            fill_color: Some(self.region_fill.fill_hex.clone()),
            keep_original: true,
            assign_operation: self.region_fill.cut_outline,
        }) {
            Ok(Effect::ShapesAdded { ids: added }) => {
                let count = added.len();
                if self.active_tool != ActiveTool::RegionFill {
                    self.set_selection(added);
                }
                self.status = i18n::fill(
                    "filled {count} enclosed region(s)",
                    &[("count", &count.to_string())],
                );
            }
            Ok(_) => {}
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Batch action (`Object > Path > Extract Enclosed Regions`): extract every enclosed
    /// region as closed vector shapes grouped in `Enclosed Regions`.
    pub fn extract_enclosed_regions_action(&mut self) {
        let close_gap_mm = if self.region_fill.close_gap_mm.is_finite() {
            self.region_fill.close_gap_mm.clamp(0.0, 500.0)
        } else {
            0.0
        };
        let ids = self.region_fill_source_ids();
        match self.engine.run(Command::PathExtractRegions {
            ids,
            point_mm: None,
            close_gap_mm,
            fill_color: None,
            keep_original: true,
            assign_operation: true,
        }) {
            Ok(Effect::ShapesAdded { ids: added }) => {
                let count = added.len();
                self.set_selection(added);
                self.status = i18n::fill(
                    "extracted {count} closed region(s) (grouped in Enclosed Regions)",
                    &[("count", &count.to_string())],
                );
            }
            Ok(_) => {}
            Err(error) => self.status = error.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_geom::BezPath;

    fn add_figure_eight(app: &mut StencilApp) -> u64 {
        let mut fig8 = BezPath::new();
        fig8.move_to((0.0, 0.0));
        fig8.line_to((20.0, 20.0));
        fig8.line_to((20.0, 0.0));
        fig8.line_to((0.0, 20.0));
        fig8.line_to((0.0, 0.0));
        let Effect::ShapeAdded { id } = app
            .engine
            .run(Command::ShapeAddPath {
                path: fig8,
                style: stencilcraft_doc::CutStyle::Cut,
            })
            .unwrap()
        else {
            panic!("expected ShapeAdded");
        };
        id
    }

    #[test]
    fn region_fill_detects_each_cell_independently_and_syncs_colour() {
        let mut app = StencilApp::new(None);
        let src = add_figure_eight(&mut app);

        let left = app
            .region_fill_at(Point::new(3.0, 10.0))
            .expect("left cell");
        let right = app
            .region_fill_at(Point::new(17.0, 10.0))
            .expect("right cell");
        assert_ne!(left.outer, right.outer);
        assert!(app.region_fill_at(Point::new(40.0, 40.0)).is_none());

        // Fill left cell via engine command with active fill colour.
        app.region_fill.fill_hex = "#e6194b".to_string();
        let Effect::ShapesAdded { ids: first } = app
            .engine
            .run(Command::PathExtractRegions {
                ids: vec![src],
                point_mm: Some([3.0, 10.0]),
                close_gap_mm: 0.0,
                fill_color: Some(app.region_fill.fill_hex.clone()),
                keep_original: true,
                assign_operation: false,
            })
            .unwrap()
        else {
            panic!("expected ShapesAdded");
        };
        assert_eq!(first.len(), 1);
        assert!(app.engine.doc.get_shape(src).is_some());
        assert_eq!(
            app.engine
                .doc
                .get_shape(first[0])
                .unwrap()
                .production
                .fill_color
                .as_deref(),
            Some("#e6194b")
        );

        // Selecting a fill colour syncs RegionFillState.fill_hex.
        app.set_selection(vec![first[0]]);
        app.set_selection_colour(
            crate::colour_panels::ColourTarget::Fill,
            Some("#3cb44b".to_string()),
        );
        assert_eq!(app.region_fill.fill_hex, "#3cb44b");
    }

    #[test]
    fn extract_enclosed_regions_action_creates_group_in_one_undo_step() {
        let mut app = StencilApp::new(None);
        let src = add_figure_eight(&mut app);
        app.set_selection(vec![src]);
        app.extract_enclosed_regions_action();
        assert_eq!(app.selected_shapes.len(), 2);
        assert_eq!(app.engine.doc.groups.len(), 1);
        assert!(app.engine.doc.get_shape(src).is_some());
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.shape_count(), 1);
        assert!(app.engine.doc.groups.is_empty());
    }

    #[test]
    fn region_fill_cache_invalidates_on_document_revision_or_instance_change() {
        let mut app = StencilApp::new(None);
        let src = add_figure_eight(&mut app);
        assert!(app.region_fill_at(Point::new(3.0, 10.0)).is_some());
        let first_key = app.region_fill.cache_key;

        app.engine
            .run(Command::ShapeMove {
                id: src,
                dx_mm: 50.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert!(app.region_fill_at(Point::new(3.0, 10.0)).is_none());
        assert!(app.region_fill_at(Point::new(53.0, 10.0)).is_some());
        assert_ne!(app.region_fill.cache_key, first_key);
    }

    #[test]
    fn nested_region_fill_uses_all_shapes_and_does_not_anchor_selection() {
        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::RegionFill;
        let Effect::ShapeAdded { id: _outer } = app
            .engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 40.0,
            })
            .unwrap()
        else {
            panic!("expected outer rect");
        };
        let Effect::ShapeAdded { id: inner } = app
            .engine
            .run(Command::ShapeAddRect {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            })
            .unwrap()
        else {
            panic!("expected inner rect");
        };
        // Only the inner square is selected, yet the outer ring must still be detected.
        app.set_selection(vec![inner]);
        let ring = app
            .region_fill_at(Point::new(5.0, 5.0))
            .expect("outer ring region");
        assert_eq!(ring.holes.len(), 1);
        let center = app
            .region_fill_at(Point::new(20.0, 20.0))
            .expect("inner square region");
        assert!(center.holes.is_empty());

        app.region_fill.fill_hex = "#e6194b".to_string();
        let Effect::ShapesAdded { ids: ring_ids } = app
            .engine
            .run(Command::PathExtractRegions {
                ids: Vec::new(),
                point_mm: Some([5.0, 5.0]),
                close_gap_mm: 0.0,
                fill_color: Some(app.region_fill.fill_hex.clone()),
                keep_original: true,
                assign_operation: false,
            })
            .unwrap()
        else {
            panic!("expected ring shape");
        };
        assert_eq!(app.selected_shapes, vec![inner]);
        app.region_fill.fill_hex = "#3cb44b".to_string();
        let Effect::ShapesAdded { ids: center_ids } = app
            .engine
            .run(Command::PathExtractRegions {
                ids: Vec::new(),
                point_mm: Some([20.0, 20.0]),
                close_gap_mm: 0.0,
                fill_color: Some(app.region_fill.fill_hex.clone()),
                keep_original: true,
                assign_operation: false,
            })
            .unwrap()
        else {
            panic!("expected center shape");
        };
        assert_eq!(
            app.engine
                .doc
                .get_shape(ring_ids[0])
                .unwrap()
                .production
                .fill_color
                .as_deref(),
            Some("#e6194b")
        );
        assert_eq!(
            app.engine
                .doc
                .get_shape(center_ids[0])
                .unwrap()
                .production
                .fill_color
                .as_deref(),
            Some("#3cb44b")
        );
    }

    #[test]
    fn fill_all_enclosed_regions_fills_with_active_colour_in_one_undo_step() {
        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::RegionFill;
        let _src = add_figure_eight(&mut app);
        app.region_fill.fill_hex = "#f58231".to_string();
        app.fill_all_enclosed_regions_action();
        assert_eq!(app.engine.doc.shape_count(), 3);
        let filled: Vec<_> = app
            .engine
            .doc
            .shapes()
            .filter(|s| s.production.fill_color.as_deref() == Some("#f58231"))
            .collect();
        assert_eq!(filled.len(), 2);
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.shape_count(), 1);
    }

    #[test]
    fn cut_outline_toggle_controls_operation_assignment() {
        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::RegionFill;
        assert!(!app.region_fill.cut_outline);
        let src = add_figure_eight(&mut app);

        app.fill_all_enclosed_regions_action();
        let fill_only_ids: Vec<u64> = app
            .engine
            .doc
            .shapes()
            .filter(|s| s.id != src)
            .map(|s| s.id)
            .collect();
        assert_eq!(fill_only_ids.len(), 2);
        for &id in &fill_only_ids {
            assert!(app.engine.doc.operation_of_shape(id).is_none());
            assert_eq!(
                app.engine.doc.get_shape(id).unwrap().production.send,
                Some(stencilcraft_doc::SendAssign::Ignore)
            );
        }

        assert!(app.engine.undo());
        app.region_fill.cut_outline = true;
        app.fill_all_enclosed_regions_action();
        let cut_ids: Vec<u64> = app
            .engine
            .doc
            .shapes()
            .filter(|s| s.id != src)
            .map(|s| s.id)
            .collect();
        assert_eq!(cut_ids.len(), 2);
        for &id in &cut_ids {
            assert!(app.engine.doc.operation_of_shape(id).is_some());
            assert_eq!(app.engine.doc.get_shape(id).unwrap().production.send, None);
        }
    }
}
