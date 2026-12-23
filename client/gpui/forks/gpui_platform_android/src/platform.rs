//! `Platform` for Android: the event loop on the `android_main` thread and the app-level
//! services (clipboard, URLs, file pickers, credentials) that need the Kotlin side.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use android_activity::{
    AndroidApp, InputStatus, MainEvent, PollEvent,
    input::{InputEvent, KeyAction},
};
use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui::{
    Action, ActivityGuard, AnyWindowHandle, AppLifecyclePhase, BackgroundExecutor, ClipboardItem,
    CursorStyle, DummyKeyboardMapper, ForegroundExecutor, GestureTuning, Keymap, Menu, MenuItem,
    PathPromptOptions, Platform, PlatformDisplay, PlatformGestures, PlatformKeyboardLayout,
    PlatformKeyboardMapper, PlatformTextSystem, PlatformWindow, Pointers, RunnableVariant,
    ScrollPhysics, Task, ThermalState, WindowAppearance, WindowParams,
};
use gpui_renderer_wgpu::CosmicTextSystem;

// Aspen fork: the queue is this crate's copy of GPUI's (`crate::queue`), not `gpui::queue`.
use crate::queue::PriorityQueueReceiver;
use crate::{
    back,   // Aspen fork
    browse, // Aspen fork
    callback_slot::CallbackSlot,
    clipboard,
    dispatcher::{self, AndroidDispatcher},
    display::AndroidDisplay,
    keys,
    pointers, // Aspen fork
    window::{AndroidWindow, WindowShared},
};

/// Where Android keeps the system fonts.
const SYSTEM_FONTS: &str = "/system/fonts";
/// The system UI font family, GPUI's `.SystemUIFont` fallback.
const SYSTEM_UI_FONT: &str = "Roboto";

/// The frames a window asks for are paced by the swapchain (FIFO presentation blocks until
/// the display's next refresh). This floor only stops a frame request that GPUI throttles itself
/// (an inactive window) from spinning the loop.
const MIN_FRAME_SPACING: Duration = Duration::from_millis(4);
/// How long foreground tasks may run before the loop looks at input and frames again.
const MAIN_QUEUE_BUDGET: Duration = Duration::from_millis(6);

static APP: Mutex<Option<AndroidApp>> = Mutex::new(None);

/// Hands the activity to GPUI. Call it first thing in `android_main`; it also routes the `log`
/// crate to logcat (tag `gpui`).
pub fn init(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("gpui")
            .with_max_level(log::LevelFilter::Debug),
    );
    // A previous activity instance may have left its (now stale) handle behind.
    *APP.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(app);
}

/// The platform `gpui_platform::current_platform` selects on Android.
///
/// # Panics
///
/// Panics if [`init`] was not called.
pub fn current_platform(_headless: bool) -> Rc<dyn Platform> {
    let app = APP
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
        .expect("gpui_android::init(app) must run in android_main before the platform is created");
    Rc::new(AndroidPlatform::new(app))
}

pub struct AndroidPlatform(Rc<PlatformState>);

struct PlatformState {
    app: AndroidApp,
    background_executor: BackgroundExecutor,
    foreground_executor: ForegroundExecutor,
    text_system: Arc<dyn PlatformTextSystem>,
    main_receiver: RefCell<PriorityQueueReceiver<RunnableVariant>>,
    display: Rc<AndroidDisplay>,
    window: RefCell<Option<Weak<WindowShared>>>,
    window_handle: Cell<Option<AnyWindowHandle>>,
    quit: Cell<bool>,
    last_frame: Cell<Instant>,
    on_quit: CallbackSlot<Box<dyn FnMut() -> bool>>,
    on_lifecycle: CallbackSlot<Box<dyn FnMut(AppLifecyclePhase)>>,
    on_memory_warning: CallbackSlot<Box<dyn FnMut()>>,
    /// Aspen fork: the pointers the app was last told of, and the callback that tells it.
    pointers: Cell<Option<Pointers>>,
    on_pointers_change: CallbackSlot<Box<dyn FnMut()>>,
}

