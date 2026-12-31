use eframe::egui;

use crate::StencilApp;
use crate::operations;
use crate::rows::{GeometryDrag, OpKey};
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

impl StencilApp {
    /// Change an operation's kind, following the kind with its name when that
    /// name is still the old kind's default. A custom name survives untouched.
    pub(crate) fn set_operation_kind(&mut self, id: u64, kind: stencilcraft_doc::OperationKind) {
        let (current_kind, current_name) =
            match self.engine.doc.operations.iter().find(|op| op.id == id) {
                Some(op) if op.kind != kind => (op.kind, op.name.clone()),
                _ => return,
            };
        if operations::is_default_operation_name(&current_name, current_kind) {
            let name = operations::default_operation_name(kind);
            self.run_command(Command::Document(DocumentCommand::OperationRename {
                id,
                name,
            }));
        }
        self.run_command(Command::Document(DocumentCommand::OperationSetKind {
            id,
            kind,
        }));
    }

    /// Select exactly `ids`, with no widening to groups: what a Geometry or
    /// Operations row names is what gets selected.
    pub fn select_exact(&mut self, ids: impl IntoIterator<Item = u64>) {
        self.operation_highlight = None;
        let mut selected = Vec::new();
        for id in ids {
            let selectable = self
                .engine
                .doc
                .get_shape(id)
                .is_some_and(stencilcraft_ui_egui::is_selectable);
            if selectable && !selected.contains(&id) {
                selected.push(id);
            }
        }
        if !selected.is_empty() {
            // Shapes and a placed image are not picked together.
            self.selected_image = None;
            self.selected_images.clear();
        }
        if !self.selected_shapes.is_empty() && self.selected_shapes != selected {
            self.last_selection = self.selected_shapes.clone();
        }
        self.selected_shape = selected.last().copied();
        self.selected_shapes = selected;
    }

