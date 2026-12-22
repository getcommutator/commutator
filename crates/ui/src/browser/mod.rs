//! Device-local browser tabs. GPUI owns chrome; the native host owns pages.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
use linux as native;
#[cfg(target_os = "macos")]
use macos as native;
#[cfg(windows)]
mod windows_webview;
pub(crate) mod extensions;
mod annotate;
pub(crate) mod agent;
pub(crate) mod history;
#[cfg(any(target_os = "macos", windows))]
pub(crate) mod cookie_import;
#[cfg(windows)]
use windows_webview as native;
pub mod model;
pub(crate) mod profile;
mod view;

use crate::composer::{ComposerInput, ComposerInputEvent};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window,
};
use model::{PageState, Presentation};
gpui::actions!(
    browser,
    [Reload, FocusAddress, NewTab, CloseTab, Back, Forward, ToggleDevTools, HardReload, ZoomIn, ZoomOut, ZoomReset]
);

/// A web page to open where Settings › Browser sends links: a Commutator
/// browser tab beside the chat, or the default browser. The shell handles it.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = browser, no_json)]
pub struct OpenLink(pub String);

/// Open `url` where Settings › Browser sends web links: a pull request in
/// Commutator's view, a web page in a tab or the default browser, anything
/// else to the system.
pub fn open_link(url: &str, window: &mut Window, cx: &mut App) {
    // A pull request (a title's `#12`) opens in Commutator's own view where
    // Settings sends pull requests there.
    if crate::pull_request_detail::opens_natively(cx)
        && crate::pull_request_detail::pull_request_link(url).is_some()
    {
        window.dispatch_action(
            Box::new(crate::pull_request_detail::OpenPullRequest(url.to_owned(), None)),
            cx,
        );
        return;
    }
    if crate::settings::current(cx).open_web_links_in_commutator && model::allowed_navigation(url) {
        window.dispatch_action(Box::new(OpenLink(url.to_owned())), cx);
    } else {
        cx.open_url(url);
    }
}

pub(crate) fn bind_keys(cx: &mut App, keymap: &crate::settings::KeymapConfig) {
    use crate::settings::{ShortcutId, platform_combo};
    // Existing customized app chords win. In particular old settings may
    // already assign mod-shift-r to the right pane.
    let available = |combo: &str, own: Option<ShortcutId>| {
        !combo.is_empty()
            && !ShortcutId::ALL.iter().any(|id| {
                Some(*id) != own
                    && gpui::Keystroke::parse(&platform_combo(keymap.get(*id))).ok()
                        == gpui::Keystroke::parse(&platform_combo(combo)).ok()
            })
    };
    macro_rules! bind {
        ($combo:literal, $action:ident) => {
            if available($combo, None) {
                cx.bind_keys([gpui::KeyBinding::new(
                    &platform_combo($combo),
                    $action,
                    Some("Browser"),
                )]);
            }
        };
    }
    bind!("mod-l", FocusAddress);
    bind!("mod-w", CloseTab);
    bind!("mod-[", Back);
    bind!("mod-]", Forward);
    bind!("mod-=", ZoomIn);
    bind!("mod--", ZoomOut);
    bind!("mod-0", ZoomReset);
    // ⌘R reloads as in every browser. Scoped to the page, it outranks the
    // window-wide right-pane toggle that owns the chord elsewhere.
    cx.bind_keys([gpui::KeyBinding::new(&platform_combo("mod-r"), Reload, Some("Browser"))]);
    // ⌘⌥I anywhere in the window, as in Safari: the shell hands it to the browser tab its panel shows
    if available("mod-alt-i", None) {
        cx.bind_keys([gpui::KeyBinding::new(&platform_combo("mod-alt-i"), ToggleDevTools, None)]);
    }
    let reload = keymap.get(ShortcutId::BrowserReload);
    if available(reload, Some(ShortcutId::BrowserReload))
        && gpui::Keystroke::parse(&platform_combo(reload)).is_ok()
    {
        cx.bind_keys([gpui::KeyBinding::new(
            &platform_combo(reload),
            Reload,
            Some("Browser"),
        )]);
    }
}

#[derive(Clone, Debug)]
pub enum BrowserEvent {
    Changed,
    /// An element picked on the page, for the chat's composer; `marker` is
    /// the page's mark for it, numbered once the chip is.
    Annotated {
        annotation: commutator_proto::annotation::BrowserAnnotation,
        marker: u32,
    },
    NewTab(Option<String>),
    Close,
}

/// A profile's website data, allocated on first navigation. Default contexts are
/// ephemeral, for unresolved identities and isolated fixtures.
#[derive(Clone, Default)]
pub struct BrowserContext {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    data: native::BrowserData,
}

