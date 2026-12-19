//! Contributor profiles from this application's bundled suite snapshot.
use craft_theme::TypeRole;
use craft_ui::buttons::Link;
use craft_ui::contract::{Scroll, Show as _, ShowContainer as _};
use craft_ui::display::Text;
use craft_ui::layout_components::Stack;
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
        Text::new(unavailable.to_owned()).show(ui);
        return;
    };
    let env = craft_ui::runtime::env::Env::of(ui);
    let height = craft_ui::style::StyleCx::of_env(ui.ctx(), &env).button_height();
    Stack::new()
        .scroll(Scroll::vertical())
        .room_height(height * 8.0)
        .show(ui, |ui, _| {
            for account in &snapshot.contributors {
                Link::new(format!("@{}", account.login))
                    .url(format!("https://github.com/{}", account.login))
                    .show(ui);
            }
        });
}

pub(crate) fn about(parent: &mut egui::Ui, open: &mut bool) {
    use craft_ui::contract::{Bind, Props as _};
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
            Text::new("StencilCraft").role(TypeRole::Title).show(ui);
            Text::new(crate::build_flavor::VERSION).show(ui);
            Text::new(crate::i18n::t("Contributors"))
                .role(TypeRole::Heading)
                .show(ui);
            show(ui, &crate::i18n::t("Contributor credits unavailable"));
        });
    if shown.output.closed.is_some() || shown.output.picked.is_some() {
        *open = false;
    }
}
