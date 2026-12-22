//! The step vocabulary of the weston scenarios. Steps speak user language and aim at what the app
//! reports on screen (`ui.state`), never at a coordinate written into a feature file.

use std::time::Duration;

use serde_json::{Value, json};

use crate::session::Session;

#[derive(Default)]
pub struct World {
    /// The picked image's size when a step last remembered it, in mm.
    remembered: Option<(f64, f64)>,
    remembered_pos: Option<(f64, f64)>,
    /// The placed images' ids and places when a step last remembered them, in mm.
    remembered_images: Vec<(u64, f64, f64)>,
}

fn image(state: &Value) -> Result<&Value, String> {
    match state["images"].as_array().map(Vec::as_slice) {
        Some([only]) => Ok(only),
        other => Err(format!(
            "expected exactly one placed image, found {}",
            other.map_or(0, <[Value]>::len)
        )),
    }
}

/// The page's placed images when a step means all of them.
fn images(state: &Value) -> Result<&[Value], String> {
    state["images"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "the window does not report the placed images".to_string())
}

fn corner(image: &Value, index: usize) -> Result<(f64, f64), String> {
    let c = &image["corners"][index];
    Ok((
        c[0].as_f64().ok_or("corner x")?,
        c[1].as_f64().ok_or("corner y")?,
    ))
}

fn size(image: &Value) -> (f64, f64) {
    (
        image["width_mm"].as_f64().unwrap_or(0.0),
        image["height_mm"].as_f64().unwrap_or(0.0),
    )
}

/// A point inside the image, away from the picture's centre where a shape may sit on top.
fn inside(image: &Value) -> Result<(f64, f64), String> {
    let (a, c) = (corner(image, 0)?, corner(image, 2)?);
    Ok((a.0 + (c.0 - a.0) * 0.8, a.1 + (c.1 - a.1) * 0.8))
}

fn drag(session: &Session, from: (f64, f64), by: (f64, f64)) -> Result<(), String> {
    // Hover first (the box shows its handle under the pointer), press, move in steps, release.
    session.input(json!([{"t": "move", "x": from.0, "y": from.1}]))?;
    session.input(json!([{"t": "down"}]))?;
    for i in 1..=8 {
        let k = f64::from(i) / 8.0;
        session.input(json!([{"t": "move", "x": from.0 + by.0 * k, "y": from.1 + by.1 * k}]))?;
    }
    session.input(json!([{"t": "up"}]))?;
    std::thread::sleep(Duration::from_millis(300));
    Ok(())
}

fn numbers(text: &str) -> Vec<f64> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .filter_map(|t| t.parse().ok())
        .collect()
}

/// A control named in a step: `"Cut"`, `the button "Cut"`, `"Cut" within "Profiles"`.
struct Target {
    role: Option<String>,
    name: String,
    within: Option<String>,
}

impl Target {
    fn parse(text: &str) -> Option<Target> {
        let quoted: Vec<&str> = text.split('"').skip(1).step_by(2).collect();
        let (name, within) = match quoted.as_slice() {
            [name] => (*name, None),
            [name, within] => (*name, Some((*within).to_string())),
            _ => return None,
        };
        let before = text.split('"').next().unwrap_or("").trim();
        let role = before.strip_prefix("the ").unwrap_or(before).trim();
        Some(Target {
            role: (!role.is_empty()).then(|| role.replace(' ', "")),
            name: name.to_string(),
            within,
        })
    }

    fn params(&self) -> Value {
        let mut p = json!({"name": self.name});
        if let Some(role) = &self.role {
            p["role"] = json!(role);
        }
        if let Some(within) = &self.within {
            p["within"] = json!(within);
        }
        p
    }

    fn describe(&self) -> String {
        format!(
            "{} \"{}\"{}",
            self.role.as_deref().unwrap_or("control"),
            self.name,
            self.within
                .as_ref()
                .map_or(String::new(), |w| format!(" within \"{w}\""))
        )
    }
}

