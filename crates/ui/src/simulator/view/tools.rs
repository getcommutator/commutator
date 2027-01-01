//! The device's tools: apps, looks, place, permissions and notifications, all
//! through `simctl`.

use std::path::Path;

use gpui::{ClipboardItem, Entity, Image, ImageFormat};
use serde_json::json;

use super::*;
use crate::{
    composer::{ComposerInput, ComposerInputEvent},
    settings::widgets::{self, ActionTone, SelectOption, SelectState},
    theme::Appearance,
    toast,
};
use device::{Access, Answer, Answers, Looks, PERMISSIONS};

/// From this width of the tab on, the panel stands beside the device.
pub(super) const BESIDE: f32 = 640.0;
const WIDTH: f32 = 308.0;

const TEXT_SIZES: [(&str, &str); 12] = [
    ("Extra small", "extra-small"),
    ("Small", "small"),
    ("Medium", "medium"),
    ("Default", "large"),
    ("Large", "extra-large"),
    ("Extra large", "extra-extra-large"),
    ("Largest", "extra-extra-extra-large"),
    ("Accessibility 1", "accessibility-medium"),
    ("Accessibility 2", "accessibility-large"),
    ("Accessibility 3", "accessibility-extra-large"),
    ("Accessibility 4", "accessibility-extra-extra-large"),
    ("Accessibility 5", "accessibility-extra-extra-extra-large"),
];

const PLACES: [(&str, &str); 6] = [
    ("None", ""),
    ("San Francisco", "37.7749,-122.4194"),
    ("New York", "40.7128,-74.0060"),
    ("London", "51.5074,-0.1278"),
    ("Stockholm", "59.3293,18.0686"),
    ("Tokyo", "35.6762,139.6503"),
];

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    App,
    Device,
}

pub(super) struct Tools {
    pub open: bool,
    tab: Tab,
    /// `None` until the device has told.
    pub looks: Option<Looks>,
    apps: Vec<device::App>,
    /// The chosen app, by its id.
    app: Option<String>,
    /// The ids of those that run.
    running: Vec<String>,
    /// What the chosen app may use; `None` until known.
    answers: Option<Answers>,
    /// Chosen here among [`PLACES`]: the device doesn't tell where it is.
    place: Option<usize>,
    menu: SelectState,
    /// What the device is asked and told, one after another: two at once might
    /// end the wrong way round.
    queue: Task<()>,
    /// How many commands there have been.
    sent: usize,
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
            tab: Tab::App,
            looks: None,
            apps: Vec::new(),
            app: None,
            running: Vec::new(),
            answers: None,
            place: None,
            menu: SelectState::default(),
            queue: Task::ready(()),
            sent: 0,
            url,
            spot,
            title,
            message,
            _submits: submits,
        }
    }

    /// Nothing is known of another device, and nothing more asked of this one.
    pub fn forget(&mut self) {
        self.looks = None;
        self.apps = Vec::new();
        self.app = None;
        self.running = Vec::new();
        self.answers = None;
        self.place = None;
        self.queue = Task::ready(());
    }

    fn busy(&self) -> bool {
        !self.queue.is_ready()
    }
}