impl AndroidPlatform {
    fn new(app: AndroidApp) -> Self {
        let (dispatcher, main_receiver) = AndroidDispatcher::new(app.create_waker());
        back::wake(&app); // Aspen fork
        pointers::wake(&app); // Aspen fork
        let dispatcher = Arc::new(dispatcher);
        // Aspen fork: our renderer's constructor also takes the locale, which picks among a
        // script's faces when falling back (Han in Japanese, Korean, or Chinese).
        let text_system = Arc::new(CosmicTextSystem::new_with_font_dirs(
            SYSTEM_UI_FONT,
            system_locale(&app),
            &[SYSTEM_FONTS],
        ));
        Self(Rc::new(PlatformState {
            display: Rc::new(AndroidDisplay::new(app.clone())),
            app,
            background_executor: BackgroundExecutor::new(dispatcher.clone()),
            foreground_executor: ForegroundExecutor::new(dispatcher),
            text_system,
            main_receiver: RefCell::new(main_receiver),
            window: RefCell::new(None),
            window_handle: Cell::new(None),
            quit: Cell::new(false),
            last_frame: Cell::new(Instant::now()),
            on_quit: CallbackSlot::default(),
            on_lifecycle: CallbackSlot::default(),
            on_memory_warning: CallbackSlot::default(),
            pointers: Cell::new(pointers::current()),
            on_pointers_change: CallbackSlot::default(),
        }))
    }
}

// Aspen fork: the activity's locale as a BCP 47 tag (`ja-JP`), English when it names none.
fn system_locale(app: &AndroidApp) -> String {
    let config = app.config();
    match (config.language(), config.country()) {
        (Some(language), Some(country)) => format!("{language}-{country}"),
        (Some(language), None) => language,
        (None, _) => "en-US".to_string(),
    }
}

impl PlatformState {
    fn window(&self) -> Option<Rc<WindowShared>> {
        self.window.borrow().as_ref().and_then(Weak::upgrade)
    }

    /// Runs foreground tasks for up to [`MAIN_QUEUE_BUDGET`]. Returns whether more are waiting.
    fn run_main_queue(&self) -> bool {
        let started = Instant::now();
        loop {
            let next = self.main_receiver.borrow_mut().try_pop();
            match next {
                Ok(Some(runnable)) => dispatcher::run(runnable),
                Ok(None) | Err(_) => return false,
            }
            if started.elapsed() > MAIN_QUEUE_BUDGET {
                return !self.main_receiver.borrow().is_empty();
            }
        }
    }

    fn handle_poll_event(&self, event: PollEvent<'_>) {
        match event {
            PollEvent::Main(event) => self.handle_main_event(event),
            PollEvent::Wake | PollEvent::Timeout => {}
            _ => {}
        }
    }

    fn handle_main_event(&self, event: MainEvent<'_>) {
        let window = self.window();
        match event {
            MainEvent::InitWindow { .. } => {
                if let Some(window) = window {
                    window.surface_created();
                }
            }
            MainEvent::TerminateWindow { .. } => {
                if let Some(window) = window {
                    window.surface_destroyed();
                }
            }
            MainEvent::WindowResized { .. }
            | MainEvent::ConfigChanged { .. }
            | MainEvent::ContentRectChanged { .. }
            | MainEvent::InsetsChanged { .. } => {
                if let Some(window) = window {
                    window.geometry_changed();
                }
            }
            MainEvent::RedrawNeeded { .. } => {
                if let Some(window) = window {
                    window.request_redraw();
                }
            }
            MainEvent::GainedFocus => {
                if let Some(window) = window {
                    window.set_active(true);
                }
            }
            MainEvent::LostFocus => {
                if let Some(window) = window {
                    window.set_active(false);
                }
            }
            MainEvent::Start => self.notify_lifecycle(AppLifecyclePhase::Foreground),
            MainEvent::Resume { .. } => self.notify_lifecycle(AppLifecyclePhase::Active),
            MainEvent::Pause => self.notify_lifecycle(AppLifecyclePhase::Inactive),
            MainEvent::Stop => self.notify_lifecycle(AppLifecyclePhase::Background),
            MainEvent::LowMemory => {
                self.on_memory_warning.with(|callback| callback());
            }
            MainEvent::Destroy => {
                self.notify_lifecycle(AppLifecyclePhase::Disconnected);
                self.on_quit.with(|callback| callback());
                if let Some(window) = window {
                    window.close();
                }
                self.quit.set(true);
            }
            MainEvent::InputAvailable | MainEvent::SaveState { .. } => {}
            _ => {}
        }
    }

    fn notify_lifecycle(&self, phase: AppLifecyclePhase) {
        self.on_lifecycle.with(|callback| callback(phase));
    }