/// The one control a target names, or why there is not exactly one: `ui.find` is
/// `craft-automation`'s and names a control, or the reason no control answers.
fn locate(session: &Session, target: &Target) -> Result<Value, String> {
    session
        .call("ui.find", target.params())
        .map_err(|error| format!("{}: {error}", target.describe()))
}

/// Whether a control the target names is on screen. An error that is not "nothing matches"
/// (an ambiguous name, for one) is not an answer.
fn on_screen(session: &Session, target: &Target) -> Result<bool, String> {
    match session.call("ui.find", target.params()) {
        Ok(_) => Ok(true),
        Err(error) if error.starts_with(craft_automation::access::NO_CONTROL) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Where a control is, in window points: the middle of the rect `ui.find` reports.
fn centre(control: &Value) -> Result<(f64, f64), String> {
    let rect = control["rect"]
        .as_array()
        .ok_or("the control has no place on the screen")?;
    let at = |i: usize| {
        rect.get(i)
            .and_then(Value::as_f64)
            .ok_or("the control's rect is not four numbers")
    };
    Ok((at(0)? + at(2)? / 2.0, at(1)? + at(3)? / 2.0))
}

impl World {
    /// Runs one step; an `Err` fails the scenario with that text.
    pub fn run(&mut self, session: &Session, step: &str) -> Result<(), String> {
        let state = session.state()?;
        match step {
            "I click inside the image" => {
                let at = inside(image(&state)?)?;
                session.input(json!([{"t": "click", "x": at.0, "y": at.1}]))
            }
            "the image is picked" => {
                let id = image(&state)?["id"].clone();
                if state["selected_image"] == id {
                    Ok(())
                } else {
                    Err(format!(
                        "selected_image is {}, the image is {id}",
                        state["selected_image"]
                    ))
                }
            }
            "I remember the image size" => {
                self.remembered = Some(size(image(&state)?));
                Ok(())
            }
            "I remember where the image is" => {
                let i = image(&state)?;
                self.remembered_pos = Some((
                    i["x_mm"].as_f64().unwrap_or(0.0),
                    i["y_mm"].as_f64().unwrap_or(0.0),
                ));
                Ok(())
            }
            "the image is bigger than remembered" => {
                let (w, h) = size(image(&state)?);
                let (w0, h0) = self.remembered.ok_or("no size remembered")?;
                if w > w0 + 0.01 && h > h0 + 0.01 {
                    Ok(())
                } else {
                    Err(format!("{w} x {h} mm is not bigger than {w0} x {h0}"))
                }
            }
            "the image has the size it had" => {
                let (w, h) = size(image(&state)?);
                let (w0, h0) = self.remembered.ok_or("no size remembered")?;
                if (w - w0).abs() < 0.01 && (h - h0).abs() < 0.01 {
                    Ok(())
                } else {
                    Err(format!("{w} x {h} mm, it was {w0} x {h0}"))
                }
            }
            "the image keeps its proportions" => {
                let (w, h) = size(image(&state)?);
                let (w0, h0) = self.remembered.ok_or("no size remembered")?;
                if (w / h - w0 / h0).abs() < 0.01 {
                    Ok(())
                } else {
                    Err(format!("{w} x {h} mm changed the {w0} x {h0} ratio"))
                }
            }
            "the image has moved" => {
                let i = image(&state)?;
                let (x0, y0) = self.remembered_pos.ok_or("no position remembered")?;
                let moved = (i["x_mm"].as_f64().unwrap_or(x0) - x0).abs() > 0.5
                    || (i["y_mm"].as_f64().unwrap_or(y0) - y0).abs() > 0.5;
                if moved {
                    Ok(())
                } else {
                    Err("the image is where it was".into())
                }
            }
            s if s.starts_with("I click ") => {
                let target = Target::parse(&s["I click ".len()..])
                    .ok_or_else(|| format!("`{s}`: name the control in quotes"))?;
                let control = locate(session, &target)?;
                if control["enabled"] == false {
                    return Err(format!("{} is disabled", target.describe()));
                }
                let at = centre(&control)?;
                session.input(json!([{"t": "click", "x": at.0, "y": at.1}]))
            }
            s if s.ends_with(" is on screen") || s.ends_with(" is not on screen") => {
                let present = s.ends_with(" is on screen");
                let text = s
                    .trim_end_matches(" is not on screen")
                    .trim_end_matches(" is on screen");
                let target = Target::parse(text)
                    .ok_or_else(|| format!("`{s}`: name the control in quotes"))?;
                match (present, on_screen(session, &target)?) {
                    (true, false) => Err(format!("no {} on screen", target.describe())),
                    (false, true) => Err(format!("{} is on screen", target.describe())),
                    _ => Ok(()),
                }
            }
            "I press Ctrl+Z" => session.input(json!([{"t": "key", "key": "Z", "ctrl": true}])),
            "I press Ctrl+A" => session.input(json!([{"t": "key", "key": "A", "ctrl": true}])),
            "I remember where the images are" => {
                self.remembered_images = images(&state)?
                    .iter()
                    .map(|image| {
                        Ok((
                            image["id"].as_u64().ok_or("an image without an id")?,
                            image["x_mm"].as_f64().ok_or("an image without x_mm")?,
                            image["y_mm"].as_f64().ok_or("an image without y_mm")?,
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(())
            }
            "both images have moved" => {
                let remembered = &self.remembered_images;
                if remembered.len() != 2 {
                    return Err(format!("remembered {} images, not two", remembered.len()));
                }
                for (id, x, y) in remembered {
                    let now = images(&state)?
                        .iter()
                        .find(|image| image["id"] == json!(id))
                        .ok_or_else(|| format!("image {id} is gone"))?;
                    if now["x_mm"] == json!(x) && now["y_mm"] == json!(y) {
                        return Err(format!("image {id} is still at ({x}, {y})"));
                    }
                }
                Ok(())
            }
            "both images are back where they were" => {
                for (id, x, y) in &self.remembered_images {
                    let now = images(&state)?
                        .iter()
                        .find(|image| image["id"] == json!(id))
                        .ok_or_else(|| format!("image {id} is gone"))?;
                    if now["x_mm"] != json!(x) || now["y_mm"] != json!(y) {
                        return Err(format!(
                            "image {id} is at ({}, {}), not ({x}, {y})",
                            now["x_mm"], now["y_mm"]
                        ));
                    }
                }
                Ok(())
            }
            s if s.starts_with("I drag the bottom-right handle by ") => {
                let by = numbers(&s["I drag the bottom-right handle by ".len()..]);
                let [dx, dy] = by.as_slice() else {
                    return Err(format!("`{s}` needs two numbers"));
                };
                drag(session, corner(image(&state)?, 2)?, (*dx, *dy))
            }
            s if s.starts_with("I drag the image by ") => {
                let by = numbers(&s["I drag the image by ".len()..]);
                let [dx, dy] = by.as_slice() else {
                    return Err(format!("`{s}` needs two numbers"));
                };
                drag(session, inside(image(&state)?)?, (*dx, *dy))
            }
            s if s.starts_with("I drag the rotate knob by ") => {
                let by = numbers(&s["I drag the rotate knob by ".len()..]);
                let [dx, dy] = by.as_slice() else {
                    return Err(format!("`{s}` needs two numbers"));
                };
                let knob = session.call(
                    "ui.find",
                    json!({"name": "Rotate", "role": "Button", "within": "Image box"}),
                )?;
                drag(session, centre(&knob)?, (*dx, *dy))
            }
            "the image is turned" => {
                let turned = image(&state)?["rotation_deg"].as_f64().unwrap_or(0.0);
                if turned.abs() > 1.0 {
                    Ok(())
                } else {
                    Err(format!("the image turned {turned} degrees"))
                }
            }
            other => Err(format!("no step matches `{other}`")),
        }
    }
}
