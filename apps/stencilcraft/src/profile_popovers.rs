use crate::operation_popovers::colour_picker_body;
use crate::{StencilApp, live_number, operations, panels};
use craft_theme::ControlSize;
use craft_ui::buttons::Button;
use craft_ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft_ui::dialog::Dialog;
use craft_ui::display::{Shade, Text};
use craft_ui::layout_components::Row;
use craft_ui::sections::{DialogRole, FooterButton};
use craft_ui::text::NumberField;
use eframe::egui;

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
        let mut open = self.profile_edit_open;

        let mut close = false;
        let mut settings = profile.settings.clone();
        let _ = craft_ui::popover::Popover::new("Profile settings", Bind::bound(&mut open))
            .opened_by(&anchor)
            .show(ui, |ui, _| {
                let number = |ui: &mut egui::Ui,
                              label: &str,
                              value: &mut f64,
                              range: std::ops::RangeInclusive<f64>,
                              unit: &str| {
                    let _ = Text::new(label.to_owned()).show(ui);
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
                };
                Row::new().show(ui, |ui, _| {
                    number(ui, "Power", &mut settings.power, 0.0..=100.0, "{n}%")
                });
                let _ =
                    Text::new("For G-code, 0% power and 1 pass use the export defaults.").show(ui);
                Row::new().show(ui, |ui, _| {
                    number(
                        ui,
                        "Speed",
                        &mut settings.speed_mm_per_min,
                        0.0..=100_000.0,
                        "{n} mm/min",
                    )
                });
                Row::new().show(ui, |ui, _| {
                    let _ = Text::new("Passes").show(ui);
                    let edit =
                        NumberField::new("Passes", Bind::given(Some(settings.passes as f64)))
                            .range(1.0..=100.0)
                            .max_decimals(0)
                            .show(ui);
                    if let Some(v) = live_number(&edit.events) {
                        settings.passes = v.round().max(1.0) as u32;
                    }
                });
                Row::new().show(ui, |ui, _| {
                    number(
                        ui,
                        "Focus",
                        &mut settings.focus_mm,
                        -100.0..=100.0,
                        "{n} mm",
                    )
                });
                Row::new().show(ui, |ui, _| {
                    number(ui, "Kerf", &mut settings.kerf_mm, 0.0..=10.0, "{n} mm")
                });
                if Button::new("Close")
                    .size(ControlSize::Sm)
                    .show(ui)
                    .clicked()
                {
                    close = true;
                }
            });

        if settings != profile.settings {
            if let Some(p) = self.prefs.profiles.get_mut(index) {
                p.settings = settings;
            }
            self.save_prefs();
        }
        if open && !close {
            self.profile_edit = Some((index, anchor));
        } else {
            self.profile_edit = None;
        }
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