    fn handle_input(&self) {
        let Some(window) = self.window() else {
            return;
        };
        let Ok(mut events) = self.app.input_events_iter() else {
            return;
        };
        while events.next(|event| match event {
            InputEvent::MotionEvent(motion) => {
                window.handle_motion(motion);
                InputStatus::Handled
            }
            InputEvent::KeyEvent(key) => {
                if keys::is_back(key) {
                    // Aspen fork: the key goes back when it goes up, as Android's own back does;
                    // a back no element claims is handed to Android (`back.rs`).
                    if key.action() == KeyAction::Up
                        && back::key_is_back(&self.app)
                        && window.handle_back(back::Step::Committed)
                    {
                        back::system_back(&self.app);
                    }
                    return InputStatus::Handled;
                }
                match keys::translate(key).map(|input| window.handle_key(input)) {
                    Some(true) => InputStatus::Handled,
                    Some(false) | None => InputStatus::Unhandled,
                }
            }
            InputEvent::TextEvent(state) => {
                window.handle_text_event(state);
                InputStatus::Handled
            }
            InputEvent::TextAction(action) => {
                window.handle_text_action(*action);
                InputStatus::Handled
            }
            _ => InputStatus::Unhandled,
        }) {}
    }

    /// How long the loop may sleep before the next frame is due; `None` blocks until an event.
    /// Aspen fork: the steps of back `GpuiActivity` queued (`back.rs`). A committed back with no
    /// window, or that no element claims, is Android's.
    fn handle_back(&self) {
        let window = self.window();
        for step in back::take() {
            let unclaimed = match &window {
                Some(window) => window.handle_back(step),
                None => step == back::Step::Committed,
            };
            log::debug!("back {step:?}, unclaimed: {unclaimed}");
            if unclaimed {
                back::system_back(&self.app);
            }
        }
    }

    /// Aspen fork: tells the app of pointers `GpuiActivity` reported since it was last told.
    fn handle_pointers(&self) {
        let current = pointers::current();
        if self.pointers.replace(current) != current {
            self.on_pointers_change.with(|callback| callback());
        }
    }

    fn frame_wait(&self, window: Option<&WindowShared>) -> Option<Duration> {
        window
            .filter(|window| window.frame_wanted())
            .map(|_| MIN_FRAME_SPACING.saturating_sub(self.last_frame.get().elapsed()))
    }

    fn flush_text_input(&self) {
        if let Some(window) = self.window() {
            window.flush_text_input();
        }
    }

    fn run_frame_if_due(&self) {
        let Some(window) = self.window() else {
            return;
        };
        if window.frame_wanted() && self.frame_wait(Some(&window)) == Some(Duration::ZERO) {
            self.last_frame.set(Instant::now());
            window.run_frame();
        }
    }
}

/// Dark when the system is in night mode.
pub(crate) fn appearance_of(app: &AndroidApp) -> WindowAppearance {
    match app.config().ui_mode_night() {
        ndk::configuration::UiModeNight::Yes => WindowAppearance::Dark,
        _ => WindowAppearance::Light,
    }
}

struct AndroidKeyboardLayout;

impl PlatformKeyboardLayout for AndroidKeyboardLayout {
    fn id(&self) -> &str {
        "android-default"
    }

    fn name(&self) -> &str {
        "Android"
    }
}

/// Scroll feel of Android's `OverScroller`; GPUI's other defaults are close to the platform's
/// (8 dp touch slop, 500 ms long press).
struct AndroidGestures;

impl PlatformGestures for AndroidGestures {
    fn tuning(&self) -> GestureTuning {
        GestureTuning {
            scroll_physics: ScrollPhysics::android(),
            ..GestureTuning::default()
        }
    }
}

/// An error result for a service that the Kotlin shell has to provide.
fn needs_kotlin_shell<T>(what: &str) -> Result<T> {
    Err(anyhow!(
        "{what} needs the Kotlin shell, which is not wired up yet"
    ))
}

fn unsupported_task<T: 'static>(what: &'static str) -> Task<Result<T>> {
    Task::ready(needs_kotlin_shell(what))
}

impl Platform for AndroidPlatform {
    fn platform_info(&self) -> gpui::PlatformInfo {
        gpui::PlatformInfo {
            os: gpui::OperatingSystem::Android,
            target: gpui::PlatformTarget::Native,
        }
    }

    fn background_executor(&self) -> BackgroundExecutor {
        self.0.background_executor.clone()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.0.foreground_executor.clone()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.0.text_system.clone()
    }