impl BrowserContext {
    pub(crate) fn for_profile(profile: profile::BrowserProfile) -> Self {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            Self {
                data: native::BrowserData::for_profile(profile),
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = profile;
            Self::default()
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
impl BrowserContext {
    /// Whether the browser tabs keep their data here (a profile), so an import lasts.
    pub(crate) fn keeps_data(&self) -> bool {
        self.data.has_profile()
    }

    /// Puts imported cookies in this profile's store; `done` gets how many were taken.
    pub(crate) fn import_cookies(
        &self,
        cookies: Vec<cookie_import::Cookie>,
        done: impl FnOnce(usize) + 'static,
    ) {
        self.data.set_cookies(cookies, done);
    }

    pub(crate) fn persistence_notice(&self) -> Option<&'static str> {
        #[cfg(target_os = "macos")]
        return self.data.persistence_notice();
        #[cfg(windows)]
        return None;
    }
}

pub struct BrowserSurface {
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    context: BrowserContext,
    address: Entity<ComposerInput>,
    focus: FocusHandle,
    pub page: PageState,
    pub favicon: Option<std::sync::Arc<gpui::Image>>,
    address_edited: bool,
    validation: Option<String>,
    remote: bool,
    previews: commutator_proto::PreviewSnapshot,
    previews_loading: bool,
    previews_task: Option<gpui::Task<()>>,
    #[cfg(feature = "browser-fixture")]
    fixture_preview_open: std::rc::Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
    presentation: Presentation,
    /// The page's zoom, 1 unless changed in the `…` menu.
    zoom: f64,
    /// An agent's viewport for the page, in points (browser_viewport).
    viewport: Option<(f32, f32)>,
    /// The toolbar's `…` menu, open at this point.
    menu: Option<gpui::Point<gpui::Pixels>>,
    /// While the user picks elements on the page for the chat.
    annotations: Option<annotate::Session>,
    _focus_subs: [Subscription; 2],
    #[cfg(target_os = "macos")]
    resize_inset: gpui::Pixels,
    #[cfg(any(target_os = "macos", windows))]
    right_occlusion: gpui::Pixels,
    _input_sub: Subscription,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    native: Option<native::NativePage>,
    #[cfg(target_os = "linux")]
    native_startup: Option<gpui::Task<()>>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    native_tx: tokio::sync::mpsc::Sender<native::NativeEvent>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    _native_task: gpui::Task<()>,
    #[cfg(any(target_os = "macos", windows))]
    favicon_task: Option<gpui::Task<()>>,
    #[cfg(any(target_os = "macos", windows))]
    favicon_generation: u64,
    /// The page's pointer cursor (Windows: GPUI owns the cursor).
    #[cfg(windows)]
    page_cursor: gpui::CursorStyle,
    /// Last time the tab was on screen or an agent used it.
    #[cfg(target_os = "macos")]
    used_at: std::time::Instant,
    /// Its WKWebView (and WebContent process) was dropped after
    /// [`SUSPEND_AFTER`] hidden; showing or using the tab reloads `page.url`.
    #[cfg(target_os = "macos")]
    suspended: bool,
    /// The suspended page's history and scroll position.
    #[cfg(target_os = "macos")]
    session: Option<objc2::rc::Retained<objc2::runtime::AnyObject>>,
    #[cfg(target_os = "macos")]
    suspend_task: Option<gpui::Task<()>>,
}

/// A hidden tab's page costs a WebContent process (300–700 MB seen); after
/// this long unseen and unused by agents it is dropped and reloaded on return.
#[cfg(target_os = "macos")]
const SUSPEND_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);

impl EventEmitter<BrowserEvent> for BrowserSurface {}
impl Focusable for BrowserSurface {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BrowserSurface {
    pub fn new(
        context: BrowserContext,
        remote: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let address = cx.new(|cx| {
            ComposerInput::with_context("Website or localhost:3000", "PaletteSearch", cx)
                .with_text_metrics(12.5, 18.0)
                .with_single_line()
                .with_accessibility_role(gpui::Role::TextInput)
        });
        let input_sub = cx.subscribe(&address, |this, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                this.address_edited =
                    this.address.read(cx).text() != this.page.url.as_deref().unwrap_or_default();
                this.validation = None;
                cx.notify();
            }
        });
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let (native_tx, mut events) = tokio::sync::mpsc::channel(64);
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        let native_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_native_event(event, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = context;
        let focus = cx.focus_handle();
        // AppKit's keyboard goes to the page only while GPUI's focus is on it.
        let focus_subs = [
            cx.on_focus(&focus, window, |this, _, cx| this.set_keyboard(true, cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.set_keyboard(false, cx)),
        ];
        Self {
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            context,
            address,
            focus,
            page: PageState::default(),
            favicon: None,
            address_edited: false,
            validation: None,
            remote,
            previews: commutator_proto::PreviewSnapshot::default(),
            previews_loading: true,
            previews_task: None,
            #[cfg(feature = "browser-fixture")]
            fixture_preview_open: Default::default(),
            presentation: Presentation::Hidden,
            zoom: 1.0,
            viewport: None,
            menu: None,
            annotations: None,
            _focus_subs: focus_subs,
            #[cfg(target_os = "macos")]
            resize_inset: gpui::px(0.0),
            #[cfg(any(target_os = "macos", windows))]
            right_occlusion: gpui::px(0.0),
            _input_sub: input_sub,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            native: None,
            #[cfg(target_os = "linux")]
            native_startup: None,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            native_tx,
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            _native_task: native_task,
            #[cfg(any(target_os = "macos", windows))]
            favicon_task: None,
            #[cfg(any(target_os = "macos", windows))]
            favicon_generation: 0,
            #[cfg(target_os = "macos")]
            used_at: std::time::Instant::now(),
            #[cfg(target_os = "macos")]
            suspended: false,
            #[cfg(target_os = "macos")]
            session: None,
            #[cfg(target_os = "macos")]
            suspend_task: None,
            #[cfg(windows)]
            page_cursor: gpui::CursorStyle::Arrow,
        }
    }

    pub fn title(&self) -> gpui::SharedString {
        self.page.label().into()
    }
    pub fn set_remote(&mut self, remote: bool) {
        self.remote = remote;
    }
    pub fn set_shortcuts(&mut self, keymap: &crate::settings::KeymapConfig) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            native.set_shortcuts(
                crate::settings::ShortcutId::ALL
                    .iter()
                    .filter(|id| **id != crate::settings::ShortcutId::SaveFile)
                    .map(|id| crate::settings::platform_combo(keymap.get(*id)))
                    .collect(),
            );
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = keymap;
    }

