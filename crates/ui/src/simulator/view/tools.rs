//! The device's tools: apps, looks, place, permissions and notifications, all
//! through `simctl`.

use std::path::Path;

use gpui::{ClipboardItem, Entity, Image, ImageFormat};
use serde_json::json;

use super::*;
use crate::{
    composer::{ComposerInput, ComposerInputEvent},
    settings::widgets::{self, ActionTone, SelectOption, SelectState},
    toast,
};
use device::{Access, Looks};

/// From this width of the tab on, the panel stands beside the device.
pub(super) const BESIDE: f32 = 640.0;
const WIDTH: f32 = 264.0;

pub(super) const TEXT_SIZES: [(&str, &str); 4] = [
    ("Small", "small"),
    ("Default", "large"),
    ("Large", "extra-extra-large"),
    ("Extra large", "accessibility-large"),
];

const PLACES: [(&str, &str); 6] = [
    ("Not set", ""),
    ("San Francisco", "37.7749,-122.4194"),
    ("New York", "40.7128,-74.0060"),
    ("London", "51.5074,-0.1278"),
    ("Stockholm", "59.3293,18.0686"),
    ("Tokyo", "35.6762,139.6503"),
];

/// What `simctl privacy` can allow.
const SERVICES: [(&str, &str); 12] = [
    ("Everything", "all"),
    ("Photos", "photos"),
    ("Add photos", "photos-add"),
    ("Location", "location"),
    ("Location, always", "location-always"),
    ("Contacts", "contacts"),
    ("Calendar", "calendar"),
    ("Reminders", "reminders"),
    ("Microphone", "microphone"),
    ("Media library", "media-library"),
    ("Motion", "motion"),
    ("Siri", "siri"),
];

/// The panel's dropdowns.
const APP: usize = 0;
const TEXT: usize = 1;
const PLACE: usize = 2;
const SERVICE: usize = 3;

pub(super) struct Tools {
    pub open: bool,
    /// `None` until the device has told.
    pub looks: Option<Looks>,
    apps: Vec<device::App>,
    /// The chosen app, by its id.
    app: Option<String>,
    /// Chosen among [`PLACES`]; `None` for a place typed in.
    place: Option<usize>,
    service: usize,
    menus: [SelectState; 4],
    url: Entity<ComposerInput>,
    spot: Entity<ComposerInput>,
    title: Entity<ComposerInput>,
    message: Entity<ComposerInput>,
    _submits: [Subscription; 3],
}

impl Tools {
    pub fn new(cx: &mut Context<SimulatorSurface>) -> Tools {
        let mut input = |placeholder: &'static str| {
            cx.new(|cx| ComposerInput::new(placeholder, cx).with_single_line().with_tab_stop().with_text_metrics(12.5, 18.0))
        };
        let [url, spot, title, message] =
            ["myapp://path or https://…", "Latitude, longitude", "Title", "Message"].map(&mut input);
        let mut submit = |input: &Entity<ComposerInput>, run: fn(&mut SimulatorSurface, &mut Context<SimulatorSurface>)| {
            cx.subscribe(input, move |this, _, event, cx| {
                if matches!(event, ComposerInputEvent::Submitted) {
                    run(this, cx)
                }
            })
        };
        let submits = [
            submit(&url, SimulatorSurface::open_url),
            submit(&spot, SimulatorSurface::go_to_spot),
            submit(&message, SimulatorSurface::notify_app),
        ];
        Tools {
            open: false,
            looks: None,
            apps: Vec::new(),
            app: None,
            place: Some(0),
            service: 0,
            menus: Default::default(),
            url,
            spot,
            title,
            message,
            _submits: submits,
        }
    }
}

/// "59.33, 18.07" as `simctl location` takes it.
fn coordinates(text: &str) -> Option<String> {
    let (lat, lon) = text.split_once(',')?;
    let within = |text: &str, most: f64| text.trim().parse::<f64>().ok().filter(|v| v.abs() <= most);
    Some(format!("{},{}", within(lat, 90.0)?, within(lon, 180.0)?))
}