    /// Runs the activity's main loop until it is destroyed or the app quits.
    ///
    /// `on_finish_launching` runs once the activity has a native window, so the app can open its
    /// window right away.
    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        let state = &self.0;
        let mut launch = Some(on_finish_launching);
        let mut more_queued = false;
        while !state.quit.get() {
            let window = state.window();
            let timeout = if more_queued {
                Some(Duration::ZERO)
            } else {
                state.frame_wait(window.as_deref())
            };
            drop(window);

            state
                .app
                .poll_events(timeout, |event| state.handle_poll_event(event));
            state.flush_text_input();
            state.handle_input();
            state.handle_back(); // Aspen fork
            state.handle_pointers(); // Aspen fork

            if launch.is_some() && state.app.native_window().is_some() {
                if let Some(launch) = launch.take() {
                    launch();
                }
            }
            more_queued = state.run_main_queue();
            state.run_frame_if_due();
            state.flush_text_input();
        }
    }

    fn quit(&self) {
        self.0.quit.set(true);
    }

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<std::ffi::OsString>) {
        log::warn!("restart is not supported on Android");
    }

    fn activate(&self, _ignoring_other_apps: bool) {}

    fn hide(&self) {}

    fn hide_other_apps(&self) {}

    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![self.0.display.clone()]
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.0.display.clone())
    }

    fn on_displays_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn active_window(&self) -> Option<AnyWindowHandle> {
        self.0.window_handle.get()
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        _options: WindowParams,
    ) -> Result<Box<dyn PlatformWindow>> {
        if self.0.window().is_some() {
            return Err(anyhow!("an Android activity has exactly one window"));
        }
        let shared = WindowShared::new(self.0.app.clone(), self.0.display.clone())?;
        *self.0.window.borrow_mut() = Some(Rc::downgrade(&shared));
        self.0.window_handle.set(Some(handle));
        Ok(Box::new(AndroidWindow::new(shared)))
    }

    fn window_appearance(&self) -> WindowAppearance {
        appearance_of(&self.0.app)
    }

    // Aspen fork: an `ACTION_VIEW` intent, which upstream leaves to a Kotlin shell.
    fn open_url(&self, url: &str) {
        browse::open(&self.0.app, url);
    }

    fn on_open_urls(&self, _callback: Box<dyn FnMut(Vec<String>)>) {}

    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        unsupported_task("registering a URL scheme (an intent filter in the manifest)")
    }

    fn prompt_for_paths(
        &self,
        _options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (sender, receiver) = oneshot::channel();
        sender
            .send(needs_kotlin_shell(
                "the storage access framework file picker",
            ))
            .ok();
        receiver
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        let (sender, receiver) = oneshot::channel();
        sender
            .send(needs_kotlin_shell(
                "the storage access framework file saver",
            ))
            .ok();
        receiver
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }

    fn reveal_path(&self, _path: &Path) {}

    fn open_with_system(&self, path: &Path) {
        log::warn!("open_with_system({path:?}) needs an intent from the Kotlin shell");
    }

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.0.on_quit.set(callback);
    }

    fn on_reopen(&self, _callback: Box<dyn FnMut()>) {}

    fn on_system_sleep(&self, _callback: Box<dyn FnMut()>) {}

    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {}

    fn on_app_lifecycle(&self, callback: Box<dyn FnMut(AppLifecyclePhase)>) {
        self.0.on_lifecycle.set(callback);
    }

    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        self.0.on_memory_warning.set(callback);
    }

    fn gestures(&self) -> Option<Rc<dyn PlatformGestures>> {
        Some(Rc::new(AndroidGestures))
    }

    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {}

    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {}

    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {}

    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {}

    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {}

    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }

    fn on_thermal_state_change(&self, _callback: Box<dyn FnMut()>) {}

    fn pointers(&self) -> Option<Pointers> {
        self.0.pointers.get()
    }

    fn on_pointers_change(&self, callback: Box<dyn FnMut()>) {
        self.0.on_pointers_change.set(callback);
    }

    fn prevent_idle_sleep(&self, _reason: &str) -> Task<Result<ActivityGuard>> {
        // FLAG_KEEP_SCREEN_ON is a window flag; the screen is the only thing worth holding.
        Task::ready(Ok(ActivityGuard::noop()))
    }

    fn app_path(&self) -> Result<PathBuf> {
        Ok(std::env::current_exe()?)
    }

    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        Err(anyhow!(
            "an Android app has no auxiliary executable {name:?}"
        ))
    }

    fn set_cursor_style(&self, _style: CursorStyle) {}

    fn hide_cursor_until_mouse_moves(&self) {}

    fn is_cursor_visible(&self) -> bool {
        false
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        true
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        clipboard::read(&self.0.app).map(ClipboardItem::new_string)
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        if let Some(text) = item.text() {
            clipboard::write(&self.0.app, &text);
        }
    }

    fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
        unsupported_task("credential storage (the Android Keystore)")
    }

    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }

    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(AndroidKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}
