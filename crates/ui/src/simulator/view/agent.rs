//! What an agent does with a simulator tab (`simulator_*` tools): look at the
//! screen, touch it, type, press. Points are pixels of the screenshot it was
//! given, whose size follows from the screen's alone ([`shot_size`]).

use base64::Engine as _;
use gpui::{AsyncApp, Entity};
use serde_json::{Value, json};

use super::*;

/// The screenshot's longer side at most: text stays readable, and no model
/// shrinks the picture further, which would shift the points it reads off.
const LONG_SIDE: u32 = 1200;
/// Between an action and the look at what it did.
const SETTLE: Duration = Duration::from_millis(700);
const TAP: Duration = Duration::from_millis(60);
const HOLD: Duration = Duration::from_millis(800);
/// Between typed characters, so that none is lost.
const STROKE: Duration = Duration::from_millis(15);

type At = (f64, f64);

#[derive(Debug, PartialEq)]
enum Act {
    /// At a point, this many times, this long each.
    Tap(At, u8, Duration),
    Swipe(At, At),
    Type(String),
    Button(Button),
    /// Held down in order, let go in reverse.
    Keys(Vec<u32>),
    Rotate,
    TakeControl,
}

pub fn list() -> Result<Vec<Device>, String> {
    device::list(&developer_dir()?)
}

impl SimulatorSurface {
    /// The device this tab shows or starts.
    pub fn device(&self) -> Option<&Device> {
        match &self.stage {
            Stage::Choosing => None,
            Stage::Starting(device) | Stage::Live(device, _) => Some(device),
        }
    }

    pub fn show(&mut self, device: Device, cx: &mut Context<Self>) {
        if self.device().is_none_or(|shown| shown.udid != device.udid) {
            self.open(device, cx);
        }
    }

    /// Whether the screen is there yet; an error if it won't be.
    pub fn ready(&self) -> Result<bool, String> {
        match &self.stage {
            Stage::Live(..) => Ok(true),
            Stage::Starting(_) => Ok(false),
            Stage::Choosing => Err(self
                .notice
                .clone()
                .unwrap_or_else(|| "The tab shows no simulator: simulator_open opens one.".into())),
        }
    }

    /// Presses the keys down in order, and lets go in reverse.
    fn stroke(&self, keys: &[u32]) {
        if let Some(screen) = self.screen() {
            keys.iter().for_each(|key| screen.key(*key, true));
            keys.iter().rev().for_each(|key| screen.key(*key, false));
        }
    }

    fn pixels(&mut self) -> Result<(u32, u32, Vec<u8>), String> {
        match (self.ready()?, &mut self.stage) {
            (true, Stage::Live(_, screen)) => {
                screen.pixels()?.ok_or_else(|| "The simulator was shut down.".into())
            }
            _ => Err("The simulator is still starting: call simulator_open again to wait for it.".into()),
        }
    }
}

/// The screen as the agent sees it, with what it should know beside it.
pub async fn screenshot(surface: &Entity<SimulatorSurface>, cx: &mut AsyncApp) -> Result<Value, String> {
    let ((width, height, pixels), name, notice) = surface.update(cx, |this, _| {
        let pixels = this.pixels()?;
        let name = this.device().map(|device| device.name.clone());
        let taken = this.taken.then(|| TAKEN.to_string());
        Ok::<_, String>((pixels, name, taken.or(this.notice.clone())))
    })?;
    let (w, h) = shot_size(width, height);
    let png = cx
        .background_spawn(async move {
            let full = image::RgbaImage::from_raw(width, height, pixels).ok_or("the screen has no picture")?;
            let shot = image::imageops::resize(&full, w, h, image::imageops::FilterType::Triangle);
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::from(shot)
                .into_rgb8()
                .write_to(&mut png, image::ImageFormat::Png)
                .map_err(|e| format!("couldn't make the screenshot: {e}"))?;
            Ok::<_, String>(base64::engine::general_purpose::STANDARD.encode(png.into_inner()))
        })
        .await?;
    let mut shot = json!({
        "$image": { "data": png, "mimeType": "image/png" },
        "device": name,
        "width": w,
        "height": h,
    });
    if let Some(notice) = notice {
        shot["note"] = json!(notice);
    }
    Ok(shot)
}

const TAKEN: &str = "Xcode's DeviceHub took this simulator's input: keys and Lock don't reach it from here, and touches may not. The action `take_control` gets it back; the simulator's open apps close.";

/// Does what `request` says, and looks.
pub async fn act(
    surface: &Entity<SimulatorSurface>,
    request: &Value,
    cx: &mut AsyncApp,
) -> Result<Value, String> {
    let act = surface.update(cx, |this, _| {
        let (width, height, _) = this.pixels()?;
        let act = parse(request, shot_size(width, height))?;
        if this.taken && matches!(act, Act::Type(_) | Act::Keys(_) | Act::Button(Button::Lock)) {
            return Err(TAKEN.to_string());
        }
        Ok(act)
    })?;
    let wait = |cx: &mut AsyncApp, time| cx.background_executor().timer(time);
    match act {
        Act::Tap(at, times, held) => {
            for _ in 0..times {
                surface.update(cx, |this, _| this.touch(Phase::Down, at));
                wait(cx, held).await;
                surface.update(cx, |this, _| this.touch(Phase::Up, at));
                wait(cx, TAP).await;
            }
        }
        Act::Swipe(from, to) => surface.update(cx, |this, _| {
            if let Some(screen) = this.screen() {
                screen.swipe(from, to);
            }
        }),
        // By the clipboard only what a US keyboard can't type.
        Act::Type(text) => match text.chars().map(device::typing_key).collect::<Option<Vec<_>>>() {
            Some(keys) => {
                for (shift, key) in keys {
                    let shift = shift.then_some(device::MODIFIERS[1]);
                    surface.update(cx, |this, _| this.stroke(&Vec::from_iter(shift.into_iter().chain([key]))));
                    wait(cx, STROKE).await;
                }
            }
            None => surface.update(cx, |this, cx| this.enter(text, cx)).await?,
        },
        Act::Button(button) => surface.update(cx, |this, _| {
            if let Some(screen) = this.screen() {
                screen.press(button);
            }
        }),
        Act::Keys(keys) => surface.update(cx, |this, _| this.stroke(&keys)),
        Act::Rotate => surface.update(cx, |this, cx| this.rotate(cx)),
        Act::TakeControl => surface.update(cx, |this, cx| this.take_control(cx)).await?,
    }
    wait(cx, SETTLE).await;
    screenshot(surface, cx).await
}

