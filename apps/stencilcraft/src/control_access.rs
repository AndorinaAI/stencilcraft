//! `ui.find`: the controls of the real window by the name assistive technology reads.
//!
//! While `--control` is on, the window keeps the AccessKit tree it reports, and `ui.find` answers
//! from it through `craft-automation` — the same channel every Craft app shares — instead of
//! keeping a snapshot of its own. A control is found by its accessible name and role and comes
//! back with its place in window points, so a test aims at what a user sees, and a control with
//! no name or no place is a control no one can reach.

use craft_automation::access;
use craft_ui::runtime::windows::WindowHost;
use eframe::egui;
use serde_json::{Value, json};

/// The `ui.find` request in `line`: its id and its params. `None` for any other method, which the
/// document and view paths answer.
fn ui_find(line: &str) -> Option<(Value, Value)> {
    let value: Value = serde_json::from_str(line).ok()?;
    if value.get("method")?.as_str()? != "ui.find" || !crate::window_control_request(&value) {
        return None;
    }
    let id = value.get("id").cloned().unwrap_or(Value::Null);
    let params = value.get("params").cloned().unwrap_or(Value::Null);
    Some((id, params))
}

/// The reply to the `ui.find` request in `line`, or `None` when the request is not one. A
/// JSON-RPC notification or invalid JSON-RPC line is not a window request and gets no reply here.
pub(crate) fn request(ctx: &egui::Context, line: &str) -> Option<String> {
    let (id, params) = ui_find(line)?;
    let host = WindowHost::of(ctx);
    let found = access::access_method("ui.find", &params, &host, host.current())
        .unwrap_or_else(|| Err("ui.find is not an access method".to_string()));
    Some(match found {
        Ok(result) => json!({"id": id, "ok": true, "result": result}).to_string(),
        Err(error) => json!({"id": id, "ok": false, "error": error}).to_string(),
    })
}

/// Keeps the window's access tree while `--control` is on: a window nobody drives builds no tree
/// for itself.
pub(crate) fn install(ctx: &egui::Context) {
    WindowHost::of(ctx).keep_access_tree();
}

#[cfg(test)]
mod tests {
    use super::ui_find;

    #[test]
    fn a_ui_find_keeps_its_id_and_params() {
        let (id, params) =
            ui_find(r#"{"id":7,"method":"ui.find","params":{"name":"Cut"}}"#).unwrap();
        assert_eq!(id, 7);
        assert_eq!(params["name"], "Cut");
    }

    #[test]
    fn another_method_is_left_to_the_document_path() {
        assert!(ui_find(r#"{"id":1,"method":"doc.summary"}"#).is_none());
        assert!(ui_find("not json").is_none());
    }

    #[test]
    fn a_jsonrpc_notification_is_answered_with_nothing() {
        let ctx = eframe::egui::Context::default();
        let line = r#"{"jsonrpc":"2.0","method":"ui.find","params":{"name":"Cut"}}"#;
        assert_eq!(super::request(&ctx, line), None);
        let bad_id = r#"{"jsonrpc":"2.0","id":false,"method":"ui.find","params":{"name":"Cut"}}"#;
        assert_eq!(super::request(&ctx, bad_id), None);
        // A legacy id-less line is not a notification: it keeps its `"id":null` answer.
        let legacy = super::request(&ctx, r#"{"method":"ui.find","params":{"name":"Cut"}}"#);
        assert!(legacy.is_some_and(|reply| !reply.is_empty()));
    }

    #[test]
    fn a_notification_without_id_still_gets_an_answer_id() {
        let (id, params) = ui_find(r#"{"method":"ui.find"}"#).unwrap();
        assert!(id.is_null());
        assert!(params.is_null());
    }
}