/// A typed address; one without a scheme is a web page's.
fn address(text: &str) -> Option<String> {
    let text = text.trim();
    let scheme = text.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            // "localhost:3000" has a port, not a scheme.
            && !rest.starts_with(|c: char| c.is_ascii_digit())
    });
    match text {
        "" => None,
        _ if scheme => Some(text.into()),
        _ if text.starts_with("localhost") => Some(format!("http://{text}")),
        _ => Some(format!("https://{text}")),
    }
}

/// The errors one meets by using the tools, in words that say what to do.
fn plain(error: String) -> String {
    if error.contains("LSApplicationWorkspaceErrorDomain error 115") {
        "The device is locked. Unlock it, then try again.".into()
    } else if error.contains("Source is not authorized") {
        "The app isn't allowed to send notifications. Open it and allow them first.".into()
    } else {
        error
    }
}

impl SimulatorSurface {
    /// Runs `job` on the shown device off the main thread; says `done`, or what
    /// went wrong, and then how the device looks by its own account.
    pub(super) fn command(
        &mut self,
        done: Option<&'static str>,
        job: impl FnOnce(&Path, &str) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(udid) = self.live_device().map(|device| device.udid.clone()) else {
            return;
        };
        let ran = cx.background_spawn(async move { job(&developer_dir()?, &udid) });
        cx.spawn(async move |this, cx| {
            let ran = ran.await;
            let _ = this.update(cx, |this, cx| match (ran, done) {
                (Err(error), _) => {
                    toast::error(cx, plain(error));
                    this.load_tools(cx);
                }
                (Ok(()), Some(done)) => toast::success(cx, done),
                (Ok(()), None) => {}
            });
        })
        .detach();
    }

