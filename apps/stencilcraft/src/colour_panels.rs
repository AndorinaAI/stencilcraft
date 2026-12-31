//! Silhouette Studio's Fill Color, Line Style and Select by Color panels. Colours are stored
//! on each shape (`production.fill_color` / `line_color`, `#rrggbb`) and drawn on the canvas;
//! they label the design (cut by colour, print) without changing what is cut.

use craft_theme::{ControlSize, Srgba, TypeRole};
use craft_ui::choice::{Checkbox, Swatch};
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::Text;
use craft_ui::layout_components::Row;
use craft_ui::runtime::env::{LengthUnits, UnitKind};
use craft_ui::sections::Panel;
use craft_ui::text::{NumberField, TextField};
use eframe::egui;
use stencilcraft_doc::CutStyle;
use stencilcraft_engine::{Command, ProductionCommand, ProductionField};

use crate::StencilApp;
use crate::panels::{button, hint};

/// The swatch palette, as in Silhouette's colour panels.
pub const PALETTE: &[&str] = &[
    "#000000", "#4d4d4d", "#808080", "#b3b3b3", "#ffffff", "#e6194b", "#ff0000", "#f58231",
    "#ffa500", "#ffe119", "#ffff00", "#bfef45", "#3cb44b", "#00a000", "#42d4f4", "#00ffff",
    "#4363d8", "#0000ff", "#911eb4", "#800080", "#f032e6", "#ff69b4", "#9a6324", "#800000",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColourTarget {
    Fill,
    Line,
}

/// Active custom `ColorPicker` draft for Fill Color or Line Style, bound to the engine and
/// selection it opened on so edits preview live and discard cleanly on Cancel, Escape, or
/// selection change. Retains the full `PickedColor` so floating-point model values (such as
/// HSB hue at 0% saturation) survive across frames without 8-bit quantization loss.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CustomColourDraft {
    pub(crate) target: ColourTarget,
    pub(crate) engine_id: u64,
    pub(crate) selection: Vec<u64>,
    pub(crate) colour: egui::Color32,
    pub(crate) picked: craft_color_ui::ui::PickedColor,
    pub(crate) dirty: bool,
}

impl ColourTarget {
    pub(crate) const fn slot(self) -> usize {
        match self {
            Self::Fill => 0,
            Self::Line => 1,
        }
    }
    fn field(self) -> ProductionField {
        match self {
            Self::Fill => ProductionField::FillColor,
            Self::Line => ProductionField::LineColor,
        }
    }
}