/// The text size `by` steps from the one at `ix`, if there is one.
fn text_size_by(ix: usize, by: isize) -> Option<&'static str> {
    TEXT_SIZES.get(ix.checked_add_signed(by)?).map(|(_, size)| *size)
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
        self.tools.sent += 1;
        self.ask(
            move || job(&developer_dir()?, &udid),
            move |this, ran, cx| match ran {
                Err(error) => {
                    toast::error(cx, plain(error));
                    this.load_tools(cx);
                }
                Ok(()) => {
                    if let Some(done) = done {
                        toast::success(cx, done);
                    }
                    this.load_app(cx);
                }
            },
            cx,
        );
    }

    /// Runs `job` off the main thread once all before it are done, and has
    /// `then` see what came of it.
    fn ask<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let before = std::mem::replace(&mut self.tools.queue, Task::ready(()));
        self.tools.queue = cx.spawn(async move |this, cx| {
            before.await;
            let told = cx.background_spawn(async move { job() }).await;
            let _ = this.update(cx, |this, cx| {
                then(this, told, cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Asks the device how it looks, and for its apps once the panel shows them.
    pub(super) fn load_tools(&mut self, cx: &mut Context<Self>) {
        let Some(udid) = self.live_device().map(|device| device.udid.clone()) else {
            return;
        };
        let (open, sent) = (self.tools.open, self.tools.sent);
        let job = move || {
            let dir = developer_dir()?;
            // Each asks the device, which takes its time.
            std::thread::scope(|all| {
                let apps = all.spawn(|| if open { device::apps(&dir, &udid) } else { Ok(Vec::new()) });
                let running = all.spawn(|| if open { device::running(&dir, &udid) } else { Ok(Vec::new()) });
                let looks = device::looks(&dir, &udid)?;
                let gone = |_| "The simulator didn't answer.".to_string();
                Ok::<_, String>((looks, apps.join().map_err(gone)??, running.join().map_err(gone)??))
            })
        };
        self.ask(
            job,
            move |this, told, cx| match told {
                // Something was changed meanwhile, and is shown already.
                Ok(_) if this.tools.sent != sent => this.load_tools(cx),
                Ok((looks, apps, running)) => {
                    this.tools.looks = Some(looks);
                    if !open {
                        return;
                    }
                    let gone = |id: &String| !apps.iter().any(|app| app.id == *id);
                    if this.tools.app.as_ref().is_none_or(gone) {
                        // The one being worked on, most likely.
                        let app = apps.iter().min_by_key(|app| (!app.added, !running.contains(&app.id)));
                        this.tools.app = app.map(|app| app.id.clone());
                    }
                    (this.tools.apps, this.tools.running) = (apps, running);
                    this.load_app(cx);
                }
                Err(error) => toast::error(cx, error),
            },
            cx,
        );
    }

    /// Asks which apps run, and what the chosen one may use.
    fn load_app(&mut self, cx: &mut Context<Self>) {
        let (Some(device), Some(app), true) = (self.live_device(), self.tools.app.clone(), self.tools.open) else {
            return;
        };
        let udid = device.udid.clone();
        let (asked, sent) = (app.clone(), self.tools.sent);
        self.ask(
            move || Ok::<_, String>((device::running(&developer_dir()?, &udid)?, device::answers(&udid, &asked))),
            move |this, told, _| {
                // A newer command, or choice of an app, asks for itself.
                if let Ok((running, answers)) = told
                    && this.tools.sent == sent
                    && this.tools.app.as_ref() == Some(&app)
                {
                    this.tools.running = running;
                    this.tools.answers = Some(answers);
                }
            },
            cx,
        );
    }

    /// Answers for the chosen app what it may use.
    fn answer(&mut self, ix: usize, verb: &'static str, answer: Answer, cx: &mut Context<Self>) {
        self.tools.answers.get_or_insert_default()[ix] = answer;
        let service = match answer {
            Answer::Always => "location-always",
            _ => PERMISSIONS[ix].0,
        };
        self.with_app(
            None,
            move |dir, udid, app| device::simctl(dir, udid, "privacy", &[verb, service, app], None).map(drop),
            cx,
        );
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

    fn set_text_size(&mut self, text: &'static str, cx: &mut Context<Self>) {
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

    /// The panel, a card that floats on the scene: beside the device, or under
    /// it in a narrow pane.
    pub(super) fn tools_panel(&self, beside: bool, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.tools.tab;
        let header = div()
            .flex_none()
            .p(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(segments().flex_1().children([(Tab::App, "App"), (Tab::Device, "Device")].map(|(which, label)| {
                segment(theme, label, None, which == tab).on_click(cx.listener(move |this, _, _, cx| {
                    this.tools.tab = which;
                    cx.notify();
                }))
            })))
            .child(div().size(px(14.0)).flex_none().when(self.tools.busy(), |el| {
                el.child(crate::loaders::ring_spinner("simulator-tools-busy", 14.0, theme.text_muted))
            }))
            .child(
                icon_button("simulator-tools-close", "Close", icons::CLOSE, theme)
                    .tooltip(crate::tooltip::text_tooltip_left("Close"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_tools(cx))),
            );
        let content = match tab {
            Tab::App => self.app_tools(theme, cx),
            Tab::Device => self.device_tools(theme, cx),
        };
        let card = div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .rounded(px(14.0))
            .border_1()
            .border_color(crate::theme::hairline(0.08))
            .bg(crate::theme::wash(0.035))
            .child(header)
            .child(
                div().id("simulator-tools-panel").flex_1().min_h_0().overflow_y_scroll().child(content.px(px(10.0)).pb(px(14.0))),
            );
        match beside {
            true => div().flex_none().h_full().w(px(WIDTH)).py(px(8.0)).pr(px(8.0)).child(card.size_full()),
            false => div().flex_none().w_full().h(gpui::relative(0.5)).px(px(8.0)).pb(px(8.0)).child(card.size_full()),
        }
        .into_any_element()
    }

    fn app_tools(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let tools = &self.tools;
        let Some(chosen) = tools.apps.iter().position(|app| Some(&app.id) == tools.app.as_ref()) else {
            return div()
                .py(px(40.0))
                .flex()
                .justify_center()
                .text_size(crate::typography::ui_rems(12.5))
                .text_color(theme.text_muted)
                .child(if tools.busy() { "Loading apps…" } else { "There are no apps." });
        };
        let runs = |id: &String| tools.running.contains(id);
        let running = runs(&tools.apps[chosen].id);
        let apps = tools.apps.iter().map(|app| {
            let dot = if runs(&app.id) { theme.success } else { theme.text.opacity(0.18) };
            SelectOption::new(app.name.clone())
                .leading(move || div().size(px(7.0)).flex_none().rounded_full().bg(dot).into_any_element())
                .detail(if app.added { "Yours" } else { "" })
        });
        let act = |id: &'static str, label: &'static str, glyph: &'static str, enabled: bool| {
            widgets::action_button(theme, ActionTone::Filled)
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::Button)
                .aria_label(label)
                .flex_1()
                .justify_center()
                .when(!enabled, |el| el.opacity(0.4).cursor_default())
                .child(icons::icon(glyph).size(px(13.0)).text_color(theme.text_muted))
                .child(label)
        };
        let answers: Vec<_> = PERMISSIONS.iter().enumerate().map(|(ix, (service, _, name))| {
            let now = tools.answers.map(|answers| answers[ix]);
            let choices: &[(&str, &str, Answer)] = match *service {
                "location" => &[
                    ("Ask", "reset", Answer::None),
                    ("In use", "grant", Answer::Allowed),
                    ("Always", "grant", Answer::Always),
                    ("Deny", "revoke", Answer::Denied),
                ],
                _ => &[
                    ("Ask", "reset", Answer::None),
                    ("Allow", "grant", Answer::Allowed),
                    ("Deny", "revoke", Answer::Denied),
                ],
            };
            row(theme, ix == 0).pr(px(4.0)).child(label(theme, name)).child(segments().flex_none().children(choices.iter().map(
                |&(word, verb, answer)| {
                    let on = now == Some(answer);
                    segment(theme, word, None, on)
                        .id(SharedString::from(format!("simulator-{service}-{word}")))
                        .debug_selector(move || format!("simulator-{service}-{word}"))
                        .aria_label(format!("{name}: {word}"))
                        .px(px(7.0))
                        .text_size(crate::typography::ui_rems(11.0))
                        .when(on && answer == Answer::Denied, |el| el.text_color(theme.danger))
                        .on_click(cx.listener(move |this, _, _, cx| this.answer(ix, verb, answer, cx)))
                },
            )))
        }).collect();
        div()
            .flex()
            .flex_col()
            .child(
                widgets::select("simulator-app", "App", theme, |this: &mut Self| &mut this.tools.menu)
                    .in_dialog()
                    .options(apps, chosen)
                    .menu_width(if self.width > px(BESIDE) { WIDTH - 30.0 } else { f32::from(self.width) - 38.0 })
                    .on_select(|this, ix, _, cx| {
                        this.tools.app = this.tools.apps.get(ix).map(|app| app.id.clone());
                        this.tools.answers = None;
                        this.load_app(cx);
                        cx.notify();
                    })
                    .render(&tools.menu, cx)
                    .w_full(),
            )
            .child(
                div()
                    .mt(px(8.0))
                    .flex()
                    .gap(px(6.0))
                    .child(act("simulator-app-open", "Open", icons::ACTION_PLAY, true).on_click(cx.listener(|this, _, _, cx| {
                        this.with_app(None, |dir, udid, app| device::simctl(dir, udid, "launch", &[app], None).map(drop), cx)
                    })))
                    .child(act("simulator-app-restart", "Restart", icons::REFRESH, running).when(running, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| {
                            let again = |dir: &Path, udid: &str, app: &str| {
                                device::simctl(dir, udid, "launch", &["--terminate-running-process", app], None).map(drop)
                            };
                            this.with_app(None, again, cx)
                        }))
                    }))
                    .child(act("simulator-app-quit", "Quit", icons::STOP, running).when(running, |el| {
                        el.on_click(cx.listener(|this, _, _, cx| {
                            this.with_app(None, |dir, udid, app| device::simctl(dir, udid, "terminate", &[app], None).map(drop), cx)
                        }))
                    })),
            )
            .child(heading(theme, "Open a link"))
            .child(field(&tools.url).child(
                icon_button("simulator-url-open", "Open the link", icons::ARROW_RIGHT, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.open_url(cx))),
            ))
            .child(
                heading(theme, "Permissions").child(
                    div()
                        .id("simulator-reset-all")
                        .debug_selector(|| "simulator-reset-all".into())
                        .role(gpui::Role::Button)
                        .aria_label("Reset all permissions")
                        .cursor_pointer()
                        .text_color(theme.text_faint)
                        .hover(|el| el.text_color(theme.text))
                        .child("Reset all")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tools.answers = Some(Default::default());
                            this.with_app(
                                None,
                                |dir, udid, app| device::simctl(dir, udid, "privacy", &["reset", "all", app], None).map(drop),
                                cx,
                            );
                            cx.notify();
                        })),
                ),
            )
            .child(card(theme).children(answers))
            .child(heading(theme, "Send a notification"))
            .child(field(&tools.title))
            .child(field(&tools.message).mt(px(6.0)).child(
                icon_button("simulator-push", "Send", icons::LUCIDE_SEND, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.notify_app(cx))),
            ))
    }

    fn device_tools(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let tools = &self.tools;
        let told = tools.looks.is_some();
        let looks = tools.looks.clone().unwrap_or_default();
        let size = TEXT_SIZES.iter().position(|(_, size)| *size == looks.text);
        let step = |id: &'static str, label: &'static str, glyph: f32, by: isize| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .role(gpui::Role::Button)
                .aria_label(label)
                .size(px(30.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(7.0))
                .text_size(px(glyph))
                .text_color(theme.text)
                .child("A")
                .map(|el| match size.and_then(|ix| text_size_by(ix, by)) {
                    Some(_) => el.cursor_pointer().hover(|el| el.bg(crate::theme::wash(0.08))),
                    None => el.opacity(0.35),
                })
                // From the size it has by then: clicks may outrun the frames.
                .on_click(cx.listener(move |this, _, _, cx| {
                    let now = this.tools.looks.as_ref().map_or("", |looks| looks.text.as_str());
                    let now = TEXT_SIZES.iter().position(|(_, size)| *size == now);
                    if let Some(size) = now.and_then(|now| text_size_by(now, by)) {
                        this.set_text_size(size, cx);
                    }
                }))
        };
        let stops = (0..TEXT_SIZES.len()).map(|ix| {
            let (name, value) = TEXT_SIZES[ix];
            let on = size == Some(ix);
            div()
                .id(("simulator-text-size", ix))
                .debug_selector(move || format!("simulator-text-size-{ix}"))
                .role(gpui::Role::Button)
                .aria_label(format!("Text size: {name}"))
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(match on {
                    true => div().size(px(14.0)).rounded_full().bg(theme.accent),
                    false => div().size(px(4.0)).rounded_full().bg(theme.text.opacity(0.35)),
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_text_size(value, cx)))
        });
        let access = Access::ALL.iter().enumerate().map(|(ix, (_, name))| {
            let on = looks.access[ix];
            row(theme, ix == 0)
                .pr(px(6.0))
                .id(*name)
                .debug_selector(move || (*name).into())
                .cursor_pointer()
                .role(gpui::Role::Switch)
                .aria_label(*name)
                .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
                .child(label(theme, name))
                .child(widgets::toggle_switch(theme, on, *name))
                .on_click(cx.listener(move |this, _, _, cx| this.set_access(ix, !on, cx)))
        });
        let places = PLACES.iter().enumerate().map(|(ix, (name, spot))| {
            let on = tools.place == Some(ix);
            div()
                .id(("simulator-place", ix))
                .debug_selector(move || format!("simulator-place-{ix}"))
                .role(gpui::Role::Button)
                .aria_label(*name)
                .h(px(26.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .rounded_full()
                .cursor_pointer()
                .text_size(crate::typography::ui_rems(12.0))
                .map(|el| match on {
                    true => el.bg(theme.solid).text_color(theme.on_solid),
                    false => el
                        .bg(crate::theme::wash(0.06))
                        .text_color(theme.text)
                        .hover(|el| el.bg(crate::theme::wash(0.12))),
                })
                .child(*name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tools.place = Some(ix);
                    this.go_to((*spot).into(), cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .child(segments().children([("Light", icons::SUN, false), ("Dark", icons::MOON, true)].map(|(name, glyph, dark)| {
                let on = told && looks.dark == dark;
                segment(theme, name, Some(glyph), on)
                    .h(px(30.0))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_dark(dark, cx)))
            })))
            .child(heading(theme, "Text size").children(size.map(|ix| div().text_color(theme.text_faint).child(TEXT_SIZES[ix].0))))
            .child(
                card(theme).child(
                    div()
                        .p(px(4.0))
                        .flex()
                        .items_center()
                        .child(step("simulator-text-smaller", "Smaller text", 11.0, -1))
                        .child(div().flex_1().min_w_0().h(px(30.0)).flex().children(stops))
                        .child(step("simulator-text-larger", "Larger text", 18.0, 1)),
                ),
            )
            .child(heading(theme, "Accessibility"))
            .child(card(theme).children(access))
            .child(heading(theme, "Location"))
            .child(div().flex().flex_wrap().gap(px(6.0)).children(places))
            .child(field(&tools.spot).mt(px(8.0)).child(
                icon_button("simulator-spot-set", "Go there", icons::ARROW_RIGHT, theme)
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_spot(cx))),
            ))
    }
}

fn heading(theme: &Theme, name: &'static str) -> gpui::Div {
    div()
        .px(px(4.0))
        .pt(px(18.0))
        .pb(px(7.0))
        .flex()
        .items_center()
        .text_size(crate::typography::ui_rems(12.0))
        .text_color(theme.text_muted)
        .child(div().flex_1().child(name))
}

fn card(theme: &Theme) -> gpui::Div {
    div().flex().flex_col().rounded(px(10.0)).bg(widgets::block_fill(theme)).overflow_hidden()
}

fn row(theme: &Theme, first: bool) -> gpui::Div {
    div()
        .ml(px(10.0))
        .h(px(36.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .when(!first, |el| el.border_t_1().border_color(widgets::row_divider(theme)))
}

fn label(theme: &Theme, name: &'static str) -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(crate::typography::ui_rems(12.5))
        .text_color(theme.text)
        .child(name)
}

/// A field, its button to come inside it.
fn field(input: &Entity<ComposerInput>) -> gpui::Div {
    div()
        .h(px(34.0))
        .pl(px(10.0))
        .pr(px(5.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .rounded(px(10.0))
        .bg(crate::theme::wash(0.045))
        .border_1()
        .border_color(crate::theme::hairline(0.06))
        .child(div().flex_1().min_w_0().child(input.clone()))
}

/// What one of several [`segment`]s is chosen from.
fn segments() -> gpui::Div {
    div().p(px(2.0)).flex().rounded(px(8.0)).bg(crate::theme::wash(0.06))
}

fn segment(theme: &Theme, name: &'static str, glyph: Option<&'static str>, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(name)
        .debug_selector(move || format!("simulator-segment-{name}"))
        .role(gpui::Role::RadioButton)
        .aria_label(name)
        .aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False })
        .flex_1()
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(crate::typography::ui_rems(12.0))
        .map(|el| match on {
            true => match theme.appearance {
                Appearance::Light => el.bg(gpui::white()).shadow_sm(),
                Appearance::Dark => el.bg(crate::theme::wash(0.14)),
            }
            .text_color(theme.text)
            .font_weight(gpui::FontWeight::MEDIUM),
            false => el.text_color(theme.text_muted).hover(|el| el.text_color(theme.text)),
        })
        .children(glyph.map(|glyph| {
            icons::icon(glyph).size(px(13.0)).text_color(if on { theme.text } else { theme.text_muted })
        }))
        .child(name)
}

fn icon_button(id: &'static str, name: &'static str, glyph: &'static str, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::Button)
        .aria_label(name)
        .size(px(24.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(|el| el.bg(crate::theme::wash(0.12)))
        .child(icons::icon(glyph).size(px(14.0)).text_color(theme.text_muted))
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
