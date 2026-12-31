use crate::StencilApp;
use crate::bulk::BulkKind;
use crate::rows::{
    EYE_COLUMN, GeometryDrag, Highlight, LINK_COLUMN, LOCK_COLUMN, MembersDrag, NAME_COLUMN, OpKey,
    OpReorderDrag, OpRowInfo, OpSource, OpsDrag, RowVisual, operation_icon,
};
use craft_behavior::{EditEvent, IconId, Selection};
use craft_theme::{ControlSize, Srgba};
use craft_ui::buttons::IconButton;
use craft_ui::choice::Swatch;
use craft_ui::contract::{
    Bind, CollectionEvent, ColumnSpec, Entry, Props as _, Show as _, ShowCollection as _,
    ShowContainer as _, ToggleColumn, Trigger,
};
use craft_ui::layout_components::Row;
use craft_ui::list::{List, ListRow, RowEvent, RowInk, ToggleCell, ToggleFace, ToggleState};
use craft_ui::menu::{Menu, MenuItem};
use craft_ui::primitives::IconSpec;
use craft_ui::sections::{Panel, Section};
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

impl StencilApp {
    /// The Layers workspace panel: geometry as geometry (groups + shapes) and
    /// operations as operations (`Document.operations`), side by side.
    pub fn layers_panel(&mut self, ui: &mut egui::Ui) {
        self.geometry_panel(ui);
        self.operations_panel(ui);
    }

    /// Overlays anchored to widgets inside the dock panels. Rendered once
    /// after the dock so split Geometry/Operations panels keep their popups.
    pub fn operation_overlays(&mut self, ui: &mut egui::Ui) {
        self.bulk_confirm_dialog(ui);
        self.assign_operation_dialog(ui);
        self.tag_overflow_popup(ui);
        self.operation_settings_popup(ui);
        self.operation_rename_popup(ui);
        self.operation_color_popup(ui);
        self.profile_color_popup(ui);
        self.profile_link_confirm_dialog(ui);
        self.profile_apply_confirm_dialog(ui);
        self.profile_settings_popup(ui);
    }

    /// The Operations panel: `Document.operations` with icon, derived pass
    /// number, colour swatch, baked profile and member count. The eye is the
    /// document's visibility.
    pub fn operations_panel(&mut self, ui: &mut egui::Ui) {
        let list_id = ui.make_persistent_id("operations-list");
        let hits = OpHits::default();
        self.prune_operation_selection();
        let (op_rows, visuals) = self.operation_row_model();
        let mut pass = OpPass {
            events: Vec::new(),
            bulk: None,
            add_to_current: false,
            selection: std::mem::take(&mut self.op_selection),
        };
        let source = OpSource {
            rows: &op_rows,
            doc: &self.engine.doc,
        };
        let list = OpListCtx {
            list_id,
            source: &source,
            visuals: &visuals,
            hits: &hits,
        };

        Panel::new("Operations")
            .footer(|ui, _| new_operation_footer(ui, &mut pass.bulk, &mut pass.add_to_current))
            .show(ui, |ui, _| {
                let _ = Section::fixed("Operations")
                    .id_salt("operations-list-header")
                    .show(ui, |ui, _| {
                        self.operations_list(ui, &list, &mut pass.events, &mut pass.selection);
                    });
            });

        let OpPass {
            events,
            bulk,
            add_to_current,
            selection,
        } = pass;
        self.op_selection = selection;

        if add_to_current {
            self.add_selected_to_current_operation();
        }
        if let Some((id, index, act, anchor)) = hits.row_action.take() {
            self.apply_row_action(id, index, act, anchor);
        }
        if let Some((op, shape)) = hits.member_remove.take() {
            self.run_command(Command::Document(DocumentCommand::OperationRemoveMembers {
                id: op,
                ids: vec![shape],
            }));
        }
        self.apply_operation_events(ui, events);
        self.apply_operation_clicks(&hits);
        if let Some(kind) = bulk {
            self.request_bulk(kind);
        }
        self.move_selected_operation(ui);
    }