/// `#rrggbb` lower-cased if well formed.
pub fn normalise_hex(text: &str) -> Option<String> {
    let text = text.trim();
    let text = text.strip_prefix('#').unwrap_or(text);
    (text.len() == 6 && text.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", text.to_ascii_lowercase()))
}

impl StencilApp {
    /// Set (or clear with `None`) the fill or line colour of the selection: one undo step.
    pub fn set_selection_colour(&mut self, target: ColourTarget, colour: Option<String>) {
        if self.selected_shapes.is_empty() {
            self.status = "select shapes first".to_string();
            return;
        }
        let ids = self.selected_shapes.clone();
        let command = match colour {
            Some(hex) => ProductionCommand::SetProduction {
                ids,
                operation: None,
                line_color: (target == ColourTarget::Line).then(|| hex.clone()),
                fill_color: (target == ColourTarget::Fill).then_some(hex),
                material: None,
                send: None,
                clear: Vec::new(),
            },
            None => ProductionCommand::SetProduction {
                ids,
                operation: None,
                line_color: None,
                fill_color: None,
                material: None,
                send: None,
                clear: vec![target.field()],
            },
        };
        self.run_command(Command::Production(command));
    }

    /// The colour shared by all selected shapes for `target`, or `None` when empty or mixed.
    fn selection_uniform_colour(&self, target: ColourTarget) -> Option<String> {
        let mut colours = self
            .selected_shapes
            .iter()
            .filter_map(|id| self.engine.doc.get_shape(*id))
            .map(|shape| match target {
                ColourTarget::Fill => shape.production.fill_color.as_deref(),
                ColourTarget::Line => shape.production.line_color.as_deref(),
            });
        let first = colours.next()??;
        colours
            .all(|colour| colour == Some(first))
            .then(|| first.to_string())
    }

    fn sync_hex_draft(&mut self, target: ColourTarget, current: &Option<String>) {
        let key = (
            self.engine.instance_id(),
            self.selected_shapes.clone(),
            current.clone(),
        );
        let (draft, synced) = match target {
            ColourTarget::Fill => (&mut self.fill_hex_draft, &mut self.fill_hex_synced),
            ColourTarget::Line => (&mut self.line_hex_draft, &mut self.line_hex_synced),
        };
        if *synced != key {
            *draft = current.clone().unwrap_or_default();
            *synced = key;
        }
    }

    fn stroke_width_control(&mut self, ui: &mut egui::Ui) {
        let mut widths = self
            .selected_shapes
            .iter()
            .filter_map(|id| self.engine.doc.get_shape(*id))
            .map(|shape| shape.production.stroke_width_mm);
        let first = widths.next().flatten();
        let mixed = widths.any(|width| width != first);
        let unit = stencilcraft_ui_egui::length_unit();
        let units = LengthUnits::new(UnitKind::Millimetres, unit.kind(), 96.0);
        let label = crate::i18n::t("Stroke width");
        let _ = Text::new(label.clone()).role(TypeRole::Label).show(ui);
        let edit = NumberField::length(label, Bind::given(first.filter(|_| !mixed)), units)
            .id_salt(("artwork-stroke-width", &self.selected_shapes))
            .mixed_word(mixed)
            .automatic(!mixed)
            .range(0.0..=stencilcraft_doc::canvas::MAX_STROKE_MM)
            .max_decimals(unit.decimals().saturating_add(1))
            .enabled(!self.selected_shapes.is_empty())
            .show(ui);
        let reset = button(
            ui,
            &crate::i18n::t("Use default hairline"),
            mixed || first.is_some(),
        );
        let change = if reset {
            Some(None)
        } else {
            edit.events.committed().copied()
        };
        if let Some(width_mm) = change {
            self.run_command(Command::Production(ProductionCommand::SetStrokeWidth {
                ids: self.selected_shapes.clone(),
                width_mm,
            }));
        }
    }

    /// Active custom colour draft only when it still matches the current engine and a
    /// non-empty selection.
    pub(crate) fn active_custom_colour_draft(&self) -> Option<&CustomColourDraft> {
        self.custom_colour_draft.as_ref().filter(|draft| {
            draft.engine_id == self.engine.instance_id()
                && !self.selected_shapes.is_empty()
                && draft.selection == self.selected_shapes
        })
    }

    /// Discard any custom colour draft whose panel was not drawn during the latest dock pass.
    pub(crate) fn settle_hidden_custom_colour_draft(&mut self, ctx: &egui::Context) {
        if let Some(draft) = &self.custom_colour_draft
            && !self.custom_colour_panel_drawn[draft.target.slot()]
        {
            self.custom_colour_draft = None;
            craft_ui::runtime::frame::request_repaint(ctx);
        }
    }

    fn colour_panel(&mut self, ui: &mut egui::Ui, target: ColourTarget) {
        use stencilcraft_ui_egui::LineColourMode;
        self.custom_colour_panel_drawn[target.slot()] = true;
        if self.custom_colour_draft.is_some() && self.active_custom_colour_draft().is_none() {
            self.custom_colour_draft = None;
        }
        let any = !self.selected_shapes.is_empty();
        let current = self.selection_uniform_colour(target);
        self.sync_hex_draft(target, &current);
        let mut picked: Option<Option<String>> = None;
        let mut hex = match target {
            ColourTarget::Fill => self.fill_hex_draft.clone(),
            ColourTarget::Line => self.line_hex_draft.clone(),
        };
        let custom_open_before = self
            .custom_colour_draft
            .as_ref()
            .is_some_and(|d| d.target == target);
        let mut custom_open = custom_open_before;
        let mut custom_colour = self
            .custom_colour_draft
            .as_ref()
            .filter(|d| d.target == target)
            .map_or(egui::Color32::BLACK, |d| d.colour);
        let mut custom_picked = self
            .custom_colour_draft
            .as_ref()
            .filter(|d| d.target == target)
            .map(|d| d.picked)
            .unwrap_or_else(|| craft_color_ui::ui::PickedColor::rgb(Srgba::from(custom_colour)));
        let mut custom_dirty = self
            .custom_colour_draft
            .as_ref()
            .filter(|d| d.target == target)
            .is_some_and(|d| d.dirty);
        let mut custom_cancel = false;
        let mut custom_close = false;
        let mut custom_popover_escaped = false;
        let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let mut mode = self.prefs.line_colour_mode;
        let mut open_op_colour: Option<(u64, egui::Response)> = None;
        let selected_ops: Vec<(u64, String)> = if target == ColourTarget::Line && any {
            let mut ops: Vec<(u64, String)> = Vec::new();
            for id in &self.selected_shapes {
                if let Some(op) = self.engine.doc.operation_of_shape(*id)
                    && !ops.iter().any(|(existing, _)| *existing == op.id)
                {
                    ops.push((op.id, op.name.clone()));
                }
            }
            ops
        } else {
            Vec::new()
        };
        let (closed_count, open_count) = if target == ColourTarget::Fill && any {
            let mut closed = 0usize;
            let mut open = 0usize;
            for id in &self.selected_shapes {
                if let Some(shape) = self.engine.doc.get_shape(*id) {
                    for (index, pl) in stencilcraft_geom::path_to_polylines(
                        &shape.path,
                        stencilcraft_geom::DEFAULT_FLATTEN_STEPS,
                    )
                    .into_iter()
                    .enumerate()
                    {
                        if pl.points.is_empty() || shape.production.hidden_contours.contains(&index)
                        {
                            continue;
                        }
                        if pl.closed {
                            closed += 1;
                        } else {
                            open += 1;
                        }
                    }
                }
            }
            (closed, open)
        } else {
            (0, 0)
        };
        let mut outline_view = self.prefs.outline_view;
        let kerf_preview = self.kerf_preview;
        let (id, clear_label) = match target {
            ColourTarget::Fill => ("fill", "No Fill"),
            ColourTarget::Line => ("line", "Default Line"),
        };
        let title = match target {
            ColourTarget::Fill => "Fill Color",
            ColourTarget::Line => "Line Style",
        };
        let _ = Panel::new(title)
            .id_salt(format!("stencilcraft-{id}-colour-panel"))
            .show(ui, |ui, _| {
                if target == ColourTarget::Line {
                    let entries = [
                        Entry::new(LineColourMode::ByOperation, crate::i18n::t("By Operation")),
                        Entry::new(LineColourMode::ByLineStyle, crate::i18n::t("By Line Style")),
                    ];
                    let _ = Text::new(crate::i18n::t("Canvas lines"))
                        .role(TypeRole::Label)
                        .show(ui);
                    let _ = craft_ui::choice::Segmented::new(
                        crate::i18n::t("Canvas lines"),
                        Bind::bound(&mut mode),
                        &entries,
                    )
                    .id_salt("line-colour-mode")
                    .show(ui);
                    if mode == LineColourMode::ByOperation && !selected_ops.is_empty() {
                        if let Some((op_id, op_name)) = selected_ops.first()
                            && selected_ops.len() == 1
                        {
                            hint(
                                ui,
                                &format!(
                                    "Canvas lines show Operation ({op_name}) colour. Switch to By Line Style to preview line colours."
                                ),
                            );
                            let edit_btn = craft_ui::buttons::Button::new(format!(
                                "Edit {op_name} colour"
                            ))
                            .size(ControlSize::Sm)
                            .show(ui);
                            if edit_btn.clicked() {
                                open_op_colour = Some((*op_id, edit_btn.response));
                            }
                        } else {
                            hint(
                                ui,
                                "Canvas lines show Operation colours. Switch to By Line Style to preview line colours.",
                            );
                        }
                    }
                }
                if target == ColourTarget::Fill {
                    let _ = Checkbox::new(Bind::bound(&mut outline_view))
                        .label(crate::i18n::t("Outline view"))
                        .id_salt("fill-outline-view")
                        .show(ui);
                    if outline_view {
                        hint(ui, "Fills are hidden while Outline View is on.");
                    } else if kerf_preview {
                        hint(ui, "Fills are hidden while Preview Kerf is on.");
                    }
                    if any {
                        if open_count > 0 && closed_count == 0 {
                            hint(
                                ui,
                                "Selected paths are open and cannot be filled until closed (use Close Path or Point Editing > Repair).",
                            );
                        } else if open_count > 0 {
                            hint(
                                ui,
                                "Open paths in the selection will not show fill until closed.",
                            );
                        }
                    }
                }
                Row::new().wrap(true).show(ui, |ui, _| {
                    for (i, colour) in PALETTE.iter().enumerate() {
                        let Some(c) = stencilcraft_ui_egui::parse_hex_colour(colour) else {
                            continue;
                        };
                        let clicked = Swatch::new(*colour, Srgba::from(c))
                            .id_salt(format!("{id}-swatch-{i}"))
                            .size(ControlSize::Sm)
                            .selected(current.as_deref() == Some(*colour))
                            .enabled(any)
                            .show(ui)
                            .clicked;
                        if clicked {
                            picked = Some(Some((*colour).to_string()));
                        }
                    }
                });
                // The field writes `hex` as it is typed; a committed value applies the colour.
                let edit = TextField::new("Colour (#rrggbb)", Bind::bound(&mut hex))
                    .id_salt(format!("{id}-hex"))
                    .limit(9)
                    .enabled(any)
                    .show(ui);
                if let Some(value) = edit.events.committed()
                    && let Some(h) = normalise_hex(value)
                {
                    picked = Some(Some(h));
                }
                let mut custom_btn = None;
                Row::new().show(ui, |ui, _| {
                    if button(ui, clear_label, any) {
                        picked = Some(None);
                    }
                    let btn = craft_ui::buttons::Button::new(crate::i18n::t("Custom colour..."))
                        .size(ControlSize::Sm)
                        .enabled(any)
                        .show(ui);
                    if btn.clicked() {
                        if custom_open {
                            custom_close = true;
                        } else {
                            custom_colour = current
                                .as_deref()
                                .and_then(stencilcraft_ui_egui::parse_hex_colour)
                                .unwrap_or(egui::Color32::BLACK);
                            custom_picked =
                                craft_color_ui::ui::PickedColor::rgb(Srgba::from(custom_colour));
                            custom_dirty = false;
                            custom_open = true;
                        }
                    }
                    custom_btn = Some(btn.response);
                });
                if let Some(anchor) = custom_btn {
                    let shown = craft_ui::popover::Popover::new(
                        format!("Custom {title}"),
                        Bind::bound(&mut custom_open),
                    )
                    .id_salt(format!("stencilcraft-{id}-custom-colour-popover"))
                    .opened_by(&anchor)
                    .show(ui, |ui, _| {
                        let output = craft_color_ui::ui::ColorPicker::new(
                            format!("Custom {title}"),
                            Bind::bound(&mut custom_picked),
                        )
                        .layout(craft_color_ui::ui::ColorPickerLayout::Compact)
                        .models(craft_theme::builtin_models())
                        .hex_unfocused(true)
                        .show(ui);
                        if !output.events.is_empty() {
                            let next = egui::Color32::from(custom_picked.color);
                            if next != custom_colour {
                                custom_colour = next;
                                custom_dirty = true;
                            }
                        }
                        Row::new().show(ui, |ui, _| {
                            if button(ui, "Cancel", true) {
                                custom_cancel = true;
                            }
                            if button(ui, "Close", true) {
                                custom_close = true;
                            }
                        });
                    });
                    if shown.output.closed == Some(craft_ui::runtime::overlay::CloseReason::Escape) {
                        custom_popover_escaped = true;
                    }
                }
                if target == ColourTarget::Line {
                    self.stroke_width_control(ui);
                    Row::new().show(ui, |ui, _| {
                        if button(ui, "Cut", any) {
                            self.pending_style = Some(CutStyle::Cut);
                        }
                        if button(ui, "Engrave / Score", any) {
                            self.pending_style = Some(CutStyle::Engrave);
                        }
                    });
                    // Silhouette's perforated line style: the lines become dashes that cut.
                    let (mut cut, mut gap) = self.perforate;
                    Row::new().show(ui, |ui, _| {
                        let _ = Text::new("Perforate: cut").role(TypeRole::Label).show(ui);
                        crate::panels::length_drag(
                            ui,
                            "perforate-cut",
                            "Perforate cut",
                            &mut cut,
                            0.2..=100.0,
                        );
                        let _ = Text::new("gap").role(TypeRole::Label).show(ui);
                        crate::panels::length_drag(
                            ui,
                            "perforate-gap",
                            "Perforate gap",
                            &mut gap,
                            0.2..=100.0,
                        );
                    });
                    self.perforate = (cut, gap);
                    if button(ui, "Perforate Lines", any) {
                        self.pending_perforate = true;
                    }
                }
                hint(
                    ui,
                    if !any {
                        "Select shapes to colour."
                    } else if target == ColourTarget::Line {
                        "Line colours are used in By Line Style view, Print & Cut, SVG export, and Send by Line Color."
                    } else {
                        "Fill colours apply to closed shapes and are used in Print & Cut, SVG export, and Send by Fill Color."
                    },
                );
            });
        match target {
            ColourTarget::Fill => self.fill_hex_draft = hex,
            ColourTarget::Line => self.line_hex_draft = hex,
        }
        if picked.is_some() {
            self.custom_colour_draft = None;
        } else if custom_open_before || custom_open {
            if custom_cancel || custom_popover_escaped || (custom_open_before && escaped) {
                self.custom_colour_draft = None;
            } else if custom_close || !custom_open {
                if custom_dirty {
                    picked = Some(Some(stencilcraft_doc::canvas::format_hex_color([
                        custom_colour.r(),
                        custom_colour.g(),
                        custom_colour.b(),
                    ])));
                }
                self.custom_colour_draft = None;
            } else {
                self.custom_colour_draft = Some(CustomColourDraft {
                    target,
                    engine_id: self.engine.instance_id(),
                    selection: self.selected_shapes.clone(),
                    colour: custom_colour,
                    picked: custom_picked,
                    dirty: custom_dirty,
                });
            }
        }
        if mode != self.prefs.line_colour_mode {
            self.prefs.line_colour_mode = mode;
            self.save_prefs();
        }
        if outline_view != self.prefs.outline_view {
            self.prefs.outline_view = outline_view;
            self.save_prefs();
        }
        if let Some((op_id, anchor)) = open_op_colour {
            self.commit_colour_edit();
            self.color_popup_value = self
                .engine
                .doc
                .operations
                .iter()
                .find(|op| op.id == op_id)
                .map(|op| self.operation_colour(op))
                .unwrap_or(egui::Color32::WHITE);
            self.color_popup_dirty = false;
            self.color_popup_custom = false;
            self.color_popup_picked = None;
            self.color_popup_open = true;
            self.color_popup_engine = Some(self.engine.instance_id());
            self.color_popup = Some((op_id, anchor));
        }
        if let Some(colour) = picked {
            self.set_selection_colour(target, colour);
        }
        if let Some(style) = self.pending_style.take() {
            self.handle_menu_action(crate::TopMenuAction::SetStyle(style));
        }
        if std::mem::take(&mut self.pending_perforate) {
            self.perforate_selection();
        }
    }

    /// Line Style › Perforate Lines: the selected lines become cut dashes (`generate.perforate`).
    pub fn perforate_selection(&mut self) {
        if self.selected_shapes.is_empty() {
            return;
        }
        let (cut, gap) = self.perforate;
        let ids = self.selected_shapes.clone();
        self.run_command(Command::GeneratePerforate(
            stencilcraft_engine::generate::PerforateArgs {
                ids: ids.clone(),
                cut_mm: cut,
                gap_mm: gap,
            },
        ));
        self.set_selection(ids);
    }

    pub fn fill_colour_panel(&mut self, ui: &mut egui::Ui) {
        self.colour_panel(ui, ColourTarget::Fill);
    }

    pub fn line_style_panel(&mut self, ui: &mut egui::Ui) {
        self.colour_panel(ui, ColourTarget::Line);
    }

    /// The colours in use, with how many shapes have each, for Select by Color.
    pub fn colours_in_use(&self) -> Vec<(ColourTarget, String, Vec<u64>)> {
        let mut out: Vec<(ColourTarget, String, Vec<u64>)> = Vec::new();
        for shape in self.engine.doc.shapes() {
            if !stencilcraft_ui_egui::is_selectable(shape) {
                continue;
            }
            for (target, colour) in [
                (ColourTarget::Line, &shape.production.line_color),
                (ColourTarget::Fill, &shape.production.fill_color),
            ] {
                let Some(colour) = colour else { continue };
                match out.iter_mut().find(|(t, c, _)| *t == target && c == colour) {
                    Some((_, _, ids)) => ids.push(shape.id),
                    None => out.push((target, colour.clone(), vec![shape.id])),
                }
            }
        }
        out
    }

    /// The Select by Color panel: each line and fill colour in use; Select picks its shapes.
    pub fn select_by_colour_panel(&mut self, ui: &mut egui::Ui) {
        let colours = self.colours_in_use();
        let mut select = None;
        let mut recolor_row = self.recolor_row;
        let mut recolor_to: Option<(usize, String)> = None;
        let _ = Panel::new("Select by Color")
            .id_salt("stencilcraft-select-by-colour-panel")
            .show(ui, |ui, _| {
                if colours.is_empty() {
                    hint(ui, "No shape has a line or fill colour yet.");
                } else if self.prefs.line_colour_mode
                    == stencilcraft_ui_egui::LineColourMode::ByOperation
                    && colours.iter().any(|(t, _, _)| *t == ColourTarget::Line)
                {
                    hint(
                        ui,
                        "Switch Line Style to By Line Style to see line colours on the canvas.",
                    );
                }
                for (i, (target, colour, ids)) in colours.iter().enumerate() {
                    Row::new().show(ui, |ui, _| {
                        if let Some(c) = stencilcraft_ui_egui::parse_hex_colour(colour) {
                            let _ = Swatch::new(colour.clone(), Srgba::from(c))
                                .id_salt(format!("select-colour-{i}"))
                                .size(ControlSize::Sm)
                                .show(ui);
                        }
                        let what = match target {
                            ColourTarget::Line => "line",
                            ColourTarget::Fill => "fill",
                        };
                        let _ = Text::new(format!("{colour} {what} ({})", ids.len())).show(ui);
                        if button(ui, "Select", true) {
                            select = Some(ids.clone());
                        }
                        if button(ui, "Recolor", true) {
                            recolor_row = (recolor_row != Some(i)).then_some(i);
                        }
                    });
                    if recolor_row == Some(i) {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (k, swatch) in PALETTE.iter().enumerate() {
                                let Some(c) = stencilcraft_ui_egui::parse_hex_colour(swatch) else {
                                    continue;
                                };
                                if Swatch::new(*swatch, Srgba::from(c))
                                    .id_salt(format!("recolor-{i}-{k}"))
                                    .size(ControlSize::Sm)
                                    .show(ui)
                                    .clicked
                                {
                                    recolor_to = Some((i, (*swatch).to_string()));
                                }
                            }
                        });
                    }
                }
            });
        self.recolor_row = recolor_row;
        if let Some(ids) = select {
            self.set_selection(ids);
        }
        if let Some((row, colour)) = recolor_to
            && let Some((target, _, ids)) = colours.get(row)
        {
            // Recolor Artwork: every shape with that colour takes the new one (one step).
            let keep = std::mem::replace(&mut self.selected_shapes, ids.clone());
            self.set_selection_colour(*target, Some(colour));
            self.set_selection(keep);
            self.recolor_row = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_e2e::settle;

    #[test]
    fn stroke_panel_edits_and_resets_selected_paths_through_accesskit() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut app = StencilApp::new(None);
        for x in [5.0, 20.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 2.0,
                width: 5.0,
                height: 5.0,
            });
        }
        let ids = app
            .engine
            .doc
            .shapes()
            .map(|shape| shape.id)
            .collect::<Vec<_>>();
        app.set_selection(ids);
        let mut h = Harness::builder()
            .with_size([650.0, 700.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.line_style_panel(ui), app);
        settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Stroke width")
            .set_value_accesskit(2.0);
        settle(&mut h);
        assert!(
            h.state()
                .engine
                .doc
                .shapes()
                .all(|s| s.production.stroke_width_mm.is_some_and(|w| w > 0.0))
        );
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Use default hairline")
            .click();
        settle(&mut h);
        assert!(
            h.state()
                .engine
                .doc
                .shapes()
                .all(|s| s.production.stroke_width_mm.is_none())
        );
    }

    #[test]
    fn colours_set_clear_and_select() {
        assert_eq!(normalise_hex(" FF8000 "), Some("#ff8000".into()));
        assert_eq!(normalise_hex("#12345"), None);
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0, 60.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            });
        }
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection([ids[0], ids[1]]);
        app.set_selection_colour(ColourTarget::Fill, Some("#ff0000".into()));
        app.set_selection([ids[2]]);
        app.set_selection_colour(ColourTarget::Line, Some("#0000ff".into()));
        let used = app.colours_in_use();
        assert!(used.contains(&(ColourTarget::Fill, "#ff0000".into(), vec![ids[0], ids[1]])));
        assert!(used.contains(&(ColourTarget::Line, "#0000ff".into(), vec![ids[2]])));
        app.set_selection([ids[0]]);
        app.set_selection_colour(ColourTarget::Fill, None);
        assert_eq!(
            app.engine
                .doc
                .get_shape(ids[0])
                .and_then(|s| s.production.fill_color.clone()),
            None
        );
    }
}