    /// Select exactly the shapes of operation `op_id`. Group mates outside the operation
    /// stay unselected, and hidden or locked members are skipped.
    pub(crate) fn select_operation_members(&mut self, op_id: u64) {
        let members = self
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == op_id)
            .map(|op| op.members.clone())
            .unwrap_or_default();
        self.select_exact(members);
        // The operation's members replace the whole pick, placed images included.
        self.selected_images.clear();
        self.selected_image = None;
    }

    pub(crate) fn selected_operation_ids(&self) -> Vec<u64> {
        self.op_selection
            .items
            .iter()
            .map(|key| match key {
                OpKey::Op(id) => *id,
                OpKey::Member { op, .. } => *op,
            })
            .filter(|id| self.operation_index(*id).is_some())
            .collect()
    }

    /// Where operation `id` sits in the pass order.
    pub(crate) fn operation_index(&self, id: u64) -> Option<usize> {
        self.engine.doc.operations.iter().position(|op| op.id == id)
    }

    /// Drop selected operation rows whose operation (or member) no longer exists.
    pub(crate) fn prune_operation_selection(&mut self) {
        let doc = &self.engine.doc;
        let exists = |key: &OpKey| match *key {
            OpKey::Op(id) => doc.operations.iter().any(|op| op.id == id),
            OpKey::Member { op, shape } => doc
                .operations
                .iter()
                .any(|entry| entry.id == op && entry.members.contains(&shape)),
        };
        let selection = &mut self.op_selection;
        selection.items.retain(exists);
        if selection.lead.as_ref().is_some_and(|key| !exists(key)) {
            selection.lead = selection.items.last().copied();
        }
        if selection.anchor.as_ref().is_some_and(|key| !exists(key)) {
            selection.anchor = selection.items.first().copied();
        }
    }

    /// The operation under the operations selection.
    pub(crate) fn current_operation_id(&self) -> Option<u64> {
        let key = self
            .op_selection
            .lead
            .or_else(|| self.op_selection.items.first().copied())?;
        let id = match key {
            OpKey::Op(id) => id,
            OpKey::Member { op, .. } => op,
        };
        self.operation_index(id).map(|_| id)
    }

    /// Add `ids` to operation `id`; the command skips ids already present.
    pub(crate) fn add_shapes_to_operation(&mut self, id: u64, ids: &[u64]) {
        let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id) else {
            self.status = "the target operation no longer exists".to_string();
            return;
        };
        if op.locked {
            self.status = format!("{} is locked", op.name);
            return;
        }
        if ids.is_empty() {
            self.status = "select geometry to add to the operation".to_string();
            return;
        }
        let name = op.name.clone();
        let images = ids
            .iter()
            .filter(|id| self.engine.doc.get_image(**id).is_some())
            .count();
        let shapes = ids.len() - images;
        self.run_command(Command::Document(DocumentCommand::OperationAddMembers {
            id,
            ids: ids.to_vec(),
        }));
        self.status = match (shapes, images) {
            (s, 0) => format!("added {s} shape(s) to {name}"),
            (0, i) => format!("added {i} image(s) to {name}"),
            (s, i) => format!("added {s} shape(s) and {i} image(s) to {name}"),
        };
    }

    /// Add a Geometry row drag to operation `id`. Membership is geometry: the drop adds
    /// whatever row was dragged, whatever the operation's kind or strategy, and it never
    /// creates an operation or changes the target's.
    pub(crate) fn add_geometry_to_operation(&mut self, id: u64, drag: &GeometryDrag) {
        let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id) else {
            self.status = "the target operation no longer exists".to_string();
            return;
        };
        if op.locked {
            self.status = format!("{} is locked", op.name);
            return;
        }
        let held = op.members.clone();
        let mut ids = drag.shapes.clone();
        ids.extend(drag.images.iter().copied());
        ids.retain(|id| !held.contains(id));
        if ids.is_empty() {
            self.status = format!("{} already holds that geometry", op.name);
            return;
        }
        self.add_shapes_to_operation(id, &ids);
    }

    /// Add the geometry selection to the current operation: the selected shapes and the
    /// selected image alike, whatever the operation's strategy.
    pub(crate) fn add_selected_to_current_operation(&mut self) {
        let Some(id) = self.current_operation_id() else {
            self.status = "select an operation to add the geometry to".to_string();
            return;
        };
        let ids = self.picked_geometry();
        self.add_shapes_to_operation(id, &ids);
    }

    /// Prune invalidated redo entries in `profile_colour_ops` after a fresh command runs on
    /// `engine_id`.
    pub(crate) fn prune_profile_colour_redo(&mut self, engine_id: u64, depth: usize, strict: bool) {
        if let Some(ops) = self.profile_colour_ops.get_mut(&engine_id) {
            for track in ops.values_mut() {
                if strict {
                    track.retain(|&d, _| d < depth);
                } else {
                    track.retain(|&d, _| d <= depth);
                }
            }
        }
    }

    /// Record that `op_id`'s stored colour at `depth` came from linking or recolouring a profile
    /// on `engine_id`.
    pub(crate) fn mark_profile_colour_op_for(
        &mut self,
        engine_id: u64,
        depth: usize,
        op_id: u64,
        color: &str,
    ) {
        let track = self
            .profile_colour_ops
            .entry(engine_id)
            .or_default()
            .entry(op_id)
            .or_default();
        track.retain(|&d, _| d < depth);
        track.insert(depth, Some(color.to_ascii_lowercase()));
    }

    /// Record that `op_id`'s stored colour came from linking or recolouring a profile on the
    /// active document.
    pub(crate) fn mark_profile_colour_op(&mut self, op_id: u64, color: &str) {
        self.mark_profile_colour_op_for(
            self.engine.instance_id(),
            self.engine.undo_labels().len(),
            op_id,
            color,
        );
    }

    /// Record that `op_id` took an explicit custom or cleared colour at the current undo depth.
    pub(crate) fn unmark_profile_colour_op(&mut self, op_id: u64) {
        let engine_id = self.engine.instance_id();
        let depth = self.engine.undo_labels().len();
        let track = self
            .profile_colour_ops
            .entry(engine_id)
            .or_default()
            .entry(op_id)
            .or_default();
        track.retain(|&d, _| d < depth);
        track.insert(depth, None);
    }

    /// Whether `op`'s colour on `engine` is still linked to `profile` (not detached in
    /// `detached_ops` and not carrying an independent custom colour). Uses undo-depth-indexed
    /// provenance so undo/redo never confuses a restored explicit colour with a later profile
    /// colour of the same hex.
    pub(crate) fn is_colour_linked_to_profile_for(
        &self,
        engine: &stencilcraft_engine::Engine,
        detached_ops: &std::collections::BTreeSet<u64>,
        op: &stencilcraft_doc::Operation,
        profile: &operations::Profile,
        expected_color: &str,
    ) -> bool {
        if detached_ops.contains(&op.id)
            || op.kind != profile.kind
            || op.settings != profile.settings
        {
            return false;
        }
        let Some(stored) = op.color.as_deref() else {
            return true;
        };
        let depth = engine.undo_labels().len();
        if let Some(entry) = self
            .profile_colour_ops
            .get(&engine.instance_id())
            .and_then(|ops| ops.get(&op.id))
            .and_then(|track| track.range(..=depth).next_back())
            .map(|(_, recorded)| recorded)
        {
            return match entry {
                Some(recorded) => stored.eq_ignore_ascii_case(recorded),
                None => false,
            };
        }
        stored.eq_ignore_ascii_case(expected_color)
    }

    /// Whether `op`'s colour is still linked to `profile` on the active document.
    pub(crate) fn is_colour_linked_to_profile(
        &self,
        op: &stencilcraft_doc::Operation,
        profile: &operations::Profile,
        expected_color: &str,
    ) -> bool {
        self.is_colour_linked_to_profile_for(
            &self.engine,
            &self.detached_ops,
            op,
            profile,
            expected_color,
        )
    }

    /// The colour shown for profile `index`, reflecting an active live colour picker draft.
    pub(crate) fn preview_profile_colour(&self, index: usize) -> egui::Color32 {
        if let Some((open_idx, _)) = self.profile_color_popup
            && open_idx == index
            && self.color_popup_dirty
            && self.color_popup_engine == Some(self.engine.instance_id())
        {
            return self.color_popup_value;
        }
        self.prefs
            .profiles
            .get(index)
            .map(operations::profile_color)
            .unwrap_or(egui::Color32::WHITE)
    }

    /// Live preview colour override when an operation or profile colour picker is open
    /// and dirty on the active document.
    fn live_operation_colour_override(
        &self,
        op: &stencilcraft_doc::Operation,
    ) -> Option<egui::Color32> {
        if self.color_popup_engine != Some(self.engine.instance_id()) || !self.color_popup_dirty {
            return None;
        }
        if matches!(self.color_popup, Some((open_id, _)) if open_id == op.id) {
            return Some(self.color_popup_value);
        }
        if let Some((profile_idx, _)) = self.profile_color_popup
            && let Some(profile) = self.prefs.profiles.get(profile_idx)
            && self.is_colour_linked_to_profile(op, profile, &profile.color)
        {
            return Some(self.color_popup_value);
        }
        None
    }

    /// The colour an operation is shown in: an active colour-picker preview first, then
    /// its linked profile's colour when its colour is linked to that profile, else its own
    /// stored colour, else its kind's default.
    pub fn operation_colour(&self, op: &stencilcraft_doc::Operation) -> egui::Color32 {
        if let Some(preview) = self.live_operation_colour_override(op) {
            return preview;
        }
        if let Some(profile) = operations::matching_profile(op, &self.prefs.profiles)
            && self.is_colour_linked_to_profile(op, profile, &profile.color)
        {
            return operations::profile_color(profile);
        }
        stencilcraft_ui_egui::operation_swatch_color(op, self.theme)
    }

    /// Display colour overrides for the canvas: live picker previews and linked operations
    /// whose colour tracks a profile.
    pub(crate) fn linked_operation_colours(&self) -> Vec<(u64, egui::Color32)> {
        self.engine
            .doc
            .operations
            .iter()
            .filter(|op| {
                self.live_operation_colour_override(op).is_some()
                    || operations::matching_profile(op, &self.prefs.profiles).is_some_and(
                        |profile| self.is_colour_linked_to_profile(op, profile, &profile.color),
                    )
            })
            .map(|op| (op.id, self.operation_colour(op)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dragged_image_joins_whatever_operation_it_lands_on() {
        let mut app = StencilApp::new(None);
        let place = |app: &mut StencilApp, name: &str| {
            let image = stencilcraft_doc::RasterImage {
                id: 0,
                name: name.to_string(),
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: 10.0,
                height_mm: 10.0,
                rotation_deg: 0.0,
                width_px: 1,
                height_px: 1,
                png_base64: "x".into(),
                original_png_base64: None,
            };
            match app.engine.run(Command::ImagePlace { image }) {
                Ok(stencilcraft_engine::Effect::ImageAdded { id }) => id,
                other => panic!("image.place: {other:?}"),
            }
        };
        let first = place(&mut app, "first.png");
        let dragged = place(&mut app, "dragged.png");
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let shape = app
            .engine
            .doc
            .shapes()
            .last()
            .map(|shape| shape.id)
            .expect("one shape");
        let create = |app: &mut StencilApp, name: &str, raster: bool, member: u64| {
            app.run_command_result(Command::Document(DocumentCommand::OperationCreate {
                name: name.to_string(),
                kind: if raster {
                    stencilcraft_doc::OperationKind::Engrave
                } else {
                    stencilcraft_doc::OperationKind::Cut
                },
                settings: stencilcraft_doc::OperationSettings {
                    strategy: raster.then_some(stencilcraft_doc::Strategy::Raster),
                    raster: raster.then(Default::default),
                    ..Default::default()
                },
                color: None,
                icon: None,
                members: vec![member],
            }))
            .expect("operation.create");
            app.engine
                .doc
                .operations
                .last()
                .map(|op| op.id)
                .expect("operation created")
        };
        let raster = create(&mut app, "Engrave", true, first);
        let cut = create(&mut app, "Cut", false, shape);
        let drag = GeometryDrag {
            shapes: Vec::new(),
            images: vec![dragged],
        };

        app.add_geometry_to_operation(raster, &drag);

        assert_eq!(
            app.engine
                .doc
                .operations
                .iter()
                .find(|op| op.id == raster)
                .map(|op| op.members.clone()),
            Some(vec![first, dragged]),
            "the dropped image joins the Raster operation"
        );

        let before = app.engine.doc.operations.len();
        app.add_geometry_to_operation(cut, &drag);

        let target = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == cut)
            .expect("the drop keeps the target operation");
        assert_eq!(
            target.members,
            vec![shape, dragged],
            "the target keeps its shape and takes the dropped image"
        );
        assert_eq!(
            target.effective_strategy(),
            stencilcraft_doc::Strategy::Line,
            "the drop does not turn the operation raster"
        );
        assert_eq!(
            app.engine.doc.operations.len(),
            before,
            "the drop creates no operation"
        );
        assert!(
            app.status.contains("image"),
            "the status names what was added: {}",
            app.status
        );
    }

    #[test]
    fn an_image_dropped_on_a_cut_operation_stays_in_it() {
        let mut app = StencilApp::new(None);
        let image = stencilcraft_doc::RasterImage {
            id: 0,
            name: "photo.png".to_string(),
            x_mm: 0.0,
            y_mm: 0.0,
            width_mm: 10.0,
            height_mm: 10.0,
            rotation_deg: 0.0,
            width_px: 1,
            height_px: 1,
            png_base64: "x".into(),
            original_png_base64: None,
        };
        let image = match app.engine.run(Command::ImagePlace { image }) {
            Ok(stencilcraft_engine::Effect::ImageAdded { id }) => id,
            other => panic!("image.place: {other:?}"),
        };
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        // The shape joins the layer's Cut operation, which is what a person sees.
        let op = app.engine.doc.operations[0].id;
        let shape = app
            .engine
            .doc
            .shapes()
            .next()
            .map(|shape| shape.id)
            .expect("the added shape");
        app.run_command(Command::Document(DocumentCommand::OperationRemoveMembers {
            id: op,
            ids: vec![shape],
        }));
        assert!(app.engine.doc.operations[0].members.is_empty());

        app.add_geometry_to_operation(
            op,
            &GeometryDrag {
                shapes: Vec::new(),
                images: vec![image],
            },
        );

        let op = &app.engine.doc.operations[0];
        assert_eq!(op.members, vec![image], "the dropped photo is a member");
        assert_eq!(
            op.effective_strategy(),
            stencilcraft_doc::Strategy::Line,
            "the operation keeps the strategy the person chose"
        );
        assert_eq!(app.engine.doc.operations.len(), 1, "no operation created");
    }

    #[test]
    fn raster_operation_takes_the_selected_image() {
        use stencilcraft_engine::Effect;

        let mut app = StencilApp::new(None);
        let place = |app: &mut StencilApp, name: &str| {
            let image = stencilcraft_doc::RasterImage {
                id: 0,
                name: name.to_string(),
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: 10.0,
                height_mm: 10.0,
                rotation_deg: 0.0,
                width_px: 1,
                height_px: 1,
                png_base64: "x".into(),
                original_png_base64: None,
            };
            let Effect::ImageAdded { id } = app
                .engine
                .run(Command::ImagePlace { image })
                .expect("image.place")
            else {
                panic!("image.place");
            };
            id
        };
        let first = place(&mut app, "first");
        let second = place(&mut app, "second");
        app.run_command_result(Command::Document(DocumentCommand::OperationCreate {
            name: "raster".to_string(),
            kind: stencilcraft_doc::OperationKind::Engrave,
            settings: stencilcraft_doc::OperationSettings {
                strategy: Some(stencilcraft_doc::Strategy::Raster),
                raster: Some(Default::default()),
                ..Default::default()
            },
            color: None,
            icon: None,
            members: vec![first],
        }))
        .expect("operation.create");
        let op = app
            .engine
            .doc
            .operations
            .last()
            .map(|op| op.id)
            .expect("operation created");
        app.op_selection.lead = Some(OpKey::Op(op));
        app.selected_image = Some(second);
        app.selected_shapes.clear();

        app.add_selected_to_current_operation();

        assert_eq!(
            app.engine
                .doc
                .operations
                .last()
                .map(|op| op.members.clone()),
            Some(vec![first, second]),
            "the selected image becomes a Raster member"
        );
        assert!(
            app.status.contains("image"),
            "status names an image: {}",
            app.status
        );
    }

    #[test]
    fn every_picked_image_counts_as_geometry_and_in_the_bounds() {
        let mut app = StencilApp::new(None);
        let mut place = |x_mm: f64| {
            let image = stencilcraft_doc::RasterImage {
                id: 0,
                name: "photo".to_string(),
                x_mm,
                y_mm: 0.0,
                width_mm: 10.0,
                height_mm: 10.0,
                rotation_deg: 0.0,
                width_px: 1,
                height_px: 1,
                png_base64: "x".into(),
                original_png_base64: None,
            };
            match app.engine.run(Command::ImagePlace { image }) {
                Ok(stencilcraft_engine::Effect::ImageAdded { id }) => Some(id),
                _ => None,
            }
        };
        let (Some(near), Some(far)) = (place(0.0), place(100.0)) else {
            panic!("images placed");
        };
        app.selected_images = vec![near, far];
        app.selected_image = Some(far);
        let geometry = app.picked_geometry();
        assert!(geometry.contains(&near) && geometry.contains(&far));
        assert_eq!(geometry.len(), 2, "no id twice");
        let bounds = app.picked_bounds().expect("bounds of two images");
        assert!(bounds.width() > 100.0, "the box spans both images");
    }

    #[test]
    fn the_tree_follows_a_switch_between_two_picked_images() {
        let mut app = StencilApp::new(None);
        let mut ids = Vec::new();
        for x_mm in [0.0, 50.0] {
            let image = stencilcraft_doc::RasterImage {
                id: 0,
                name: "photo".to_string(),
                x_mm,
                y_mm: 0.0,
                width_mm: 10.0,
                height_mm: 10.0,
                rotation_deg: 0.0,
                width_px: 1,
                height_px: 1,
                png_base64: "x".into(),
                original_png_base64: None,
            };
            if let Ok(stencilcraft_engine::Effect::ImageAdded { id }) =
                app.engine.run(Command::ImagePlace { image })
            {
                ids.push(id);
            }
        }
        let [first, second] = ids[..] else {
            panic!("two images placed");
        };
        app.selected_images = vec![first];
        app.selected_image = Some(first);
        app.sync_geometry_with_selection();
        app.selected_images = vec![second];
        app.selected_image = Some(second);
        app.sync_geometry_with_selection();
        assert!(
            app.geo_selection
                .items
                .contains(&crate::rows::GeoKey::Image(second)),
            "the tree row follows the canvas pick"
        );
        assert!(
            !app.geo_selection
                .items
                .contains(&crate::rows::GeoKey::Image(first))
        );
    }

    #[test]
    fn selecting_members_leaves_group_mates_outside_the_operation_unselected() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 20.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        app.run_command(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: Vec::new(),
            name: "G".to_string(),
        }));
        app.run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "Cut".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            icon: None,
            members: vec![1],
        }));
        let op = app
            .engine
            .doc
            .operations
            .last()
            .map(|op| op.id)
            .unwrap_or(0);
        assert_eq!(
            app.engine
                .doc
                .operations
                .last()
                .map(|op| op.members.clone()),
            Some(vec![1])
        );

        // Images picked before (Select All) do not stay beside the operation's members.
        app.selected_images = vec![42];
        app.selected_image = Some(42);
        app.select_operation_members(op);

        assert_eq!(app.selected_shapes, vec![1]);
        assert!(app.selected_images.is_empty());
        assert_eq!(app.selected_image, None);
    }

    #[test]
    fn explicit_custom_operation_colour_survives_cleared_detached_ops_while_none_inherits_profile()
    {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let cut = app
            .prefs
            .profiles
            .iter()
            .position(|p| p.kind == stencilcraft_doc::OperationKind::Cut)
            .expect("Cut profile");
        app.prefs.profiles[cut].color = "#ccccff".to_string();
        let op_id = app.engine.doc.operations[0].id;
        assert!(app.engine.doc.operations[0].color.is_none());
        let lilac = egui::Color32::from_rgb(0xcc, 0xcc, 0xff);
        assert_eq!(app.operation_colour(&app.engine.doc.operations[0]), lilac);

        // Give the operation an explicit custom colour, then simulate reopening (detached_ops empty).
        app.run_command(Command::Document(DocumentCommand::OperationSetColor {
            id: op_id,
            color: Some("#ff00aa".to_string()),
        }));
        app.detached_ops.clear();
        let custom = egui::Color32::from_rgb(0xff, 0x00, 0xaa);
        assert_eq!(app.operation_colour(&app.engine.doc.operations[0]), custom);
        assert!(app.linked_operation_colours().is_empty());
    }

    #[test]
    fn operation_colour_live_preview_and_cancel_leaves_doc_and_detached_untouched() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let op_id = app.engine.doc.operations[0].id;
        let rev_before = app.engine.revision();
        let ctx = egui::Context::default();
        let mut anchor = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            use craft_ui::contract::Show as _;
            anchor = Some(craft_ui::display::Text::new("anchor").show(ui));
        });
        output.textures_delta.clear();
        let anchor = anchor.expect("anchor");
        app.color_popup = Some((op_id, anchor));
        app.color_popup_open = true;
        app.color_popup_engine = Some(app.engine.instance_id());
        app.color_popup_value = egui::Color32::from_rgb(0x12, 0x34, 0x56);
        app.color_popup_dirty = true;

        assert_eq!(
            app.operation_colour(&app.engine.doc.operations[0]),
            egui::Color32::from_rgb(0x12, 0x34, 0x56)
        );
        assert!(
            app.linked_operation_colours()
                .contains(&(op_id, egui::Color32::from_rgb(0x12, 0x34, 0x56)))
        );
        assert_eq!(app.engine.revision(), rev_before);

        // Simulate Escape cancel.
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let mut output = ctx.run_ui(input, |ui| {
            app.operation_color_popup(ui);
        });
        output.textures_delta.clear();
        assert!(app.color_popup.is_none());
        assert!(!app.color_popup_dirty);
        assert!(!app.detached_ops.contains(&op_id));
        assert!(app.engine.doc.operations[0].color.is_none());
        assert_eq!(app.engine.revision(), rev_before);
    }
}