    /// Applies the right-click action chosen on an operation row.
    fn apply_row_action(&mut self, id: u64, index: usize, act: OpAct, anchor: egui::Response) {
        match act {
            OpAct::Rename => {
                self.op_rename_text = self
                    .engine
                    .doc
                    .operations
                    .get(index)
                    .map(|op| op.name.clone())
                    .unwrap_or_default();
                self.op_rename = Some((id, anchor));
                self.op_rename_open = true;
            }
            OpAct::Settings => {
                self.op_settings = Some((id, anchor));
                self.op_settings_open = true;
                self.op_settings_engine = Some(self.engine.instance_id());
            }
            OpAct::Kind(kind) => self.set_operation_kind(id, kind),
            OpAct::Up => self.run_command(Command::Document(DocumentCommand::OperationMove {
                from: index,
                to: index - 1,
            })),
            OpAct::Down => self.run_command(Command::Document(DocumentCommand::OperationMove {
                from: index,
                to: index + 1,
            })),
            OpAct::ClearMembers => {
                let members = self
                    .engine
                    .doc
                    .operations
                    .get(index)
                    .map(|op| op.members.clone())
                    .unwrap_or_default();
                if !members.is_empty() {
                    self.run_command(Command::Document(DocumentCommand::OperationRemoveMembers {
                        id,
                        ids: members,
                    }));
                }
            }
            OpAct::Delete => {
                self.run_command(Command::Document(DocumentCommand::OperationDelete { id }))
            }
        }
    }

