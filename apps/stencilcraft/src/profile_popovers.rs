use crate::operation_popovers::colour_picker_body;
use crate::{StencilApp, live_number, operations, panels};
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft_ui::dialog::Dialog;
use craft_ui::display::{Shade, Text};
use craft_ui::sections::{DialogRole, FooterButton};
use craft_ui::text::NumberField;
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

impl StencilApp {
    pub(crate) fn profile_link_confirm_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.pending_profile_link else {
            return;
        };
        let Some(profile) = self.prefs.profiles.get(index) else {
            self.pending_profile_link = None;
            return;
        };
        let ids = self.selected_operation_ids();
        let differing = ids
            .iter()
            .filter_map(|id| self.engine.doc.operations.iter().find(|op| op.id == *id))
            .filter(|op| operations::profile_differs(op, profile))
            .count();
        let noun = if differing == 1 {
            "operation differs"
        } else {
            "operations differ"
        };
        let body = format!("{differing} {noun}. Link anyway?");
        let mut open = self.profile_link_dialog_open;
        let shown = Dialog::new(format!("Apply Profile {}", profile.name))
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Link anyway", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                Text::new(body.clone()).shade(Shade::Muted).show(ui);
            });
        self.profile_link_dialog_open = open;
        if shown.output.picked == Some(0) {
            self.pending_profile_link = None;
            self.apply_profile_to_selection(index, &ids);
        } else if shown.output.closed.is_some() {
            self.pending_profile_link = None;
        }
    }

    pub(crate) fn profile_settings_popup(&mut self, ui: &mut egui::Ui) {
        let Some((index, anchor)) = self.profile_edit.clone() else {
            return;
        };
        let Some(profile) = self.prefs.profiles.get(index).cloned() else {
            self.profile_edit = None;
            return;
        };
        let key = egui::Id::unique(("profile-settings-draft", index));
        let mut draft: (stencilcraft_doc::OperationSettings, bool) = ui
            .data(|data| data.get_temp(key))
            .unwrap_or_else(|| (profile.settings.clone(), true));
        let linked = operations::linked_operation_ids(
            &profile,
            &self.engine.doc.operations,
            &self.detached_ops,
        );
        let mut open = self.profile_edit_open || self.profile_edit.is_some();
        let warn_on_id_clash = ui.ctx().options(|options| options.warn_on_id_clash);
        ui.ctx()
            .options_mut(|options| options.warn_on_id_clash = false);
        let shown = Dialog::new(format!("Profile: {}", profile.name))
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Apply", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                ui.set_min_width(460.0);
                ui.horizontal(|ui| {
                    ui.label("Runs as");
                    let _ = Text::new("(i)")
                        .shade(Shade::Muted)
                        .show(ui)
                        .on_hover_text("The tool and strategy this profile applies to operations.");
                    let _ = Text::new(operations::profile_pair_label(&profile)).show(ui);
                });
                ui.add_space(8.0);
                let number = |ui: &mut egui::Ui,
                              label: &str,
                              help: &str,
                              value: &mut f64,
                              range: std::ops::RangeInclusive<f64>,
                              unit: &str| {
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(190.0, 24.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                let _ = Text::new(label.to_owned()).show(ui);
                                let _ = Text::new("(i)")
                                    .shade(Shade::Muted)
                                    .show(ui)
                                    .on_hover_text(help);
                            },
                        );
                        let (shown, range, unit, per) = panels::in_display(*value, range, unit);
                        let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
                            .id_salt(("profile", label))
                            .range(range)
                            .max_decimals(3)
                            .unit(panels::unit_text(unit))
                            .show(ui);
                        if let Some(v) = live_number(&edit.events) {
                            *value = v / per;
                        }
                    });
                };
                number(
                    ui,
                    "Power",
                    "Laser power as a percentage of the machine maximum.",
                    &mut draft.0.power,
                    0.0..=100.0,
                    "{n}%",
                );
                number(
                    ui,
                    "Speed",
                    "Feed rate in mm/min. Lower speeds deposit more energy.",
                    &mut draft.0.speed_mm_per_min,
                    0.0..=100_000.0,
                    "{n} mm/min",
                );
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(190.0, 24.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            let _ = Text::new("Passes").show(ui);
                            let _ = Text::new("(i)")
                                .shade(Shade::Muted)
                                .show(ui)
                                .on_hover_text("How many times the operation runs.");
                        },
                    );
                    let edit = NumberField::new("Passes", Bind::given(Some(draft.0.passes as f64)))
                        .range(1.0..=100.0)
                        .max_decimals(0)
                        .show(ui);
                    if let Some(v) = live_number(&edit.events) {
                        draft.0.passes = v.round().max(1.0) as u32;
                    }
                });
                let _ = Text::new("For G-code, 0% power and 1 pass use the export defaults.")
                    .shade(Shade::Muted)
                    .show(ui);
                number(
                    ui,
                    "Focus",
                    "Focus offset in mm. Negative moves the lens closer to the work.",
                    &mut draft.0.focus_mm,
                    -100.0..=100.0,
                    "{n} mm",
                );
                number(
                    ui,
                    "Kerf",
                    "Material width removed by the cut, used for kerf compensation.",
                    &mut draft.0.kerf_mm,
                    0.0..=10.0,
                    "{n} mm",
                );
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let _ = Checkbox::new(Bind::bound(&mut draft.1))
                        .label(format!("Apply to {} linked operation(s)", linked.len()))
                        .id_salt("profile-apply-linked")
                        .show(ui);
                });
                if draft.1 && !linked.is_empty() {
                    let _ = Text::new(format!(
                        "{} linked operation(s) will receive these values when you press Apply.",
                        linked.len()
                    ))
                    .shade(Shade::Muted)
                    .show(ui);
                }
            });
        ui.ctx()
            .options_mut(|options| options.warn_on_id_clash = warn_on_id_clash);
        let apply = shown.output.picked == Some(0);
        let cancel = shown.output.picked == Some(1) || shown.output.closed.is_some() || !open;
        if apply {
            self.commit_profile_settings(index, draft.0.clone(), draft.1);
            ui.data_mut(|data| data.remove::<(stencilcraft_doc::OperationSettings, bool)>(key));
            self.profile_edit = None;
            self.profile_edit_open = false;
        } else if cancel {
            ui.data_mut(|data| data.remove::<(stencilcraft_doc::OperationSettings, bool)>(key));
            self.profile_edit = None;
            self.profile_edit_open = false;
        } else {
            ui.data_mut(|data| data.insert_temp(key, draft));
            self.profile_edit = Some((index, anchor));
        }
    }

    /// Commit a profile's settings, optionally pushing them to every operation still linked
    /// to that profile. Returns how many operations were updated.
    pub(crate) fn commit_profile_settings(
        &mut self,
        index: usize,
        settings: stencilcraft_doc::OperationSettings,
        apply_linked: bool,
    ) -> usize {
        let Some(profile) = self.prefs.profiles.get(index).cloned() else {
            return 0;
        };
        let linked = operations::linked_operation_ids(
            &profile,
            &self.engine.doc.operations,
            &self.detached_ops,
        );
        if let Some(profile) = self.prefs.profiles.get_mut(index) {
            profile.settings = settings.clone();
        }
        self.save_prefs();
        if apply_linked {
            for id in &linked {
                self.run_command(Command::Document(DocumentCommand::OperationSetSettings {
                    id: *id,
                    settings: settings.clone(),
                    drop_incompatible_members: false,
                }));
            }
            if !linked.is_empty() {
                self.status = format!(
                    "Profile {} updated {} linked operation(s)",
                    profile.name,
                    linked.len()
                );
            }
        }
        linked.len()
    }

    pub(crate) fn profile_color_popup(&mut self, ui: &mut egui::Ui) {
        let Some((index, anchor)) = self.profile_color_popup.clone() else {
            return;
        };
        let Some(profile) = self.prefs.profiles.get(index) else {
            self.profile_color_popup = None;
            return;
        };
        let name = profile.name.clone();
        let mut open = self.profile_color_open;
        let mut value = self.color_popup_value;
        let mut dirty = self.color_popup_dirty;
        let mut close = false;
        let _ = craft_ui::popover::Popover::new("Profile colour", Bind::bound(&mut open))
            .opened_by(&anchor)
            .show(ui, |ui, _| {
                (_, close) = colour_picker_body(
                    ui,
                    &format!("Colour of Profile {name}"),
                    &mut value,
                    &mut dirty,
                    false,
                );
            });
        self.color_popup_value = value;
        self.color_popup_dirty = dirty;
        self.profile_color_open = open;
        if open && !close {
            self.profile_color_popup = Some((index, anchor));
        } else {
            if self.color_popup_dirty {
                self.commit_profile_color(index);
            }
            self.profile_color_popup = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_linked_operation() -> (StencilApp, u64) {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let id = app.engine.doc.operations.last().expect("one operation").id;
        app.apply_profile_to_selection(0, &[id]);
        (app, id)
    }

    #[test]
    fn applying_profile_settings_updates_linked_operations() {
        let (mut app, id) = app_with_linked_operation();
        let mut settings = app.prefs.profiles[0].settings.clone();
        settings.power = 37.0;

        let updated = app.commit_profile_settings(0, settings, true);

        assert_eq!(updated, 1);
        let op = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .unwrap();
        assert_eq!(op.settings.power, 37.0);
    }

    #[test]
    fn applying_without_linked_scope_leaves_operations_alone() {
        let (mut app, id) = app_with_linked_operation();
        let before = app.prefs.profiles[0].settings.clone();
        let mut settings = before.clone();
        settings.power = 37.0;

        app.commit_profile_settings(0, settings.clone(), false);

        assert_eq!(app.prefs.profiles[0].settings.power, 37.0);
        let op = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .unwrap();
        assert_eq!(op.settings, before);
    }
}