#[cfg(test)]
mod perforate_tests {
    use super::*;

    #[test]
    fn perforate_turns_lines_into_dashes() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 40.0,
            height: 20.0,
        });
        let id = app.engine.doc.shapes().map(|s| s.id).next().expect("rect");
        app.set_selection([id]);
        app.perforate = (3.0, 1.0);
        app.perforate_selection();
        let path = &app.engine.doc.get_shape(id).expect("shape").path;
        let pieces = path
            .elements()
            .iter()
            .filter(|el| matches!(el, craft_behavior::kurbo::PathEl::MoveTo(_)))
            .count();
        assert!(pieces > 20, "{pieces} dashes along 120 mm at 4 mm pitch");
        assert!(app.engine.undo());
    }

    #[test]
    fn drawing_can_return_to_select() {
        let mut app = StencilApp::new(None);
        app.active_tool = crate::ActiveTool::Rect;
        let (a, b) = (
            stencilcraft_geom::Point::new(0.0, 0.0),
            stencilcraft_geom::Point::new(20.0, 20.0),
        );
        app.commit_dragged_shape(a, b, crate::DragMods::default());
        assert_eq!(
            app.active_tool,
            crate::ActiveTool::Rect,
            "the tool stays by default"
        );
        app.prefs.select_after_drawing = true;
        app.commit_dragged_shape(a, b, crate::DragMods::default());
        assert_eq!(app.active_tool, crate::ActiveTool::Select);
    }

    #[test]
    fn fill_and_line_hex_drafts_are_independent_and_sync_with_selection() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection([ids[0]]);
        app.set_selection_colour(ColourTarget::Fill, Some("#ff0000".into()));
        app.set_selection_colour(ColourTarget::Line, Some("#0000ff".into()));
        app.set_selection([ids[1]]);
        app.set_selection_colour(ColourTarget::Fill, Some("#00ff00".into()));

        app.set_selection([ids[0]]);
        let fill = app.selection_uniform_colour(ColourTarget::Fill);
        let line = app.selection_uniform_colour(ColourTarget::Line);
        app.sync_hex_draft(ColourTarget::Fill, &fill);
        app.sync_hex_draft(ColourTarget::Line, &line);
        assert_eq!(app.fill_hex_draft, "#ff0000");
        assert_eq!(app.line_hex_draft, "#0000ff");

        // Mixed fill selection clears the fill hex draft without touching line_hex_draft.
        app.set_selection([ids[0], ids[1]]);
        let mixed_fill = app.selection_uniform_colour(ColourTarget::Fill);
        assert_eq!(mixed_fill, None);
        app.sync_hex_draft(ColourTarget::Fill, &mixed_fill);
        assert_eq!(app.fill_hex_draft, "");
        assert_eq!(app.line_hex_draft, "#0000ff");
    }

    #[test]
    fn fill_panel_warns_for_open_paths_and_outline_view() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut app = StencilApp::new(None);
        let mut open = kurbo::BezPath::new();
        open.move_to(kurbo::Point::new(0.0, 0.0));
        open.line_to(kurbo::Point::new(20.0, 0.0));
        app.run_command(Command::ShapeAddPath {
            path: open,
            style: CutStyle::Cut,
        });
        let id = app.engine.doc.shapes().map(|s| s.id).next().expect("open");
        app.set_selection([id]);
        app.prefs.outline_view = true;
        let mut h = Harness::builder()
            .with_size([500.0, 600.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.fill_colour_panel(ui), app);
        crate::ui_e2e::settle(&mut h);
        assert!(h.query_by_label_contains("Outline View is on").is_some());
        assert!(
            h.query_by_label_contains("open and cannot be filled")
                .is_some()
        );
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Outline view")
            .click();
        crate::ui_e2e::settle(&mut h);
        assert!(!h.state().prefs.outline_view);
        assert!(h.query_by_label_contains("Outline View is on").is_none());
    }

    #[test]
    fn fill_panel_warns_for_outline_view_without_selection() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut app = StencilApp::new(None);
        app.set_selection([]);
        app.prefs.outline_view = false;
        let mut h = Harness::builder()
            .with_size([500.0, 600.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.fill_colour_panel(ui), app);
        crate::ui_e2e::settle(&mut h);
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::CheckBox, "Outline view")
                .is_some()
        );
        assert!(h.query_by_label_contains("Outline View is on").is_none());
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Outline view")
            .click();
        crate::ui_e2e::settle(&mut h);
        assert!(h.state().prefs.outline_view);
        assert!(h.query_by_label_contains("Outline View is on").is_some());
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Outline view")
            .click();
        crate::ui_e2e::settle(&mut h);
        assert!(!h.state().prefs.outline_view);
        assert!(h.query_by_label_contains("Outline View is on").is_none());
    }

    #[test]
    fn line_style_panel_toggles_canvas_line_colour_mode_and_warns_when_operation_owns_line() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        });
        let id = app.engine.doc.shapes().map(|s| s.id).next().expect("rect");
        app.set_selection([id]);
        let mut h = Harness::builder()
            .with_size([500.0, 700.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.line_style_panel(ui), app);
        crate::ui_e2e::settle(&mut h);
        assert!(
            h.query_by_label_contains("Canvas lines show Operation")
                .is_some()
        );
        h.get_by_label("By Line Style").click();
        crate::ui_e2e::settle(&mut h);
        assert_eq!(
            h.state().prefs.line_colour_mode,
            stencilcraft_ui_egui::LineColourMode::ByLineStyle
        );
    }

    #[test]
    fn fill_panel_custom_colour_popover_applies_custom_hex_in_one_undo_step() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        });
        let id = app.engine.doc.shapes().map(|s| s.id).next().expect("rect");
        app.set_selection([id]);
        let original_fill = app
            .engine
            .doc
            .get_shape(id)
            .expect("shape")
            .production
            .fill_color
            .clone();
        let undo_before = app.engine.undo_labels().len();
        let mut h = Harness::builder()
            .with_size([600.0, 800.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.fill_colour_panel(ui), app);
        crate::ui_e2e::settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Custom colour...")
            .click();
        crate::ui_e2e::settle(&mut h);
        assert!(
            h.query_by_label_contains("Hex color").is_some(),
            "custom picker hex field must be visible"
        );
        let hex_field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Hex color");
        hex_field.focus();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("123456".to_string()));
        h.key_press(egui::Key::Enter);
        crate::ui_e2e::settle(&mut h);

        // Live preview updates without mutating the document before Close.
        let draft = h
            .state()
            .active_custom_colour_draft()
            .expect("active draft");
        assert!(draft.dirty);
        assert_eq!(draft.colour, egui::Color32::from_rgb(0x12, 0x34, 0x56));
        assert_eq!(
            h.state()
                .engine
                .doc
                .get_shape(id)
                .expect("shape")
                .production
                .fill_color,
            original_fill
        );

        // Cancel discards the draft without mutating the document.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
            .click();
        crate::ui_e2e::settle(&mut h);
        assert!(h.state().custom_colour_draft.is_none());
        assert_eq!(
            h.state()
                .engine
                .doc
                .get_shape(id)
                .expect("shape")
                .production
                .fill_color,
            original_fill
        );
        assert_eq!(h.state().engine.undo_labels().len(), undo_before);

        // Reopen, edit to #123456, and commit on Close in one undo step.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Custom colour...")
            .click();
        crate::ui_e2e::settle(&mut h);
        let hex_field = h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Hex color");
        hex_field.focus();
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.event(egui::Event::Text("123456".to_string()));
        h.key_press(egui::Key::Enter);
        crate::ui_e2e::settle(&mut h);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Close")
            .click();
        crate::ui_e2e::settle(&mut h);

        let shape = h
            .state()
            .engine
            .doc
            .get_shape(id)
            .expect("shape still exists");
        assert_eq!(shape.production.fill_color.as_deref(), Some("#123456"));
        assert_eq!(h.state().engine.undo_labels().len(), undo_before + 1);
    }

    #[test]
    fn custom_colour_draft_resets_when_selection_changes() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        app.run_command(Command::ShapeAddRect {
            x: 20.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection([ids[0]]);
        app.custom_colour_draft = Some(CustomColourDraft {
            target: ColourTarget::Fill,
            engine_id: app.engine.instance_id(),
            selection: vec![ids[0]],
            colour: egui::Color32::from_rgb(0x12, 0x34, 0x56),
            picked: craft_color_ui::ui::PickedColor::rgb(Srgba::from(egui::Color32::from_rgb(
                0x12, 0x34, 0x56,
            ))),
            dirty: true,
        });
        assert!(app.active_custom_colour_draft().is_some());

        app.set_selection([ids[1]]);
        assert!(app.active_custom_colour_draft().is_none());
    }

    #[test]
    fn custom_colour_draft_is_discarded_when_panel_is_hidden() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let id = app.engine.doc.shapes().next().expect("shape").id;
        app.set_selection([id]);
        app.custom_colour_draft = Some(CustomColourDraft {
            target: ColourTarget::Fill,
            engine_id: app.engine.instance_id(),
            selection: vec![id],
            colour: egui::Color32::from_rgb(0x12, 0x34, 0x56),
            picked: craft_color_ui::ui::PickedColor::rgb(Srgba::from(egui::Color32::from_rgb(
                0x12, 0x34, 0x56,
            ))),
            dirty: true,
        });

        let ctx = egui::Context::default();
        app.custom_colour_panel_drawn = [false, false];
        app.settle_hidden_custom_colour_draft(&ctx);

        assert!(app.custom_colour_draft.is_none());
        assert!(app.active_custom_colour_draft().is_none());
        assert_eq!(
            app.engine
                .doc
                .get_shape(id)
                .expect("shape")
                .production
                .fill_color,
            None
        );
    }

    #[test]
    fn custom_colour_draft_retains_full_picked_color_across_frames() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let id = app.engine.doc.shapes().next().expect("shape").id;
        app.set_selection([id]);
        // Construct a grey PickedColor carrying an explicit HSB model hue (210 deg) so
        // 8-bit Color32 round-tripping would otherwise drop the model state.
        let picked = craft_color_ui::ui::PickedColor::in_model(
            Srgba::from(egui::Color32::from_rgb(0x80, 0x80, 0x80)),
            craft_theme::ModelValues::new("hsb", &[210.0, 0.0, 50.196_08]),
        );
        let expected_picked = picked;
        app.custom_colour_draft = Some(CustomColourDraft {
            target: ColourTarget::Fill,
            engine_id: app.engine.instance_id(),
            selection: vec![id],
            colour: egui::Color32::from_rgb(0x80, 0x80, 0x80),
            picked,
            dirty: false,
        });

        let mut h = egui_kittest::Harness::builder()
            .with_size([360.0, 640.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| {
                    app.colour_panel(ui, ColourTarget::Fill);
                },
                app,
            );
        h.run();
        h.run();

        let draft = h
            .state()
            .custom_colour_draft
            .as_ref()
            .expect("custom draft stays open");
        assert_eq!(draft.picked, expected_picked);
    }

    #[test]
    fn hex_drafts_reset_when_switching_tabs_with_same_selection_and_colour() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        app.set_selection([1]);
        let fill = app.selection_uniform_colour(ColourTarget::Fill);
        let line = app.selection_uniform_colour(ColourTarget::Line);
        app.sync_hex_draft(ColourTarget::Fill, &fill);
        app.sync_hex_draft(ColourTarget::Line, &line);
        app.fill_hex_draft = "#12".to_string();
        app.line_hex_draft = "#ab".to_string();

        assert!(app.open_blank_tab());
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        app.set_selection([1]);
        let fill_b = app.selection_uniform_colour(ColourTarget::Fill);
        let line_b = app.selection_uniform_colour(ColourTarget::Line);
        app.sync_hex_draft(ColourTarget::Fill, &fill_b);
        app.sync_hex_draft(ColourTarget::Line, &line_b);

        assert_eq!(app.fill_hex_draft, "");
        assert_eq!(app.line_hex_draft, "");
    }

    #[test]
    fn fill_panel_warns_for_mixed_open_and_closed_compound_shape_respecting_hidden_contours() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut app = StencilApp::new(None);
        let mut compound = kurbo::BezPath::new();
        compound.move_to(kurbo::Point::new(0.0, 0.0));
        compound.line_to(kurbo::Point::new(10.0, 0.0));
        compound.line_to(kurbo::Point::new(10.0, 10.0));
        compound.line_to(kurbo::Point::new(0.0, 10.0));
        compound.close_path();
        compound.move_to(kurbo::Point::new(20.0, 0.0));
        compound.line_to(kurbo::Point::new(30.0, 0.0));
        app.run_command(Command::ShapeAddPath {
            path: compound,
            style: CutStyle::Cut,
        });
        let id = app.engine.doc.shapes().next().expect("shape").id;
        app.set_selection([id]);

        let mut h = Harness::builder()
            .with_size([360.0, 640.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| {
                    app.colour_panel(ui, ColourTarget::Fill);
                },
                app,
            );
        h.run();
        assert!(
            h.query_by_label_contains("Open paths in the selection will not show fill")
                .is_some()
        );

        h.state_mut()
            .engine
            .doc
            .get_shape_mut(id)
            .expect("shape")
            .production
            .hidden_contours
            .push(1);
        h.run();
        assert!(
            h.query_by_label_contains("Open paths in the selection will not show fill")
                .is_none()
        );
    }
}