fn shot_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (f64::from(LONG_SIDE) / f64::from(width.max(height).max(1))).min(1.0);
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (side(width), side(height))
}

fn parse(request: &Value, (width, height): (u32, u32)) -> Result<Act, String> {
    let action = request["action"].as_str().unwrap_or_default();
    let point = |x: &str, y: &str| {
        let on = |key: &str, side: u32| match request[key].as_f64() {
            Some(v) if (0.0..=f64::from(side)).contains(&v) => Ok(v / f64::from(side)),
            Some(v) => Err(format!("{key} {v} is off the screen, which is {width} × {height}")),
            None => Err(format!("{action} needs {key}")),
        };
        Ok::<At, String>((on(x, width)?, on(y, height)?))
    };
    let text = |key: &str| match request[key].as_str() {
        Some(text) if !text.is_empty() => Ok(text),
        _ => Err(format!("{action} needs {key}")),
    };
    Ok(match action {
        "tap" => Act::Tap(point("x", "y")?, 1, TAP),
        "double_tap" => Act::Tap(point("x", "y")?, 2, TAP),
        "long_press" => Act::Tap(point("x", "y")?, 1, HOLD),
        "swipe" => Act::Swipe(point("x", "y")?, point("to_x", "to_y")?),
        "type" => Act::Type(text("text")?.into()),
        "press" => match text("key")?.to_lowercase().as_str() {
            "home" => Act::Button(Button::Home),
            "lock" => Act::Button(Button::Lock),
            key => Act::Keys(chord(key).ok_or_else(|| format!("unknown key {key:?}"))?),
        },
        "rotate" => Act::Rotate,
        "take_control" => Act::TakeControl,
        other => return Err(format!("unknown action {other:?}")),
    })
}

/// `enter`, `cmd+a`, `shift+tab`: the keys to hold, the modifiers first.
fn chord(key: &str) -> Option<Vec<u32>> {
    let (modifiers, key) = match key.rsplit_once('+') {
        Some((modifiers, key)) if !key.is_empty() => (modifiers, key),
        _ => ("", key),
    };
    let mut keys = Vec::new();
    for name in modifiers.split('+').filter(|name| !name.is_empty()) {
        keys.push(device::MODIFIERS[match name {
            "ctrl" | "control" => 0,
            "shift" => 1,
            "alt" | "option" => 2,
            "cmd" | "command" | "meta" => 3,
            _ => return None,
        }]);
    }
    keys.push(device::key_usage(match key {
        "return" => "enter",
        "esc" => "escape",
        key => key.strip_prefix("arrow").unwrap_or(key),
    })?);
    Some(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_become_actions_at_the_screenshots_points() {
        let size = shot_size(1206, 2622);
        assert_eq!(size, (552, 1200));
        assert_eq!(shot_size(750, 1000), (750, 1000));
        let act = |request| parse(&request, size);
        assert_eq!(
            act(json!({"action": "tap", "x": 276, "y": 300})),
            Ok(Act::Tap((0.5, 0.25), 1, TAP))
        );
        assert_eq!(
            act(json!({"action": "swipe", "x": 276, "y": 900, "to_x": 276, "to_y": 300})),
            Ok(Act::Swipe((0.5, 0.75), (0.5, 0.25)))
        );
        assert!(act(json!({"action": "tap", "x": 900, "y": 10})).unwrap_err().contains("552 × 1200"));
        assert!(act(json!({"action": "tap", "x": 1})).is_err());
        assert!(act(json!({"action": "type"})).is_err());
        assert_eq!(act(json!({"action": "press", "key": "Home"})), Ok(Act::Button(Button::Home)));
        assert_eq!(act(json!({"action": "press", "key": "cmd+a"})), Ok(Act::Keys(vec![0xe3, 0x04])));
        assert_eq!(act(json!({"action": "press", "key": "ArrowUp"})), Ok(Act::Keys(vec![0x52])));
        assert!(act(json!({"action": "press", "key": "hyper+a"})).is_err());
        let typed = ["a", "A", "1", "!", " ", "\n", "?", "é", "ж"].map(|c| device::typing_key(c.chars().next().unwrap()));
        assert_eq!(typed[..4], [Some((false, 0x04)), Some((true, 0x04)), Some((false, 0x1e)), Some((true, 0x1e))]);
        assert_eq!(typed[4..], [Some((false, 0x2c)), Some((false, 0x28)), Some((true, 0x38)), None, None]);
        assert!(act(json!({"action": "fly"})).is_err());
    }
}
