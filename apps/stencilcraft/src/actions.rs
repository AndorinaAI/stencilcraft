//! Actions: record a sequence of edits and play it again on another selection, as
//! Illustrator's Actions panel does. Recording keeps each command (the engine's recorder);
//! playing runs them again with the current selection in place of the recorded shapes, each
//! step's new shapes becoming the selection for the next.

use craft_ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::Text;
use craft_ui::layout_components::Row;
use craft_ui::sections::Panel;
use craft_ui::text::TextField;
use eframe::egui;
use serde_json::{Value, json};
use stencilcraft_engine::{Command, Effect};

use crate::StencilApp;
use crate::panels::{button, hint};

/// A saved action: its name and the recorded commands (JSON, as the engine takes them).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SavedAction {
    pub name: String,
    pub steps: Vec<Value>,
}

/// Most steps one action keeps.
const MAX_STEPS: usize = 500;

/// `step` with the selection in place of the shapes it was recorded on.
fn retarget(step: &Value, selection: &[u64]) -> Value {
    let mut step = step.clone();
    if let Some(params) = step.get_mut("params").and_then(Value::as_object_mut) {
        if params.contains_key("ids") {
            params.insert("ids".into(), json!(selection));
        }
        if params.contains_key("id")
            && let Some(first) = selection.first()
        {
            params.insert("id".into(), json!(first));
        }
    }
    step
}

/// Whether a recorded step acts on a placed image (`image.*` commands, or a step such as a
/// mixed Delete that names images in `image_ids`), whose ids are fixed.
fn targets_an_image(step: &Value) -> bool {
    step.get("command")
        .and_then(Value::as_str)
        .is_some_and(|name| name.starts_with("image."))
        || step
            .get("params")
            .and_then(|params| params.get("image_ids"))
            .and_then(Value::as_array)
            .is_some_and(|ids| !ids.is_empty())
}

impl StencilApp {
    pub fn start_recording(&mut self) {
        self.engine.recorder = Some(Vec::new());
        self.status = "recording an action".to_string();
    }

    /// Stop recording and keep the steps as action `name`.
    pub fn stop_recording(&mut self, name: &str) {
        let Some(mut steps) = self.engine.recorder.take() else {
            return;
        };
        steps.truncate(MAX_STEPS);
        let name = name.trim();
        if steps.is_empty() || name.is_empty() {
            self.status = "nothing recorded (or no name)".to_string();
            return;
        }
        self.prefs.actions.retain(|a| a.name != name);
        self.prefs.actions.push(SavedAction {
            name: name.to_string(),
            steps,
        });
        self.save_prefs();
        self.status = format!("saved action {name}");
    }

    /// Play action `index` on the selection; stops at the first step that fails.
    pub fn play_action(&mut self, index: usize) {
        if self.pen_resumed.is_some() && !self.commit_live_pen_draft() {
            return;
        }
        let Some(action) = self.prefs.actions.get(index).cloned() else {
            return;
        };
        // A step on a placed image names that image; it cannot follow another selection. Refuse
        // before anything runs, so a half-played action never leaves earlier steps applied.
        if let Some(n) = action.steps.iter().position(targets_an_image) {
            self.status = format!(
                "{}: step {} edits a placed image and cannot be replayed on another selection",
                action.name,
                n + 1
            );
            return;
        }
        let mut selection = self.selected_shapes.clone();
        for (n, step) in action.steps.iter().enumerate() {
            let step = retarget(step, &selection);
            let command: Command = match serde_json::from_value(step) {
                Ok(c) => c,
                Err(e) => {
                    self.status = format!("{}: step {} is not a command: {e}", action.name, n + 1);
                    return;
                }
            };
            match self.engine.run(command) {
                Ok(Effect::ShapesAdded { ids }) if !ids.is_empty() => selection = ids,
                Ok(Effect::ShapeAdded { id }) => selection = vec![id],
                Ok(_) => {}
                Err(e) => {
                    self.status = format!("{}: step {} failed: {e}", action.name, n + 1);
                    self.set_selection(selection);
                    return;
                }
            }
        }
        self.set_selection(selection);
        self.retain_valid_selection();
        self.status = format!("played {}", action.name);
    }

