//! Standalone browser diagnostics. There is no document or job sender here.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), &'static str> {
    Err("Open cutter-check.html through Trunk on localhost.")
}

#[cfg(target_arch = "wasm32")]
fn main() -> Result<(), wasm_bindgen::JsValue> {
    browser::start()
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use stencilcraft_machine::{
        MachineError,
        transport::{AsyncTransport, WebUsbTransport, probe_silhouette_ble},
    };
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use web_sys::{HtmlButtonElement, HtmlSelectElement};

    async fn check(usb: bool, model: String) -> Result<String, MachineError> {
        if usb {
            if let Some(mut device) = WebUsbTransport::request(&model).await? {
                device.disconnect().await?;
                return Ok(format!("USB interface claimed and released for {model}."));
            }
        } else if let Some(info) = probe_silhouette_ble().await? {
            return Ok(format!(
                "{} · {} · {:?}",
                info.model_id, info.firmware, info.status
            ));
        }
        Ok("No cutter selected or access denied. Check browser permissions and try again.".into())
    }

    pub fn start() -> Result<(), JsValue> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or("Missing document")?;
        let element = |id: &str| document.get_element_by_id(id).ok_or("Missing control");
        let models = element("model")?.dyn_into::<HtmlSelectElement>()?;
        for model in WebUsbTransport::models() {
            let option = document.create_element("option")?;
            option.set_attribute("value", &model.id)?;
            option.set_text_content(Some(&model.name));
            models.append_child(&option)?;
        }
        let result = element("result")?;
        let usb = element("usb")?.dyn_into::<HtmlButtonElement>()?;
        let ble = element("ble")?.dyn_into::<HtmlButtonElement>()?;
        for (button, use_usb) in [(&usb, true), (&ble, false)] {
            let controls = (usb.clone(), ble.clone(), models.clone(), result.clone());
            let handler = Closure::<dyn Fn()>::new(move || {
                let (usb, ble, models, result) = controls.clone();
                usb.set_disabled(true);
                ble.set_disabled(true);
                models.set_disabled(true);
                result.set_text_content(Some("Waiting for the cutter chooser or device…"));
                wasm_bindgen_futures::spawn_local(async move {
                    let message = check(use_usb, models.value())
                        .await
                        .unwrap_or_else(|e| e.to_string());
                    result.set_text_content(Some(&message));
                    usb.set_disabled(models.length() == 0);
                    ble.set_disabled(false);
                    models.set_disabled(false);
                    let _ = if use_usb { usb } else { ble }.focus();
                });
            });
            button.add_event_listener_with_callback("click", handler.as_ref().unchecked_ref())?;
            handler.forget(); // Two listeners for the lifetime of the page.
        }
        usb.set_disabled(models.length() == 0);
        ble.set_disabled(false);
        models.set_disabled(false);
        result.set_text_content(Some("Choose a connection to start."));
        Ok(())
    }
}
