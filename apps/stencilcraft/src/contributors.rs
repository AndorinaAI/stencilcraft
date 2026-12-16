//! Contributor profiles from this application's bundled suite snapshot.
use eframe::egui;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Snapshot {
    contributors: Vec<Account>,
}

#[derive(Deserialize)]
struct Account {
    login: String,
}

static SNAPSHOT: LazyLock<Result<Snapshot, serde_json::Error>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../../contributors/contributors.json")));

pub(crate) fn show(ui: &mut egui::Ui, unavailable: &str) {
    let Ok(snapshot) = &*SNAPSHOT else {
        ui.label(unavailable);
        return;
    };
    egui::ScrollArea::vertical()
        .max_height(ui.spacing().interact_size.y * 8.0)
        .show(ui, |ui| {
            for account in &snapshot.contributors {
                ui.hyperlink_to(
                    format!("@{}", account.login),
                    format!("https://github.com/{}", account.login),
                );
            }
        });
}

pub(crate) fn about(parent: &mut egui::Ui, open: &mut bool) {
    use craft_ui::contract::{Bind, Props as _, ShowContainer as _};
    use craft_ui::dialog::Dialog;
    use craft_ui::sections::{DialogRole, FooterButton};
    if !*open {
        return;
    }
    let shown = Dialog::new(crate::i18n::t("About StencilCraft"))
        .id_salt("about-stencilcraft")
        .opened(Bind::bound(open))
        .buttons([FooterButton::new(
            crate::i18n::t("Close"),
            DialogRole::Cancel,
        )])
        .show(parent, |ui, _| {
            ui.heading("StencilCraft");
            ui.label(crate::build_flavor::VERSION);
            ui.heading(crate::i18n::t("Contributors"));
            show(ui, &crate::i18n::t("Contributor credits unavailable"));
        });
    if shown.output.closed.is_some() || shown.output.picked.is_some() {
        *open = false;
    }
}