    /// Asks the device how it looks, and for its apps once the panel shows them.
    pub(super) fn load_tools(&mut self, cx: &mut Context<Self>) {
        let Some(udid) = self.live_device().map(|device| device.udid.clone()) else {
            return;
        };
        let open = self.tools.open;
        let told = cx.background_spawn({
            let udid = udid.clone();
            async move {
                let dir = developer_dir()?;
                let apps = if open { device::apps(&dir, &udid)? } else { Vec::new() };
                Ok::<_, String>((device::looks(&dir, &udid)?, apps))
            }
        });
        cx.spawn(async move |this, cx| {
            let told = told.await;
            let _ = this.update(cx, |this, cx| {
                if this.live_device().is_none_or(|device| device.udid != udid) {
                    return;
                }
                match told {
                    Ok((looks, apps)) => {
                        this.tools.looks = Some(looks);
                        if open {
                            let gone = |id: &String| !apps.iter().any(|app| app.id == *id);
                            if this.tools.app.as_ref().is_none_or(gone) {
                                this.tools.app = apps.first().map(|app| app.id.clone());
                            }
                            this.tools.apps = apps;
                        }
                    }
                    Err(error) => toast::error(cx, error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_tools(&mut self, cx: &mut Context<Self>) {
        self.tools.open = !self.tools.open;
        if self.tools.open {
            self.load_tools(cx);
        }
        cx.notify();
    }

    pub(super) fn set_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        self.tools.looks.get_or_insert_default().dark = dark;
        let value = if dark { "dark" } else { "light" };
        self.command(None, move |dir, udid| device::simctl(dir, udid, "ui", &["appearance", value], None).map(drop), cx);
        cx.notify();
    }

    pub(super) fn set_text_size(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.tools.looks.get_or_insert_default().text = text.into();
        self.command(None, move |dir, udid| device::simctl(dir, udid, "ui", &["content_size", text], None).map(drop), cx);
        cx.notify();
    }

    fn set_access(&mut self, ix: usize, on: bool, cx: &mut Context<Self>) {
        self.tools.looks.get_or_insert_default().access[ix] = on;
        let (access, _) = Access::ALL[ix];
        self.command(None, move |dir, udid| device::set_access(dir, udid, access, on), cx);
        cx.notify();
    }

    fn open_url(&mut self, cx: &mut Context<Self>) {
        let Some(url) = address(self.tools.url.read(cx).text()) else {
            return;
        };
        self.command(None, move |dir, udid| device::simctl(dir, udid, "openurl", &[&url], None).map(drop), cx);
    }

    fn go_to(&mut self, spot: String, cx: &mut Context<Self>) {
        self.command(
            None,
            move |dir, udid| {
                let args: &[&str] = if spot.is_empty() { &["clear"] } else { &["set", &spot] };
                device::simctl(dir, udid, "location", args, None).map(drop)
            },
            cx,
        );
        cx.notify();
    }

    fn go_to_spot(&mut self, cx: &mut Context<Self>) {
        match coordinates(self.tools.spot.read(cx).text()) {
            Some(spot) => {
                self.tools.place = None;
                self.go_to(spot, cx);
            }
            None => toast::error(cx, "A place is a latitude and a longitude, like 59.33, 18.07."),
        }
    }

    /// Runs `job` with the chosen app's id.
    fn with_app(
        &mut self,
        done: Option<&'static str>,
        job: impl FnOnce(&Path, &str, &str) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if let Some(app) = self.tools.app.clone() {
            self.command(done, move |dir, udid| job(dir, udid, &app), cx);
        }
    }

    fn notify_app(&mut self, cx: &mut Context<Self>) {
        let [title, body] = [&self.tools.title, &self.tools.message].map(|input| input.read(cx).text().trim().to_string());
        if title.is_empty() && body.is_empty() {
            return toast::error(cx, "A notification needs a title or a message.");
        }
        let push = json!({"aps": {"alert": {"title": title, "body": body}, "sound": "default"}}).to_string();
        self.with_app(
            Some("Notification sent"),
            move |dir, udid, app| device::simctl(dir, udid, "push", &[app, "-"], Some(&push)).map(drop),
            cx,
        );
    }

    /// The screen as a PNG, made off the main thread.
    fn shot(&self, cx: &mut Context<Self>) -> Task<Result<Vec<u8>, String>> {
        let pixels = self.pixels();
        cx.background_spawn(async move {
            let (width, height, pixels) = pixels?;
            agent::png(image::RgbaImage::from_raw(width, height, pixels).ok_or("The screen has no picture.")?)
        })
    }

    pub(super) fn copy_screenshot(&mut self, cx: &mut Context<Self>) {
        let shot = self.shot(cx);
        cx.spawn(async move |_, cx| {
            let shot = shot.await;
            cx.update(|cx| match shot {
                Ok(png) => {
                    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, png)));
                    toast::success(cx, "Screenshot copied");
                }
                Err(error) => toast::error(cx, error),
            })
        })
        .detach();
    }

    /// To the desktop, where Simulator.app puts them.
    pub(super) fn save_screenshot(&mut self, cx: &mut Context<Self>) {
        let shot = self.shot(cx);
        let name = self.title().replace(['/', ':'], "-");
        let name = format!("{name} {}.png", chrono::Local::now().format("%Y-%m-%d at %H.%M.%S"));
        let saved = cx.background_spawn(async move {
            let home = std::env::var_os("HOME").ok_or("There is no home folder.")?;
            let path = PathBuf::from(home).join("Desktop").join(name);
            std::fs::write(&path, shot.await?).map_err(|e| format!("Couldn't save the screenshot: {e}"))?;
            Ok::<_, String>(path)
        });
        cx.spawn(async move |_, cx| {
            let saved = saved.await;
            cx.update(|cx| match saved {
                Ok(path) => toast::show_with_action(
                    cx,
                    toast::ToastKind::Success,
                    "Screenshot saved to the desktop",
                    "Show",
                    move |_, cx| cx.reveal_path(&path),
                ),
                Err(error) => toast::error(cx, error),
            })
        })
        .detach();
    }

    pub(super) fn tools_panel(&self, beside: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tools = &self.tools;
        let looks = tools.looks.clone().unwrap_or_default();
        let heading = |label: &'static str| {
            div()
                .pt(px(14.0))
                .pb(px(6.0))
                .text_size(crate::typography::ui_rems(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .child(label)
        };
        let row = || {
            div().w_full().min_h(px(34.0)).flex().items_center().gap(px(6.0)).text_size(crate::typography::ui_rems(12.5))
        };
        let label = |label: &'static str| div().flex_1().min_w_0().truncate().text_color(theme.text).child(label);
        let field = |input: &Entity<ComposerInput>| {
            popover::dialog_field(input.clone().into_any_element()).flex_1().min_w_0().px(px(9.0)).py(px(6.0))
        };
        let action = |id: &'static str, label: &'static str| {
            widgets::text_action(theme, ActionTone::Filled, label)
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::Button)
                .aria_label(label)
                .flex_none()
                .justify_center()
        };
        let select = |ix: usize, id: &'static str, label: &'static str| {
            widgets::select(id, label, theme, move |this: &mut Self| &mut this.tools.menus[ix]).in_dialog()
        };
        let options = |names: &[(&'static str, &'static str)]| {
            names.iter().map(|(name, _)| SelectOption::new(*name)).collect::<Vec<_>>()
        };
        let switch = |id: &'static str, name: &'static str, on: bool| {
            row()
                .id(id)
                .debug_selector(move || id.into())
                .cursor_pointer()
                .role(gpui::Role::Switch)
                .aria_label(name)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .child(label(name))
                .child(widgets::toggle_switch(theme, on, id))
        };
        let wide = if beside { WIDTH } else { f32::from(self.width) } - 29.0;

        let app = tools.apps.iter().position(|app| Some(&app.id) == tools.app.as_ref()).unwrap_or(0);
        let apps = tools.apps.iter().map(|app| SelectOption::new(app.name.clone()));
        let size = TEXT_SIZES.iter().position(|(_, size)| *size == looks.text);
        let mut sizes = options(&TEXT_SIZES);
        // A size between ours, set in the device's own settings.
        sizes.extend(size.is_none().then(|| SelectOption::new("Other")));
        let mut places = options(&PLACES);
        places.extend(tools.place.is_none().then(|| SelectOption::new("Typed in")));

        let privacy = |button: gpui::Stateful<gpui::Div>, verb: &'static str, done: &'static str, cx: &mut Context<Self>| {
            button.flex_1().on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                let (_, service) = SERVICES[this.tools.service];
                this.with_app(
                    Some(done),
                    move |dir, udid, app| device::simctl(dir, udid, "privacy", &[verb, service, app], None).map(drop),
                    cx,
                );
            }))
        };

        let panel = div()
            .flex()
            .flex_col()
            .px(px(14.0))
            .pb(px(14.0))
            .child(heading("App"))
            .child(row().child(
                select(APP, "simulator-app", "App")
                    .options(apps, app)
                    .width(wide)
                    .on_select(|this, ix, _, cx| {
                        this.tools.app = this.tools.apps.get(ix).map(|app| app.id.clone());
                        cx.notify();
                    })
                    .render(&tools.menus[APP], cx),
            ))
            .child(
                row()
                    .child(action("simulator-app-open", "Open").flex_1().on_click(cx.listener(|this, _, _, cx| {
                        this.with_app(None, |dir, udid, app| device::simctl(dir, udid, "launch", &[app], None).map(drop), cx)
                    })))
                    .child(action("simulator-app-restart", "Restart").flex_1().on_click(cx.listener(|this, _, _, cx| {
                        this.with_app(
                            None,
                            |dir, udid, app| {
                                // It may not be running.
                                let _ = device::simctl(dir, udid, "terminate", &[app], None);
                                device::simctl(dir, udid, "launch", &[app], None).map(drop)
                            },
                            cx,
                        )
                    })))
                    .child(action("simulator-app-quit", "Quit").flex_1().on_click(cx.listener(|this, _, _, cx| {
                        this.with_app(None, |dir, udid, app| device::simctl(dir, udid, "terminate", &[app], None).map(drop), cx)
                    }))),
            )
            .child(
                row().child(field(&tools.url)).child(
                    action("simulator-url-open", "Open URL").on_click(cx.listener(|this, _, _, cx| this.open_url(cx))),
                ),
            )
            .child(heading("Display"))
            .child(
                switch("simulator-dark", "Dark appearance", looks.dark)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_dark(!looks.dark, cx))),
            )
            .child(
                row().child(label("Text size")).child(
                    select(TEXT, "simulator-text-size", "Text size")
                        .options(sizes, size.unwrap_or(TEXT_SIZES.len()))
                        .width(118.0)
                        .on_select(|this, ix, _, cx| {
                            if let Some((_, size)) = TEXT_SIZES.get(ix) {
                                this.set_text_size(size, cx);
                            }
                        })
                        .render(&tools.menus[TEXT], cx),
                ),
            )
            .children(Access::ALL.iter().enumerate().map(|(ix, (_, name))| {
                let on = looks.access[ix];
                switch(name, name, on).on_click(cx.listener(move |this, _, _, cx| this.set_access(ix, !on, cx)))
            }))
            .child(heading("Location"))
            .child(row().child(
                select(PLACE, "simulator-place", "Location")
                    .options(places, tools.place.unwrap_or(PLACES.len()))
                    .width(wide)
                    .on_select(|this, ix, _, cx| {
                        if let Some((_, spot)) = PLACES.get(ix) {
                            this.tools.place = Some(ix);
                            this.go_to((*spot).into(), cx);
                        }
                    })
                    .render(&tools.menus[PLACE], cx),
            ))
            .child(
                row().child(field(&tools.spot)).child(
                    action("simulator-spot-set", "Set").on_click(cx.listener(|this, _, _, cx| this.go_to_spot(cx))),
                ),
            )
            .child(heading("Permissions of the app"))
            .child(row().child(
                select(SERVICE, "simulator-service", "Permission")
                    .options(options(&SERVICES), tools.service)
                    .width(wide)
                    .on_select(|this, ix, _, cx| {
                        this.tools.service = ix;
                        cx.notify();
                    })
                    .render(&tools.menus[SERVICE], cx),
            ))
            .child(
                row()
                    .child(privacy(action("simulator-allow", "Allow"), "grant", "Allowed", cx))
                    .child(privacy(action("simulator-deny", "Deny"), "revoke", "Denied", cx))
                    .child(privacy(action("simulator-ask", "Ask again"), "reset", "The app will ask again", cx)),
            )
            .child(heading("Notification to the app"))
            .child(row().child(field(&tools.title)))
            .child(
                row().child(field(&tools.message)).child(
                    action("simulator-push", "Send").on_click(cx.listener(|this, _, _, cx| this.notify_app(cx))),
                ),
            );
        div()
            .id("simulator-tools-panel")
            .flex_none()
            .overflow_y_scroll()
            .border_color(theme.border)
            .map(|el| match beside {
                true => el.h_full().w(px(WIDTH)).border_l_1(),
                false => el.w_full().h(gpui::relative(0.45)).border_t_1(),
            })
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_places_and_addresses_are_understood() {
        assert_eq!(coordinates(" 59.33, 18.07").as_deref(), Some("59.33,18.07"));
        assert_eq!(coordinates("-33,-70.5").as_deref(), Some("-33,-70.5"));
        for bad in ["", "59", "91,0", "0,181", "a,b", "NaN,0"] {
            assert_eq!(coordinates(bad), None, "{bad}");
        }
        let open = |text| address(text).unwrap();
        assert_eq!(open("myapp://a/b"), "myapp://a/b");
        assert_eq!(open("mailto:a@b.c"), "mailto:a@b.c");
        assert_eq!(open("example.com/x"), "https://example.com/x");
        assert_eq!(open("localhost:3000"), "http://localhost:3000");
        assert_eq!(open("example.com:8080"), "https://example.com:8080");
        assert_eq!(address("  "), None);
    }
}