    /// Applies the list events collected while the Operations list drew.
    fn apply_operation_events(
        &mut self,
        ui: &egui::Ui,
        events: Vec<CollectionEvent<OpKey, RowEvent>>,
    ) {
        for ev in events {
            match ev {
                CollectionEvent::Open(change) => {
                    if let OpKey::Op(id) = change.key
                        && self.operation_index(id).is_some()
                    {
                        if change.open {
                            self.open_ops.insert(id);
                        } else {
                            self.open_ops.remove(&id);
                        }
                    }
                }
                CollectionEvent::Activate(OpKey::Op(id)) => {
                    // Double-click highlights the operation's members without
                    // selecting them; a second double-click clears it. Never panics
                    // when a locked/empty operation has no members.
                    if let Some(op_id) = self.operation_index(id).map(|_| id) {
                        let target = Highlight::Operation(op_id);
                        self.operation_highlight = if self.operation_highlight == Some(target) {
                            None
                        } else {
                            Some(target)
                        };
                    }
                }
                CollectionEvent::Activate(OpKey::Member { op, shape }) => {
                    // Like an operation row, a member double-click only highlights
                    // its shape (dotted, non-operable); it never selects it.
                    let target = Highlight::Member { op, shape };
                    self.operation_highlight = if self.operation_highlight == Some(target) {
                        None
                    } else {
                        Some(target)
                    };
                }
                CollectionEvent::Dropped {
                    at, op, payload, ..
                } => {
                    let Some(OpKey::Op(target)) = at.key().copied() else {
                        continue;
                    };
                    if let Some(drag) = payload.get::<GeometryDrag>() {
                        self.add_geometry_to_operation(target, drag);
                    } else if let Some(drag) = payload.get::<OpsDrag>() {
                        match drag {
                            OpsDrag::Members(drag) => {
                                self.move_members_to_operation(ui, drag, op, target);
                            }
                            OpsDrag::Reorder(drag) => self.reorder_operation(drag.id, target),
                        }
                    }
                }
                CollectionEvent::Toggle(
                    EditEvent::Commit { after, .. } | EditEvent::Set { after, .. },
                ) => {
                    let OpKey::Op(op_id) = after.key else {
                        continue;
                    };
                    if let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == op_id) {
                        if after.column == EYE_COLUMN {
                            self.run_command(Command::Document(
                                DocumentCommand::OperationSetVisible {
                                    id: op.id,
                                    visible: after.on,
                                },
                            ));
                        } else if after.column == LINK_COLUMN {
                            let id = op.id;
                            let name = op.name.clone();
                            let candidate =
                                crate::operations::link_candidate(op, &self.prefs.profiles)
                                    .map(|profile| profile.name.clone());
                            if !after.on {
                                self.detached_ops.insert(id);
                                self.status = format!("unlinked operation {name}");
                            } else if let Some(index) =
                                self.prefs.profiles.iter().position(|profile| {
                                    profile.name == op.name
                                        || Some(&profile.name) == candidate.as_ref()
                                })
                            {
                                // Linking means applying the profile that runs this
                                // kind, asking first when the settings differ.
                                self.detached_ops.remove(&id);
                                self.request_profile_link_to(index, &[id]);
                            } else {
                                self.status = format!(
                                    "no profile runs {name}: create one from a definition first"
                                );
                            }
                        } else if after.column == LOCK_COLUMN {
                            self.run_command(Command::Document(
                                DocumentCommand::OperationSetLocked {
                                    id: op.id,
                                    locked: after.on,
                                },
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Drops dragged member rows onto an operation; shift or the copy key adds without removing.
    fn move_members_to_operation(
        &mut self,
        ui: &egui::Ui,
        drag: &MembersDrag,
        op: craft_behavior::DropOperation,
        target: u64,
    ) {
        // Shift (or the platform copy key) adds without removing from the source.
        let shift = craft_ui::runtime::pointer::mods(ui.ctx()).shift;
        let copy = matches!(op, craft_behavior::DropOperation::Copy) || shift;
        let members: Vec<(u64, u64)> = match drag.grabbed {
            Some(grabbed) if shift => vec![grabbed],
            _ => drag.members.clone(),
        };
        let mut by_source: std::collections::BTreeMap<u64, Vec<u64>> =
            std::collections::BTreeMap::new();
        for (from, shape) in members {
            if from != target {
                by_source.entry(from).or_default().push(shape);
            }
        }
        if by_source.is_empty() {
            return;
        }
        // One command for the whole drop, so a single Undo restores every source.
        let moves: Vec<(u64, Vec<u64>)> = by_source.into_iter().collect();
        self.run_command(Command::Document(
            DocumentCommand::OperationMoveMembersMany {
                to: target,
                moves,
                copy,
            },
        ));
    }

    /// Drops a dragged operation row onto another: move it to the target's position.
    fn reorder_operation(&mut self, from_id: u64, to_id: u64) {
        let Some(from) = self.operation_index(from_id) else {
            return;
        };
        let Some(to) = self.operation_index(to_id) else {
            return;
        };
        if from != to {
            self.run_command(Command::Document(DocumentCommand::OperationMove {
                from,
                to,
            }));
        }
    }

    /// Applies the swatch, settings, delete and rename clicks recorded during the draw pass.
    fn apply_operation_clicks(&mut self, hits: &OpHits) {
        if let Some((id, anchor)) = hits.swatch_click.take() {
            self.commit_colour_edit();
            self.color_popup_value = self
                .engine
                .doc
                .operations
                .iter()
                .find(|op| op.id == id)
                .map(|op| self.operation_colour(op))
                .unwrap_or(egui::Color32::WHITE);
            self.color_popup_dirty = false;
            self.color_popup_custom = false;
            self.color_popup_picked = None;
            self.color_popup_open = true;
            self.color_popup_engine = Some(self.engine.instance_id());
            self.color_popup = Some((id, anchor));
        }
        if let Some((id, anchor)) = hits.settings_click.take() {
            self.op_settings = Some((id, anchor));
            self.op_settings_open = true;
            self.op_settings_engine = Some(self.engine.instance_id());
        }
        if let Some(id) = hits.delete_click.take() {
            self.run_command(Command::Document(DocumentCommand::OperationDelete { id }));
        }
        if let Some((id, anchor)) = hits.rename_f2.take()
            && let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id)
        {
            self.op_rename_text = op.name.clone();
            self.op_rename = Some((op.id, anchor));
            self.op_rename_open = true;
        }
        if let Some((id, anchor)) = hits.rename_click.take()
            && let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == id)
        {
            self.op_rename_text = op.name.clone();
            self.op_rename = Some((id, anchor));
            self.op_rename_open = true;
        }
    }

    /// Whether an operation (not a member row) is the lead of the Operations selection,
    /// which is what Ctrl+[ and Ctrl+] reorder.
    pub(crate) fn operation_reorder_selected(&self) -> bool {
        matches!(self.op_selection.lead, Some(OpKey::Op(_)))
    }

    /// Ctrl+[ and Ctrl+] move the selected operation up or down the pass order. On
    /// platforms whose command key is Ctrl these are also Bring Forward and Send Backward;
    /// the selected operation wins, and the arrange shortcut leaves the keys unconsumed
    /// then (`arrange_owns_bracket_keys`).
    fn move_selected_operation(&mut self, ui: &egui::Ui) {
        if self.modal_open()
            || crate::framework::editing_text(ui.ctx())
            || craft_ui::runtime::overlay::any_open(
                ui.ctx(),
                craft_ui::runtime::overlay::OpenFilter::Modal,
            )
            || !craft_ui::runtime::overlay::open_popups(ui.ctx()).is_empty()
        {
            return;
        }
        if let Some(OpKey::Op(id)) = self.op_selection.lead {
            let up = crate::framework::take_shortcut(
                ui.ctx(),
                craft_keymap::Mods::CTRL,
                craft_keymap::Key::OpenBracket,
            );
            let down = crate::framework::take_shortcut(
                ui.ctx(),
                craft_keymap::Mods::CTRL,
                craft_keymap::Key::CloseBracket,
            );
            let Some(index) = self.operation_index(id) else {
                return;
            };
            let to = if up {
                index.checked_sub(1)
            } else if down {
                (index + 1 < self.engine.doc.operations.len()).then_some(index + 1)
            } else {
                None
            };
            if let Some(to) = to {
                self.run_command(Command::Document(DocumentCommand::OperationMove {
                    from: index,
                    to,
                }));
            }
        }
    }

    /// One info row and one visual per operation, plus a member row under each open one.
    fn operation_row_model(&self) -> (Vec<OpRowInfo>, Vec<(OpKey, RowVisual)>) {
        use stencilcraft_ui_egui::layers;

        let doc = &self.engine.doc;
        let op_count = doc.operations.len();
        let mut op_rows: Vec<OpRowInfo> = Vec::with_capacity(op_count);
        let mut visuals: Vec<(OpKey, RowVisual)> = Vec::with_capacity(op_count);
        for (index, op) in doc.operations.iter().enumerate() {
            let key = OpKey::Op(op.id);
            let open = self.open_ops.contains(&op.id);
            op_rows.push(OpRowInfo {
                key,
                depth: 0,
                has_children: !op.members.is_empty(),
                open,
                linked: crate::operations::operation_profile(
                    op,
                    &self.prefs.profiles,
                    &self.detached_ops,
                )
                .is_some(),
            });
            // Short enough for the dock: the kind shows in the icon (and here only when the
            // operation was renamed away from it); power and speed are under the settings gear.
            let mut parts = Vec::new();
            if let Some(n) = layers::pass_number(doc, index) {
                parts.push(format!("Pass {n}"));
            }
            // An explicit Fill or Raster choice is not visible in the icon, so the row says it.
            if op.settings.strategy.is_some()
                && op.kind.process() == Some(stencilcraft_doc::Process::Laser)
            {
                parts.push(format!(
                    "Laser ({})",
                    crate::operations::strategy_label(op.effective_strategy())
                ));
            }
            if !op.name.eq_ignore_ascii_case(op.kind_name()) {
                parts.push(crate::operations::emission_label(op.kind));
            }
            let shapes = op.members.len();
            parts.push(format!(
                "{shapes} {}",
                if shapes == 1 { "shape" } else { "shapes" }
            ));
            let profile =
                crate::operations::operation_profile(op, &self.prefs.profiles, &self.detached_ops);
            parts.push(format!("Profile {}", profile.unwrap_or("none")));
            let detail = parts.join(" · ");
            // The colour the canvas paints this operation's shapes in.
            let swatch = self.operation_colour(op);
            visuals.push((
                key,
                RowVisual {
                    label: op.name.clone(),
                    detail,
                    icon: Some(operation_icon(op)),
                    swatch: Some(swatch),
                    dimmed: !op.visible,
                },
            ));
            if open {
                for &shape in &op.members {
                    let member = OpKey::Member { op: op.id, shape };
                    // A placed image is named by its file, a shape by its id.
                    let (label, icon) = match self.engine.doc.get_image(shape) {
                        Some(image) => (image.name.clone(), IconId::new("image")),
                        None => (format!("#{shape}"), IconId::new("spline")),
                    };
                    op_rows.push(OpRowInfo {
                        key: member,
                        depth: 1,
                        has_children: false,
                        open: false,
                        linked: false,
                    });
                    visuals.push((
                        member,
                        RowVisual {
                            label: format!("{label} · {}", op.name),
                            detail: String::new(),
                            icon: Some(icon),
                            swatch: None,
                            dimmed: false,
                        },
                    ));
                }
            }
        }
        (op_rows, visuals)
    }

    /// The operations list: tree rows, drag and drop, then the right-click menu and F2.
    fn operations_list(
        &self,
        ui: &mut egui::Ui,
        list: &OpListCtx<'_>,
        events: &mut Vec<CollectionEvent<OpKey, RowEvent>>,
        selection: &mut Selection<OpKey>,
    ) {
        let onto_operation =
            |at: &craft_ui::contract::DropAt<OpKey>| matches!(at.key(), Some(OpKey::Op(_)));
        let out = List::new("Operations")
            .id(list.list_id)
            .tree(true)
            // A member row drags onto another operation; shape rows from
            // Geometry drop onto an operation to join it. An operation row
            // drags to reorder the pass.
            .drag_payload(
                |drag: &craft_ui::contract::ListDrag<OpKey>| match drag.grabbed {
                    OpKey::Member { .. } => {
                        let members: Vec<(u64, u64)> = drag
                            .keys
                            .iter()
                            .filter_map(|key| match key {
                                OpKey::Member { op, shape } => Some((*op, *shape)),
                                OpKey::Op(_) => None,
                            })
                            .collect();
                        let grabbed = match drag.grabbed {
                            OpKey::Member { op, shape } => Some((op, shape)),
                            OpKey::Op(_) => None,
                        };
                        Some(OpsDrag::Members(MembersDrag { members, grabbed }))
                    }
                    OpKey::Op(id) => Some(OpsDrag::Reorder(OpReorderDrag { id })),
                },
            )
            .takes_drop(craft_ui::contract::DropKind::new::<GeometryDrag>(
                craft_ui::contract::DropPlace::Onto,
                move |_, at| onto_operation(at),
            ))
            .takes_drop(craft_ui::contract::DropKind::new::<OpsDrag>(
                craft_ui::contract::DropPlace::Onto,
                move |_, at| onto_operation(at),
            ))
            .natural_height(true)
            .header(false)
            .selection(Bind::bound(&mut *selection))
            .columns(vec![
                ColumnSpec::toggle(EYE_COLUMN, "Visibility", ToggleColumn::default()),
                ColumnSpec::toggle(LINK_COLUMN, "Link", ToggleColumn::default()),
                ColumnSpec::toggle(LOCK_COLUMN, "Lock", ToggleColumn::default()),
                ColumnSpec::new(NAME_COLUMN, "Name", craft_behavior::ColumnWidth::fill(1.0)),
            ])
            .show_items(ui, list.source, &mut |key, icx| {
                let visual = list
                    .visuals
                    .iter()
                    .find(|(k, _)| *k == *key)
                    .map(|(_, v)| v);
                let row = ListRow::new(visual.map(|v| v.label.clone()).unwrap_or_default())
                    .cells(icx.cells())
                    .depth(usize::from(matches!(*key, OpKey::Member { .. })));
                self.operation_row(key, visual, row, list.hits)
            });
        events.extend(out.events);
        // Right-click row menu keeps the old action set.
        let menu_key = out.menu.as_ref().map(|request| request.key);
        if let Some(OpKey::Op(id)) = menu_key
            && let Some(index) = self.operation_index(id)
        {
            self.operation_context_menu(ui, index, &out.response, list.hits);
        }
        // F2 renames the selected operation, as the Rename menu item does.
        let f2 = !self.modal_open()
            && !crate::framework::editing_text(ui.ctx())
            && !craft_ui::runtime::overlay::any_open(
                ui.ctx(),
                craft_ui::runtime::overlay::OpenFilter::Modal,
            )
            && craft_ui::runtime::overlay::open_popups(ui.ctx()).is_empty()
            && crate::framework::take_shortcut(
                ui.ctx(),
                craft_keymap::Mods::NONE,
                craft_keymap::Key::F2,
            );
        if f2 && let Some(OpKey::Op(id)) = selection.items.first().copied() {
            *list.hits.rename_f2.borrow_mut() = Some((id, out.response.clone()));
        }
    }

    /// The right-click menu of an operation row; the chosen action is recorded in `hits`.
    fn operation_context_menu(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        response: &egui::Response,
        hits: &OpHits,
    ) {
        let doc = &self.engine.doc;
        if let Some(op) = doc.operations.get(index) {
            let id = op.id;
            let name = op.name.clone();
            let count = doc.operations.len();
            let mut entries: Vec<(String, OpAct)> = Vec::new();
            entries.push((format!("Rename {name}"), OpAct::Rename));
            entries.push((format!("Settings {name}"), OpAct::Settings));
            for preset in crate::operations::OperationPreset::ALL {
                entries.push((
                    format!("Set kind {} for {name}", preset.label()),
                    OpAct::Kind(preset.kind()),
                ));
            }
            if index > 0 {
                entries.push((format!("Move up {name}"), OpAct::Up));
            }
            if index + 1 < count {
                entries.push((format!("Move down {name}"), OpAct::Down));
            }
            if !op.members.is_empty() {
                entries.push((
                    format!("Remove all members from {name}"),
                    OpAct::ClearMembers,
                ));
            }
            entries.push((format!("Delete {name}"), OpAct::Delete));
            let mut chosen = None;
            Menu::context(format!("Operation actions for {name}"), response).show(ui, |ui, _| {
                for (label, act) in &entries {
                    if MenuItem::new(label.clone()).show(ui).ran {
                        chosen = Some(*act);
                    }
                }
            });
            if let Some(act) = chosen {
                *hits.row_action.borrow_mut() = Some((id, index, act, response.clone()));
            }
        }
    }

    /// Eye, link, lock state and link toggle name of a row; members carry no toggles.
    fn operation_toggle_state(&self, key: &OpKey) -> (bool, bool, bool, String) {
        let doc = &self.engine.doc;
        match *key {
            OpKey::Op(id) => doc
                .operations
                .iter()
                .find(|op| op.id == id)
                .map(|op| {
                    let profile = crate::operations::operation_profile(
                        op,
                        &self.prefs.profiles,
                        &self.detached_ops,
                    );
                    (
                        op.visible,
                        profile.is_some(),
                        op.locked,
                        match profile {
                            Some(name) => {
                                format!("Unlink Profile {name}")
                            }
                            // Name the profile the glyph would link: the one that
                            // runs this operation's kind and strategy.
                            None => format!(
                                "Link Profile {}",
                                crate::operations::link_candidate(op, &self.prefs.profiles)
                                    .map_or("no matching profile", |profile| {
                                        profile.name.as_str()
                                    })
                            ),
                        },
                    )
                })
                .unwrap_or_default(),
            OpKey::Member { .. } => (false, false, false, String::new()),
        }
    }

    /// The toggles, group state, detail, icon and trailing buttons of an operations row.
    fn operation_row<'a>(
        &self,
        key: &OpKey,
        visual: Option<&RowVisual>,
        mut row: ListRow<'a>,
        hits: &'a OpHits,
    ) -> ListRow<'a> {
        let doc = &self.engine.doc;
        let (eye, linked, locked, link_name) = self.operation_toggle_state(key);
        // Only operations carry the enable (eye), link and lock toggles;
        // a member row is the shape and its remove button.
        if matches!(*key, OpKey::Op(_)) {
            row = row
                .toggle(ToggleCell::eye(EYE_COLUMN, eye))
                .toggle(
                    ToggleCell::new(
                        LINK_COLUMN,
                        ToggleFace::icons(IconId::new("link"), IconId::new("unlink")),
                        ToggleState::of(linked),
                        link_name,
                    )
                    .always_visible(),
                )
                .toggle(ToggleCell::lock(LOCK_COLUMN, locked));
        }
        if let OpKey::Op(id) = *key
            && let Some(op) = doc.operations.iter().find(|op| op.id == id)
        {
            // Grouped even with no members: the row keeps its actions (delete included) and
            // the disclosure arrow, so an emptied operation is never stuck in the list.
            row = row.group(self.open_ops.contains(&op.id));
        }
        if let Some(v) = visual {
            if !v.detail.is_empty() {
                row = row.detail(v.detail.clone());
            }
            if let Some(icon) = &v.icon {
                row = row.icon(IconSpec::svg(icon.clone()));
            }
            row = self.operation_row_actions(row, key, v, hits);
            if v.dimmed {
                row = row.ink(RowInk::Dimmed);
            }
        }
        row
    }

    /// The colour swatch, the settings, delete and rename buttons of an operation row, or
    /// the remove button of a member row.
    fn operation_row_actions<'a>(
        &self,
        mut row: ListRow<'a>,
        key: &OpKey,
        v: &RowVisual,
        hits: &'a OpHits,
    ) -> ListRow<'a> {
        let doc = &self.engine.doc;
        // Colour swatch: opens the colour picker for this operation.
        if let (Some(col), OpKey::Op(op_id)) = (v.swatch, *key)
            && let Some(op) = doc.operations.iter().find(|op| op.id == op_id)
        {
            let hit = &hits.swatch_click;
            let name = op.name.clone();
            let id = op.id;
            row = row.trailing_field(
                Swatch::new(format!("Colour {name}"), Srgba::from(col)),
                move |out| {
                    if out.clicked {
                        *hit.borrow_mut() = Some((id, out.response));
                    }
                },
            );
        }
        // Settings gear, delete and the actions menu, as in
        // the former UI.
        if let OpKey::Op(op_id) = *key
            && let Some(op) = doc.operations.iter().find(|op| op.id == op_id)
        {
            let id = op.id;
            let settings_hit = &hits.settings_click;
            let delete_hit = &hits.delete_click;
            let label = v.label.clone();
            row = row.trailing_field(
                IconButton::new(IconId::new("settings"))
                    .label(format!("Operation settings {label}"))
                    .size(ControlSize::Sm),
                move |out| {
                    if out.clicked() {
                        *settings_hit.borrow_mut() = Some((id, out.response));
                    }
                },
            );
            row = row.trailing_field(
                IconButton::new(IconId::new("trash"))
                    .label(format!("Delete operation {label}"))
                    .size(ControlSize::Sm),
                move |out| {
                    if out.clicked() {
                        *delete_hit.borrow_mut() = Some(id);
                    }
                },
            );
            let rename_hit = &hits.rename_click;
            row = row.trailing_field(
                IconButton::new(IconId::new("pencil"))
                    .label(format!("Rename {label}"))
                    .size(ControlSize::Sm),
                move |out| {
                    if out.clicked() {
                        *rename_hit.borrow_mut() = Some((id, out.response));
                    }
                },
            );
        }
        // A member row removes its shape from the operation.
        if let OpKey::Member { op, shape } = *key {
            let hit = &hits.member_remove;
            let name = doc
                .operations
                .iter()
                .find(|entry| entry.id == op)
                .map(|entry| entry.name.clone())
                .unwrap_or_default();
            row = row.trailing_field(
                IconButton::new(IconId::new("trash"))
                    .label(format!("Remove #{shape} from {name}"))
                    .size(ControlSize::Sm),
                move |out| {
                    if out.clicked() {
                        *hit.borrow_mut() = Some((op, shape));
                    }
                },
            );
        }
        row
    }
}

/// A right-click row action, deferred until the panel closures return.
#[derive(Clone, Copy)]
enum OpAct {
    Rename,
    Settings,
    ClearMembers,
    Kind(stencilcraft_doc::OperationKind),
    Up,
    Down,
    Delete,
}

/// Click targets recorded while the Operations panel draws, applied afterwards.
#[derive(Default)]
struct OpHits {
    swatch_click: std::cell::RefCell<Option<(u64, egui::Response)>>,
    rename_f2: std::cell::RefCell<Option<(u64, egui::Response)>>,
    rename_click: std::cell::RefCell<Option<(u64, egui::Response)>>,
    settings_click: std::cell::RefCell<Option<(u64, egui::Response)>>,
    delete_click: std::cell::RefCell<Option<u64>>,
    row_action: std::cell::RefCell<Option<(u64, usize, OpAct, egui::Response)>>,
    member_remove: std::cell::RefCell<Option<(u64, u64)>>,
}

/// What the Operations panel collects while it draws and dispatches afterwards.
struct OpPass {
    events: Vec<CollectionEvent<OpKey, RowEvent>>,
    bulk: Option<BulkKind>,
    add_to_current: bool,
    selection: Selection<OpKey>,
}

/// The read-only inputs of the operations list.
struct OpListCtx<'a> {
    list_id: egui::Id,
    source: &'a OpSource<'a>,
    visuals: &'a [(OpKey, RowVisual)],
    hits: &'a OpHits,
}