    pub fn actions_panel(&mut self, ui: &mut egui::Ui) {
        let recording = self.engine.recorder.as_ref().map(Vec::len);
        let actions = self.prefs.actions.clone();
        let mut name = self.action_name_draft.clone();
        let (mut start, mut stop) = (false, false);
        let mut play = None;
        let mut remove = None;
        let _ = Panel::new("Actions")
            .id_salt("stencilcraft-actions-panel")
            .show(ui, |ui, _| {
                match recording {
                    None => {
                        start = button(ui, "Start Recording", true);
                    }
                    Some(steps) => {
                        let _ = Text::new(format!("Recording… {steps} steps")).show(ui);
                        let _ = TextField::new("Action name", Bind::bound(&mut name))
                            .id_salt("action-name")
                            .show(ui);
                        // An action's name is at most 80 characters.
                        if name.chars().count() > 80 {
                            name = name.chars().take(80).collect();
                        }
                        stop = button(ui, "Stop and Save", true);
                    }
                }
                for (i, a) in actions.iter().enumerate() {
                    Row::new().show(ui, |ui, _| {
                        let _ = Text::new(format!("{} ({} steps)", a.name, a.steps.len())).show(ui);
                        if button(ui, "Play", recording.is_none()) {
                            play = Some(i);
                        }
                        if button(ui, "Delete", true) {
                            remove = Some(i);
                        }
                    });
                }
                hint(
                    ui,
                    "Record edits, then play them on another selection: the recorded shapes are \
                 replaced by what is selected.",
                );
            });
        self.action_name_draft = name.clone();
        if start {
            self.start_recording();
        }
        if stop {
            self.stop_recording(&name);
        }
        if let Some(i) = play {
            self.play_action(i);
        }
        if let Some(i) = remove
            && i < self.prefs.actions.len()
        {
            self.prefs.actions.remove(i);
            self.save_prefs();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_and_play_on_another_selection() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 50.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            });
        }
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection([ids[0]]);
        app.start_recording();
        // Offset the selection, then perforate the offset.
        app.select_added(Command::ShapesOffset {
            ids: vec![ids[0]],
            distance_mm: 2.0,
            join: stencilcraft_kerf::JoinStyle::Round,
            miter_limit: 4.0,
            weld: false,
        });
        let offset = app.selected_shapes.clone();
        app.run_command(Command::GeneratePerforate(
            stencilcraft_engine::generate::PerforateArgs {
                ids: offset,
                cut_mm: 3.0,
                gap_mm: 1.0,
            },
        ));
        app.stop_recording("Offset and perforate");
        assert_eq!(app.prefs.actions.len(), 1);
        assert_eq!(app.prefs.actions[0].steps.len(), 2);
        let before = app.engine.doc.shapes().count();
        app.set_selection([ids[1]]);
        app.play_action(0);
        assert_eq!(
            app.engine.doc.shapes().count(),
            before + 1,
            "{}",
            app.status
        );
        assert!(app.status.starts_with("played"), "{}", app.status);
    }

    #[test]
    fn an_action_with_an_image_step_is_refused_before_anything_runs() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        });
        let Some(id) = app.engine.doc.shapes().map(|s| s.id).next() else {
            panic!("a shape");
        };
        app.prefs.actions.push(SavedAction {
            name: "Mixed".into(),
            steps: vec![
                json!({"command": "shape.remove", "params": {"id": id}}),
                json!({"command": "image.remove", "params": {"id": 99}}),
            ],
        });
        app.set_selection([id]);
        let before = app.engine.doc.shapes().count();
        app.play_action(0);
        assert_eq!(app.engine.doc.shapes().count(), before, "nothing ran");
        assert!(app.status.contains("placed image"), "{}", app.status);
    }

    #[test]
    fn a_recorded_mixed_delete_is_refused_rather_than_replayed_on_its_images() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        });
        let Some(id) = app.engine.doc.shapes().map(|s| s.id).next() else {
            panic!("a shape");
        };
        app.prefs.actions.push(SavedAction {
            name: "Delete mixed".into(),
            steps: vec![json!({
                "command": "objects.remove",
                "params": {"shape_ids": [id], "image_ids": [99]}
            })],
        });
        app.set_selection([id]);
        let before = app.engine.doc.shapes().count();
        app.play_action(0);
        assert_eq!(app.engine.doc.shapes().count(), before, "nothing ran");
        assert!(app.status.contains("placed image"), "{}", app.status);
    }
}
