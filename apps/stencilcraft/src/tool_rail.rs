//! App-owned placement and column preference for the framework's native ToolRail.

use craft_behavior::IconId;
use craft_ui::buttons::IconButton;
use craft_ui::contract::{Props as _, Show as _, Tracked};
use craft_ui::docking::{DockGrid, DockSizes};
use craft_ui::rails::{LastUsed, ToolRail, ToolSlot};
use eframe::egui;

use crate::ActiveTool;

/// Show the shared rail in its left-edge shell. Its registered commands own tool selection;
/// the host only keeps the shared last-used state and its existing column preference.
pub fn show(
    ui: &mut egui::Ui,
    columns: usize,
    slots: &Tracked<Vec<ToolSlot<ActiveTool>>>,
    current: &ActiveTool,
    last_used: &mut Tracked<LastUsed<ActiveTool>>,
) -> bool {
    let columns = columns.clamp(1, 2) as u16;
    let width = DockGrid::rail(slots.len())
        .resolved(&DockSizes::of_scope(ui))
        .width(columns);
    let mut toggle = false;
    ui.set_width(width);
    let out = ToolRail::new(crate::i18n::t("Tools"), slots, current, last_used)
        .id_salt("stencilcraft-tool-rail")
        .show_rail(ui, |ui, _| {
            let chevron = if columns == 1 {
                "chevrons_right"
            } else {
                "chevrons_left"
            };
            let label = crate::i18n::t("Toggle tool rail columns");
            toggle |= IconButton::new(IconId::new(chevron))
                .label(label.clone())
                .tooltip(label)
                .id_salt("column-toggle")
                .show(ui)
                .clicked();
        });
    if let Some(next) = out.last_used {
        **last_used = next;
    }
    toggle
}