/// The footer buttons: new operation from the selection, the variants menu, add to current.
fn new_operation_footer(ui: &mut egui::Ui, bulk: &mut Option<BulkKind>, add_to_current: &mut bool) {
    Row::new().show(ui, |ui, _| {
        // A new operation over the selection; the chevron lists the variants.
        if IconButton::new(IconId::new("new_layer"))
            .label("New operation from all selected")
            .size(ControlSize::Sm)
            .show(ui)
            .clicked()
        {
            *bulk = Some(BulkKind::AllSelected);
        }
        let more = IconButton::new(IconId::new("chevron_down"))
            .label("More new operation actions")
            .size(ControlSize::Sm)
            .show(ui)
            .response;
        let entries = [
            Entry::new("each", "New operation: each selected"),
            Entry::new("all", "New operation: all selected"),
            Entry::new("current", "All selected to current operation"),
        ];
        if let Some(kind) = Menu::new("More new operation actions")
            .opened_by(&more, Trigger::Press)
            .pick(ui, &entries)
            .picked
        {
            match kind {
                "each" => *bulk = Some(BulkKind::EachSelected),
                "all" => *bulk = Some(BulkKind::AllSelected),
                "current" => *add_to_current = true,
                _ => {}
            }
        }
        // Attach the selection to the operation already chosen.
        if IconButton::new(IconId::new("link_layers"))
            .label("Add selected to current operation")
            .size(ControlSize::Sm)
            .tooltip("Add the selected shapes to the current operation")
            .show(ui)
            .clicked()
        {
            *add_to_current = true;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles_panel::tests::with_pending_profile_edit;

    #[test]
    fn opening_an_operation_swatch_commits_the_open_profile_colour_first() {
        with_pending_profile_edit(|app, anchor| {
            app.run_command(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            });
            let hits = OpHits::default();
            let id = app.engine.doc.operations.last().map_or(0, |op| op.id);
            *hits.swatch_click.borrow_mut() = Some((id, anchor));

            app.apply_operation_clicks(&hits);

            assert_eq!(app.prefs.profiles[0].color, "#ff0000");
            assert!(app.profile_color_popup.is_none());
            assert!(matches!(app.color_popup, Some((open, _)) if open == id));
        });
    }

    #[test]
    fn a_colour_draft_is_discarded_when_its_document_is_replaced() {
        let mut app = app_with_operations();
        let id = app.engine.doc.operations[0].id;
        // A draft opened against this engine.
        app.color_popup_engine = Some(app.engine.instance_id());
        app.color_popup_value = egui::Color32::RED;
        app.color_popup_dirty = true;

        // A replacement document reuses the same operation id.
        let replacement = app_with_operations();
        assert_eq!(
            replacement.engine.doc.operations[0].id, id,
            "the replacement reuses the operation id"
        );
        let before = replacement.engine.doc.operations[0].color.clone();
        app.engine = replacement.engine;

        app.commit_operation_colour(id);

        assert_eq!(
            app.engine.doc.operations[0].color, before,
            "the draft is not committed onto the replacement document"
        );
        assert!(!app.color_popup_dirty, "the draft is discarded");
        assert!(app.color_popup_engine.is_none());
    }

    fn app_with_operations() -> StencilApp {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        });
        app.run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "Score".to_string(),
            kind: stencilcraft_doc::OperationKind::Score,
            settings: Default::default(),
            color: None,
            icon: None,
            members: vec![1],
        }));
        app
    }

    fn select_operation(app: &mut StencilApp, index: usize) -> u64 {
        let id = app.engine.doc.operations[index].id;
        app.op_selection = crate::ui_e2e::one_selection(OpKey::Op(id));
        id
    }

    #[test]
    fn a_selected_operation_stays_selected_when_the_row_menu_moves_it() {
        let mut app = app_with_operations();
        assert!(app.engine.doc.operations.len() >= 2);
        let first = select_operation(&mut app, 0);
        let second = app.engine.doc.operations[1].id;

        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let anchor = craft_ui::display::Text::new("row").show(ui);
            app.apply_row_action(first, 0, OpAct::Down, anchor);
        });
        output.textures_delta.clear();

        assert_eq!(app.engine.doc.operations[1].id, first);
        assert_eq!(app.engine.doc.operations[0].id, second);
        assert_eq!(app.current_operation_id(), Some(first));
        assert_eq!(app.selected_operation_ids(), vec![first]);
    }

    #[test]
    fn dropping_an_operation_row_reorders_the_pass_order() {
        let mut app = app_with_operations();
        let first = app.engine.doc.operations[0].id;
        let second = app.engine.doc.operations[1].id;
        assert_ne!(first, second);

        app.reorder_operation(second, first);

        assert_eq!(
            app.engine.doc.operations[0].id, second,
            "the dropped operation moved above the target"
        );
        assert_eq!(app.engine.doc.operations[1].id, first);
    }

    #[test]
    fn an_operation_emptied_of_members_can_still_be_deleted() {
        let mut app = app_with_operations();
        let id = app.engine.doc.operations[0].id;
        let members = app.engine.doc.operations[0].members.clone();

        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let anchor = craft_ui::display::Text::new("row").show(ui);
            app.apply_row_action(id, 0, OpAct::ClearMembers, anchor);
        });
        output.textures_delta.clear();
        assert!(
            app.engine.doc.operations[0].members.is_empty(),
            "the row menu empties the operation"
        );
        let _ = members;

        // A childless operation still groups its row (the disclosure arrow's anchor), so its
        // actions, delete among them, stay reachable.
        let doc = &app.engine.doc;
        let op = &doc.operations[0];
        assert_eq!(op.id, id);
        output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let anchor = craft_ui::display::Text::new("row").show(ui);
            app.apply_row_action(id, 0, OpAct::Delete, anchor);
        });
        output.textures_delta.clear();

        assert!(
            app.engine.doc.operations.iter().all(|op| op.id != id),
            "a childless operation is deleted"
        );
    }

    #[test]
    fn selected_operation_rows_are_dropped_when_their_operation_disappears() {
        let mut app = app_with_operations();
        let id = select_operation(&mut app, 0);

        app.run_command(Command::Document(DocumentCommand::OperationDelete { id }));

        assert!(app.op_selection.items.is_empty());
        assert_eq!(app.op_selection.lead, None);
        assert_eq!(app.current_operation_id(), None);
    }
}