    pub fn focus_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(native) = &self.native {
            native.focus_chrome();
        }
        window.focus(&self.address.focus_handle(cx), cx);
        window.dispatch_action(Box::new(crate::composer::SelectAll), cx);
    }

    /// Reserve the overlapping part of the shell divider for GPUI hit testing.
    #[cfg(target_os = "macos")]
    pub fn set_resize_inset(&mut self, inset: gpui::Pixels, cx: &mut Context<Self>) {
        if self.resize_inset != inset {
            self.resize_inset = inset;
            cx.notify();
        }
    }

    /// Crop a GPUI overlay out of both native painting and native hit testing.
    #[cfg(any(target_os = "macos", windows))]
    pub fn set_right_occlusion(&mut self, width: gpui::Pixels, cx: &mut Context<Self>) {
        if self.right_occlusion != width {
            self.right_occlusion = width;
            cx.notify();
        }
    }

    pub fn set_presentation(&mut self, presentation: Presentation, cx: &mut Context<Self>) {
        if self.presentation == presentation {
            return;
        }
        self.presentation = presentation;
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &mut self.native {
            native.present(presentation);
        }
        #[cfg(target_os = "macos")]
        {
            self.used_at = std::time::Instant::now();
            self.suspend_task = (presentation == Presentation::Hidden)
                .then(|| self.schedule_suspend(cx));
        }
        cx.notify();
    }

    /// Marks the tab used by an agent, waking a suspended page; true when it
    /// had to reload (the caller waits for `page.loading` to clear).
    #[cfg(target_os = "macos")]
    pub(crate) fn wake(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.used_at = std::time::Instant::now();
        if !std::mem::take(&mut self.suspended) {
            return false;
        }
        let Some(url) = self.page.url.clone() else {
            return false;
        };
        let session = self.session.take();
        self.navigate(&url, window, cx);
        if let Some((native, session)) = self.native.as_ref().zip(session) {
            native.restore(&url, &session);
        }
        true
    }

    /// Drops the page once it has been hidden and unused for
    /// [`SUSPEND_AFTER`], keeping its history; one that plays something or
    /// holds typed text is asked again after as long.
    #[cfg(target_os = "macos")]
    fn schedule_suspend(&self, cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            let mut wait = SUSPEND_AFTER;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(idle) = this.read_with(cx, |this, _| this.used_at.elapsed()) else {
                    return;
                };
                if idle < SUSPEND_AFTER {
                    wait = SUSPEND_AFTER - idle;
                    continue;
                }
                wait = SUSPEND_AFTER;
                let Ok(Some((in_use, typed))) = this.read_with(cx, |this, _| {
                    Some((this.native.as_ref()?.in_use(), this.agent_js(agent::TYPED)?))
                }) else {
                    return;
                };
                if in_use.await.unwrap_or(false) || typed.await.is_ok_and(|typed| typed == "true") {
                    continue;
                }
                let done = this.update(cx, |this, cx| {
                    // Used again while the page was answering.
                    if this.used_at.elapsed() < SUSPEND_AFTER {
                        return false;
                    }
                    this.session = this.native.take().and_then(|native| native.session());
                    this.suspended = true;
                    this.page.loading = false;
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    return;
                }
            }
        })
    }

    #[cfg(feature = "browser-fixture")]
    pub fn fixture_previews(&self) -> commutator_proto::PreviewSnapshot {
        self.previews.clone()
    }
    #[cfg(feature = "browser-fixture")]
    pub fn fixture_preview_open_position(&self) -> Option<gpui::Point<gpui::Pixels>> {
        self.fixture_preview_open.get()
    }

    /// The daemon resolves the session's current cwd for every update, so a
    /// checkout change cannot leave this tab discovering the previous project.
    pub fn watch_previews(
        &mut self,
        handle: crate::state::EngineHandle,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        self.previews_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let subscription = handle
                    .client()
                    .subscribe(
                        commutator_rpc::methods::WATCH_PREVIEWS,
                        serde_json::json!({"chatId": chat_id}),
                    )
                    .await;
                if let Ok(mut updates) = subscription {
                    while let Some(value) = updates.recv().await {
                        if let Ok(snapshot) =
                            serde_json::from_value::<commutator_proto::PreviewSnapshot>(value)
                        {
                            if this
                                .update(cx, |this, cx| {
                                    #[cfg(target_os = "macos")]
                                    for service in &snapshot.services {
                                        this.context
                                            .data
                                            .register_preview(&service.url(snapshot.proxy_port));
                                    }
                                    this.previews = snapshot;
                                    this.previews_loading = false;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                if this
                    .update(cx, |this, cx| {
                        this.previews.services.clear();
                        this.previews.error = Some("Connecting to preview discovery…".into());
                        this.previews_loading = false;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        }));
    }

    pub fn navigate(&mut self, input: &str, window: &mut Window, cx: &mut Context<Self>) {
        let url = match model::normalize_address(input) {
            Ok(url) => url,
            Err(message) => {
                self.validation = Some(message.into());
                cx.notify();
                return;
            }
        };
        self.validation = None;
        #[cfg(target_os = "macos")]
        {
            self.suspended = false;
            self.session = None;
            self.used_at = std::time::Instant::now();
            // A tab an agent opens hidden was never shown, so nothing else arms this.
            self.suspend_task = (self.presentation == Presentation::Hidden)
                .then(|| self.schedule_suspend(cx));
        }
        self.address
            .update(cx, |input, cx| input.set_text(url.clone(), cx));
        self.address_edited = false;
        self.page.url = Some(url.clone());
        self.page.title.clear();
        self.page.error = None;
        self.clear_favicon(cx);
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            #[cfg(any(target_os = "macos", windows))]
            {
                self.favicon_generation += 1;
                self.favicon_task = None;
            }
            let result = if let Some(native) = &self.native {
                native.load(&url)
            } else {
                #[cfg(any(target_os = "macos", windows))]
                {
                    #[cfg(target_os = "macos")]
                    let made = native::NativePage::new(
                        window,
                        &self.context.data,
                        self.native_tx.clone(),
                        cx,
                    );
                    #[cfg(windows)]
                    let made =
                        native::NativePage::new(window, &self.context.data, self.native_tx.clone());
                    made
                        .map(|mut native| {
                            native.present(self.presentation);
                            self.native = Some(native);
                        })
                        .and_then(|_| self.native.as_ref().unwrap().load(&url))
                }
                #[cfg(target_os = "linux")]
                {
                    self.start_linux_page(window, cx)
                }
            };
            self.page.loading = result.is_ok();
            if let Err(error) = result {
                self.page.error = Some(format!("Could not open this page: {error}"));
            }
            #[cfg(target_os = "macos")]
            self.set_keyboard(self.focus.is_focused(window), cx);
            #[cfg(not(target_os = "macos"))]
            window.focus(&self.focus, cx);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = window;
            cx.open_url(&url);
        }
        cx.emit(BrowserEvent::Changed);
        cx.notify();
    }

    /// The address field's Enter: a search for what doesn't read as an
    /// address, and the keyboard to the page.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = model::typed_address(self.address.read(cx).text(), crate::settings::current(cx).browser_search_engine);
        self.navigate(&url, window, cx);
        if self.validation.is_none() {
            window.focus(&self.focus, cx);
        }
    }

    /// GPUI's focus came to the page, or left it.
    fn set_keyboard(&mut self, keyboard: bool, _cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.handle().borrow_mut().set_keyboard(keyboard);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = keyboard;
    }

    pub(crate) fn toggle_devtools(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.handle().borrow().toggle_devtools();
        }
        cx.notify();
    }

    fn hard_reload(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            self.page.error = None;
            native.handle().borrow().hard_reload();
        }
        #[cfg(not(target_os = "macos"))]
        return self.reload(cx);
        #[cfg(target_os = "macos")]
        cx.notify();
    }

    /// The user zooms the page: its site keeps the zoom (and forgets it when back at the default).
    fn set_zoom(&mut self, zoom: f64, cx: &mut Context<Self>) {
        if let Some(host) = site(self.page.url.as_deref()) {
            let percent = (zoom * 100.0).round() as u16;
            crate::settings::update(crate::settings::SavePolicy::Debounced, cx, |s| {
                match percent == s.browser_zoom {
                    true => s.browser_site_zoom.remove(&host),
                    false => s.browser_site_zoom.insert(host, percent),
                };
            });
        }
        self.apply_zoom(zoom, cx);
    }

    fn apply_zoom(&mut self, zoom: f64, cx: &mut Context<Self>) {
        self.zoom = zoom;
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.handle().borrow().set_zoom(zoom);
        }
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            if self.page.error.is_some() {
                if let Some(url) = &self.page.url {
                    let _ = native.load(url);
                }
            } else {
                native.reload();
            }
            self.page.error = None;
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        self.open_external(cx);
        cx.notify();
    }

    fn open_external(&self, cx: &mut Context<Self>) {
        if let Some(url) = self
            .page
            .url
            .as_deref()
            .filter(|url| model::allowed_navigation(url))
        {
            cx.open_url(url);
        }
    }

    fn history(&mut self, forward: bool) {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(native) = &self.native {
            native.history(forward);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let _ = forward;
    }

    /// Explicitly close even if an async callback temporarily retains an entity.
    fn clear_favicon(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.favicon.take() {
            cx.defer(move |cx| gpui::ImageSource::Image(image).evict(None, cx));
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.set_presentation(Presentation::Hidden, cx);
        self.clear_favicon(cx);
        #[cfg(target_os = "linux")]
        {
            // Cancels delivery; any helper still starting finishes/cleans up on
            // its startup thread and cannot reattach to this closed tab.
            self.native_startup = None;
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            if let Some(native) = &mut self.native {
                native.present(Presentation::Hidden);
            }
            #[cfg(target_os = "linux")]
            if let Some(image) = self.native.as_mut().and_then(|native| native.image.take()) {
                cx.defer(move |cx| gpui::ImageSource::Render(image).evict(None, cx));
            }
            self.native = None;
            #[cfg(any(target_os = "macos", windows))]
            {
                self.favicon_task = None;
                self.favicon_generation += 1;
            }
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
impl BrowserSurface {
    fn on_native_event(
        &mut self,
        event: native::NativeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(native) = &mut self.native else {
            return;
        };
        match event {
            native::NativeEvent::Changed | native::NativeEvent::Finished => {
                let finished = matches!(event, native::NativeEvent::Finished);
                let mut page = native.state();
                // A failed provisional request has no committed WebKit URL.
                if page.url.is_none() {
                    page.url = self.page.url.clone();
                }
                if page.error.is_some() {
                    page.loading = false;
                }
                let site_changed = site(page.url.as_deref()) != site(self.page.url.as_deref());
                if page.url != self.page.url || (!self.page.loading && page.loading) {
                    if let Some(image) = self.favicon.take() {
                        cx.defer(move |cx| gpui::ImageSource::Image(image).evict(None, cx));
                    }
                    self.favicon_generation += 1;
                    self.favicon_task = None;
                }
                if !self.address.focus_handle(cx).is_focused(window) {
                    if let Some(url) = &page.url {
                        if self.address.read(cx).text() != url {
                            self.address
                                .update(cx, |input, cx| input.set_text(url.clone(), cx));
                        }
                    }
                    self.address_edited = false;
                }
                native.present(self.presentation);
                if finished && let Some(url) = &page.url {
                    native.discover_favicon(url.clone());
                }
                if page != self.page {
                    if !page.loading
                        && page.error.is_none()
                        && let Some(url) = page.url.as_deref().filter(|u| model::allowed_navigation(u))
                    {
                        history::History::visited(url, &page.title, cx);
                    }
                    self.page = page;
                    cx.emit(BrowserEvent::Changed);
                }
                if site_changed {
                    let zoom = site_zoom(self.page.url.as_deref(), cx);
                    if (zoom - self.zoom).abs() > 1e-3 {
                        self.apply_zoom(zoom, cx);
                    }
                }
                cx.notify();
            }
            native::NativeEvent::NewTab(url) => {
                if self.presentation == Presentation::Live {
                    cx.emit(BrowserEvent::NewTab(Some(url)));
                }
            }
            #[cfg(target_os = "macos")]
            native::NativeEvent::Clicked => {
                self.menu = None;
                if !self.focus.is_focused(window) {
                    window.focus(&self.focus, cx);
                }
            }
            #[cfg(target_os = "macos")]
            native::NativeEvent::InstallExtension(id) => {
                crate::toast::show(cx, crate::toast::ToastKind::Info, "Installing the extension…");
                let task = cx.background_spawn(async move { extensions::install_from_store(&id) });
                cx.spawn(async move |_, cx| {
                    let result = task.await;
                    let _ = cx.update(|cx| match result {
                        Ok(path) => {
                            let name = extensions::info(&path).map(|i| i.name).unwrap_or_default();
                            crate::settings::browser::add_extension(cx, path);
                            crate::toast::show(
                                cx,
                                crate::toast::ToastKind::Success,
                                format!("Added {name}. It runs in browser tabs from their next load."),
                            );
                        }
                        Err(why) => crate::toast::show(cx, crate::toast::ToastKind::Error, why),
                    });
                })
                .detach();
            }
            native::NativeEvent::Key(key) => {
                if self.presentation == Presentation::Live {
                    window.focus(&self.focus, cx);
                    window.defer(cx, move |window, cx| {
                        window.dispatch_keystroke(key, cx);
                    });
                }
            }
            #[cfg(windows)]
            native::NativeEvent::Cursor(style) => {
                if self.page_cursor != style {
                    self.page_cursor = style;
                    cx.notify();
                }
            }
            native::NativeEvent::Favicon { page, url } => {
                if self.page.url.as_deref() != Some(&page) || !model::allowed_navigation(&url) {
                    return;
                }
                let generation = self.favicon_generation;
                // reqwest's system proxy has no loopback exemption; a local dev
                // server's favicon must be fetched directly.
                let direct = url::Url::parse(&url).is_ok_and(|parsed| model::loopback(&parsed));
                let download = gpui_tokio::Tokio::spawn(cx, async move {
                    let mut builder = reqwest::Client::builder()
                        .timeout(std::time::Duration::from_secs(5))
                        .redirect(reqwest::redirect::Policy::limited(3));
                    if direct {
                        builder = builder.no_proxy();
                    }
                    let client = builder.build().ok()?;
                    let mut response =
                        client.get(url).send().await.ok()?.error_for_status().ok()?;
                    if response.content_length().is_some_and(|n| n > 1024 * 1024) {
                        return None;
                    }
                    let mut bytes = Vec::new();
                    while let Some(chunk) = response.chunk().await.ok()? {
                        if bytes.len() + chunk.len() > 1024 * 1024 {
                            return None;
                        }
                        bytes.extend_from_slice(&chunk);
                    }
                    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
                        .with_guessed_format()
                        .ok()?;
                    let mut limits = image::Limits::default();
                    limits.max_image_width = Some(1024);
                    limits.max_image_height = Some(1024);
                    limits.max_alloc = Some(8 * 1024 * 1024);
                    reader.limits(limits);
                    let icon = reader.decode().ok()?.thumbnail(32, 32);
                    let mut png = std::io::Cursor::new(Vec::new());
                    icon.write_to(&mut png, image::ImageFormat::Png).ok()?;
                    Some(png.into_inner())
                });
                self.favicon_task = Some(cx.spawn(async move |this, cx| {
                    let Ok(Some(bytes)) = download.await else {
                        return;
                    };
                    let _ = this.update(cx, |this, cx| {
                        if this.favicon_generation == generation
                            && this.page.url.as_deref() == Some(&page)
                        {
                            history::History::keep_icon(&page, bytes.clone(), cx);
                            this.favicon = Some(std::sync::Arc::new(gpui::Image::from_bytes(
                                gpui::ImageFormat::Png,
                                bytes,
                            )));
                            cx.emit(BrowserEvent::Changed);
                            cx.notify();
                        }
                    });
                }));
            }
        }
    }
}

#[cfg(feature = "browser-fixture")]
impl BrowserContext {
    pub fn fixture_persistence_supported() -> bool {
        #[cfg(target_os = "macos")]
        {
            native::persistent_profiles_supported()
        }
        #[cfg(not(target_os = "macos"))]
        {
            cfg!(target_os = "linux")
        }
    }

    /// Named WK stores live outside the fixture's temporary data directory.
    /// Remove only the store derived from this fixture installation and identity.
    pub fn fixture_remove_profile(
        data_dir: &std::path::Path,
        device: &str,
        completion: impl FnOnce(Result<(), String>) + Send + 'static,
    ) {
        #[cfg(target_os = "macos")]
        {
            use wry::WebViewExtDarwin;
            if native::persistent_profiles_supported() {
                let profile = profile::BrowserProfile::for_workspace(
                    data_dir,
                    Some(commutator_proto::WorkspaceScope::Local),
                    None,
                    Some(device),
                )
                .unwrap();
                eprintln!("Storage cleanup: invoke; main_thread={}", objc2::MainThreadMarker::new().is_some());
                // A cleanup-only process has not constructed a WebKit store yet.
                // Initialize its main run loop before removal dispatches back from the
                // WebsiteDataStoreIO queue. An ephemeral store never opens user data.
                let mtm = objc2::MainThreadMarker::new().expect("profile cleanup requires the main thread");
                let initialization = unsafe { objc2_web_kit::WKWebsiteDataStore::nonPersistentDataStore(mtm) };
                drop(initialization);
                wry::WebView::remove_data_store(&profile.data_store_identifier(), move |result| {
                    eprintln!("Storage cleanup: callback; main_thread={}; result={result:?}", objc2::MainThreadMarker::new().is_some());
                    completion(result.map_err(|error| error.to_string()));
                });
                eprintln!("Storage cleanup: invocation returned");
            } else {
                completion(Ok(()));
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (data_dir, device);
            completion(Ok(()));
        }
    }
}

#[cfg(feature = "browser-fixture")]
impl BrowserSurface {
    pub fn fixture_history(&mut self, forward: bool) {
        self.history(forward);
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_move_cursor(&self, x: f64, y: f64) {
        self.native.as_ref().unwrap().fixture_move_cursor(x, y);
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_origin(&self) -> (f32, f32) {
        self.native.as_ref().unwrap().fixture_origin()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_overlay_visible(&self) -> bool {
        self.native.as_ref().unwrap().fixture_overlay_visible()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_visibility_changes(&self) -> u64 {
        self.native.as_ref().unwrap().fixture_visibility_changes()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_focus(&self) {
        self.native.as_ref().unwrap().fixture_focus();
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_focused(&self) -> bool {
        self.native.as_ref().unwrap().fixture_focused()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_overlay_at(&self, x: f64, y: f64) -> bool {
        self.native.as_ref().unwrap().fixture_overlay_at(x, y)
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_chrome_focused(&self) -> bool {
        self.native.as_ref().unwrap().fixture_chrome_focused()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_key(&self, characters: &str, key_code: u16, flags: objc2_app_kit::NSEventModifierFlags) {
        self.native.as_ref().unwrap().fixture_key(characters, key_code, flags);
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_click(&self, x: f64, y: f64) {
        self.native.as_ref().unwrap().fixture_click(x, y);
    }
    pub fn fixture_native_visible(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.native
                .as_ref()
                .is_some_and(|native| native.fixture_visible())
        }
        #[cfg(target_os = "linux")]
        {
            self.presentation != Presentation::Hidden
                && self.native.as_ref().is_some_and(|n| n.image.is_some())
        }
        #[cfg(windows)]
        {
            self.presentation != Presentation::Hidden && self.native.is_some()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            false
        }
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_backdrop_layers(&self) -> String {
        self.native.as_ref().unwrap().fixture_backdrop_layers()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_page_hit(&self, x: f64, y: f64) -> bool {
        self.native.as_ref().unwrap().fixture_page_hit(x, y)
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_backdrops(&self) -> Vec<(f64, f64, f64, f64)> {
        self.native.as_ref().unwrap().fixture_backdrops()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_geometry(&self) -> (f32, f32, f32) {
        self.native.as_ref().unwrap().fixture_geometry()
    }
    #[cfg(target_os = "macos")]
    pub fn fixture_cookies(&self, completion: impl FnOnce(Vec<String>) + 'static) {
        self.native.as_ref().expect("storage page must be attached").fixture_cookies(completion);
    }

    pub fn fixture_eval(&self, script: &str) {
        #[cfg(target_os = "macos")]
        if let Some(native) = &self.native {
            native.fixture_eval(script);
        }
        #[cfg(target_os = "linux")]
        if let Some(native) = &self.native {
            native.evaluate(script);
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let _ = script;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct LinkHost(Option<String>, FocusHandle);
    impl gpui::Render for LinkHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement, ParentElement};
            gpui::div()
                .track_focus(&self.1)
                .on_action(cx.listener(|host, action: &OpenLink, _, _| host.0 = Some(action.0.clone())))
                .child("")
        }
    }

    #[gpui::test]
    fn links_follow_the_browser_setting(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| crate::settings::init(Default::default(), dir.path(), cx));
        let (host, cx) = cx.add_window_view(|_, cx| LinkHost(None, cx.focus_handle()));
        let jira = "https://jira.example/browse/PAY-4";
        cx.update(|window, cx| {
            window.draw(cx).clear();
            let focus = host.read(cx).1.clone();
            window.focus(&focus, cx);
        });
        cx.update(|window, cx| open_link(jira, window, cx));
        cx.run_until_parked();
        assert_eq!(host.read_with(cx, |h, _| h.0.clone()).as_deref(), Some(jira));
        assert_eq!(cx.opened_url(), None);
        // Not a web page: the system's.
        cx.update(|window, cx| open_link("mailto:a@b.c", window, cx));
        assert_eq!(cx.opened_url().as_deref(), Some("mailto:a@b.c"));
        cx.update(|_, cx| {
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
                s.open_web_links_in_commutator = false
            })
        });
        host.update(cx, |h, _| h.0 = None);
        cx.update(|window, cx| open_link(jira, window, cx));
        cx.run_until_parked();
        assert_eq!(host.read_with(cx, |h, _| h.0.clone()), None);
        assert_eq!(cx.opened_url().as_deref(), Some(jira));
    }

    #[gpui::test]
    fn address_enter_rejects_unsupported_schemes_and_escape_restores_url(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_base::init(cx);
            crate::composer::init(cx, Default::default());
            cx.set_global(crate::theme::Theme::default());
            bind_keys(cx, &crate::settings::KeymapConfig::default());
        });
        let window = cx.add_window(|window, cx| {
            BrowserSurface::new(BrowserContext::default(), false, window, cx)
        });
        window
            .update(cx, |browser, window, cx| {
                browser.page.url = Some("https://example.com/".into());
                browser
                    .address
                    .update(cx, |input, cx| input.set_text("javascript:alert(1)", cx));
                browser.focus_address(window, cx);
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "left left right");
        window
            .update(cx, |browser, _, cx| {
                // Focus selects all; ← collapses to the start, → steps one.
                assert_eq!(browser.address.read(cx).cursor_offset(), 1);
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "up");
        window
            .update(cx, |browser, _, cx| {
                assert_eq!(browser.address.read(cx).cursor_offset(), 0);
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "enter");
        window
            .update(cx, |browser, _, _| {
                assert!(
                    browser.validation.is_some(),
                    "Enter did not reach browser address handling"
                );
                assert_eq!(browser.page.url.as_deref(), Some("https://example.com/"));
            })
            .unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        window
            .update(cx, |browser, window, cx| {
                assert!(browser.validation.is_none());
                assert_eq!(browser.address.read(cx).text(), "https://example.com/");
                assert!(browser.focus.is_focused(window));
                window.blur();
            })
            .unwrap();
    }

    #[gpui::test]
    fn browser_defaults_do_not_claim_app_new_tab_shortcut(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut config = crate::settings::KeymapConfig::default();
            bind_keys(cx, &config);
            assert_eq!(
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(&FocusAddress)
                    .count(),
                1
            );
            assert_eq!(
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(&Reload)
                    .count(),
                2
            );
            cx.clear_key_bindings();
            config.toggle_sidebar = crate::settings::platform_combo("mod-l");
            config.toggle_changes = "mod-shift-r".into();
            bind_keys(cx, &config);
            assert_eq!(
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(&FocusAddress)
                    .count(),
                0
            );
            assert_eq!(
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(&Reload)
                    .count(),
                1
            );
            assert_eq!(
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(&NewTab)
                    .count(),
                0
            );
        });
    }
}

/// The host a page's zoom is kept by.
fn site(url: Option<&str>) -> Option<String> {
    url::Url::parse(url?).ok()?.host_str().map(str::to_owned)
}

/// The zoom a page of `url` opens at: its site's own, else Settings' default.
fn site_zoom(url: Option<&str>, cx: &App) -> f64 {
    let settings = crate::settings::current(cx);
    let percent = site(url).and_then(|host| settings.browser_site_zoom.get(&host).copied());
    percent.unwrap_or(settings.browser_zoom) as f64 / 100.0
}
