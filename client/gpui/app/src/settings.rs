//! The caller's settings (`SettingsDialog.tsx`), in the TypeScript client's order of what this
//! client has: their account, the accounts this install holds, audio and video (on the builds
//! with calls), notifications, the desktop app's (where its shell offers them,
//! `background::settings_section`), the language shown, appearance, messages, privacy, the people
//! they blocked, the other servers they use, and developer mode, with About Aspen and Sign out at
//! the foot. Each setting is kept where the TypeScript client keeps it: on this install (the
//! palette, the colour scheme, the contrast, the language until the account's is read, whether
//! several accounts are held, the desktop app's in `background.json`), on this device as a device
//! preference, or with the account as an account preference, which every device of theirs follows
//! (`preferences.md`).

use crate::avatar::{AvatarSize, avatar};
use crate::dialogs::{self, Enter};
use crate::failure::failure_text;
use crate::home::AccountSummary;
use crate::icons::Icon;
use crate::manage::hint;
use crate::message_text::{self, MessageText};
use crate::named_menu::NamedDropdownMenu as _;
use crate::root::AccountsHandle;
use crate::settings_search::{Pick, Setting, SettingDialog, Surface, anchor};
use crate::spoken;
use crate::step_slider::{StepSlider, Value};
use crate::theme::{self, ActiveTokens as _, Choices, ContrastChoice, Look, Palette, SchemeChoice};
use aspen_client_api::EmailPolicy;
use aspen_client_core::accounts::MAX_ACCOUNTS;
use aspen_client_core::deployments::Deployments;
use aspen_client_core::i18n::{self, ACCENTED, AUTOMATIC, MIRRORED, tr};
use aspen_client_core::identity::{handle_of, shown_name};
use aspen_client_core::net::Storage;
use aspen_client_core::preferences::{
    ANNOUNCE_MESSAGES, AccountPreference, AccountValue, DESKTOP_NOTIFICATIONS, DEVELOPER_MODE,
    DevicePreference, EMOTICON_EMOJI, ID_WIZARD, LANGUAGE, MAX_MOTION_SPEED, MESSAGE_SPACING,
    MESSAGE_SPACINGS, MESSAGE_TEXT_SIZE, MESSAGE_TEXT_SIZES, MOTION_SPEED, NAME_COLORS,
    NOTIFICATION_SOUNDS, TYPING_NOTICES,
};
use aspen_client_core::profile::finds;
use aspen_client_core::sync::Sync;
use aspen_client_io::Io;
use aspen_wire::UserId;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon as KitIcon, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Serialize;
use std::rc::Rc;

pub fn open(
    sync: &Sync,
    io: &Io,
    deployments: &Deployments<Sync>,
    accounts: &AccountsHandle,
    #[cfg(calls)] calls: &Entity<crate::calls::live::Calls>,
    window: &mut Window,
    cx: &mut App,
) {
    #[cfg(calls)]
    let audio = AudioSettings::new(sync, calls, cx);
    #[cfg(target_family = "wasm")]
    let audio = cx.new(crate::sounds::web_speakers::Speakers::new);
    crate::settings_search::Reveal::install(cx);
    let settings = cx.new(|cx| {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr::setting_search::placeholder()));
        let searching = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        Settings {
            sync: sync.clone(),
            io: io.clone(),
            other_servers: cx.new(|cx| crate::servers::OtherServers::new(deployments.clone(), cx)),
            bot_offers: cx
                .new(|cx| crate::bots::offers::BotOffers::new(sync.clone(), io.clone(), cx)),
            accounts: accounts.clone(),
            confirming_off: false,
            confirming_sign_out: None,
            #[cfg(any(calls, target_family = "wasm"))]
            audio,
            search,
            scroll: ScrollHandle::new(),
            surface: Surface::default(),
            email_policy: None,
            sliders: Sliders::new(window, cx),
            fonts: fonts_section(cx),
            planes: Default::default(),
            _searching: searching,
        }
    });
    // Read each time Settings opens, since the deployment's administrators may change it. One
    // that cannot be read offers no email, so nothing is offered that it would refuse.
    let client = sync.client().clone();
    settings.update(cx, |_, cx| {
        cx.spawn(async move |settings, cx| {
            let policy = client
                .deployment_profile()
                .await
                .ok()
                .and_then(|profile| profile.email);
            let _ = settings.update(cx, |settings, cx| {
                settings.email_policy = policy;
                cx.notify();
            });
        })
        .detach()
    });
    dialogs::open(window, cx, Enter::Nothing, move |dialog, window, _| {
        // Wide enough for its sections to stand in three columns, as the TypeScript client's
        // `columnPlanesModalClass` is, within the window.
        dialog
            .w(window.rem_size() * 72.)
            .title(tr::settings::title())
            .child(settings.clone())
    });
}

/// The Fonts section, where this build keeps a font library and the app has said where.
fn fonts_section(cx: &mut App) -> Option<AnyView> {
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "macos",
        target_family = "wasm"
    ))]
    if crate::fonts::library::installed(cx)
        && let Some(storage) = cx.try_global::<InstallStorage>()
    {
        let storage = storage.0.clone();
        return Some(
            cx.new(|cx| crate::fonts::section::FontsSection::new(storage, cx))
                .into(),
        );
    }
    let _ = cx;
    None
}

/// The storage this install keeps the palette, scheme, and contrast in.
struct InstallStorage(Rc<dyn Storage>);

impl Global for InstallStorage {}

/// Gives Settings the storage the colours chosen are kept in; called as the app opens.
pub fn install(storage: Rc<dyn Storage>, cx: &mut App) {
    cx.set_global(InstallStorage(storage));
}

pub struct Settings {
    sync: Sync,
    io: Io,
    other_servers: Entity<crate::servers::OtherServers>,
    /// Bots others offer the user, read as Settings opens.
    bot_offers: Entity<crate::bots::offers::BotOffers>,
    /// The window's accounts, which the Accounts section lists and signing out signs out of.
    accounts: AccountsHandle,
    /// Turning several accounts off was pressed, and waits to be confirmed.
    confirming_off: bool,
    /// The account whose Sign out was pressed once, which a second press signs out of.
    confirming_sign_out: Option<String>,
    #[cfg(calls)]
    audio: AudioSettings,
    /// The speakers the browser lists.
    #[cfg(target_family = "wasm")]
    audio: Entity<crate::sounds::web_speakers::Speakers>,
    /// The settings search's field (`settings_search`).
    search: Entity<InputState>,
    /// The sections' scroller, which a setting the search picked is scrolled to the middle of.
    scroll: ScrollHandle,
    surface: Surface,
    /// What the deployment does with email, read as Settings opens; `None` until it answers.
    email_policy: Option<EmailPolicy>,
    /// Appearance's sliders: the zoom, the message text size, the message spacing, and the
    /// animation speed.
    sliders: Sliders,
    /// The Fonts section, where this build keeps a font library (`fonts::library`).
    fonts: Option<AnyView>,
    /// The sections, in two or three columns where Settings is wide enough.
    planes: crate::plane_columns::PlaneColumns,
    _searching: Subscription,
}

struct Sliders {
    zoom: StepSlider,
    text_size: StepSlider,
    spacing: StepSlider,
    motion: StepSlider,
}

impl Sliders {
    fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            zoom: StepSlider::steps(
                crate::zoom::STEPS.len(),
                |_, at, window, cx| {
                    crate::zoom::set(crate::zoom::STEPS[at], window, cx);
                    Task::ready(())
                },
                window,
                cx,
            ),
            text_size: StepSlider::steps(
                MESSAGE_TEXT_SIZES.len(),
                |settings, at, window, cx| {
                    settings.write_account(&MESSAGE_TEXT_SIZE, &MESSAGE_TEXT_SIZES[at], window, cx)
                },
                window,
                cx,
            ),
            spacing: StepSlider::steps(
                MESSAGE_SPACINGS.len(),
                |settings, at, window, cx| {
                    settings.write_account(&MESSAGE_SPACING, &MESSAGE_SPACINGS[at], window, cx)
                },
                window,
                cx,
            ),
            motion: StepSlider::range(
                0.,
                MAX_MOTION_SPEED as f32,
                MOTION_STEP,
                |settings, speed, window, cx| {
                    settings.write_account(&MOTION_SPEED, &f64::from(speed), window, cx)
                },
                window,
                cx,
            ),
        }
    }
}

/// How finely the animation speed is set (`MotionSpeedSlider.tsx`).
const MOTION_STEP: f32 = 0.25;

/// The animation speed in words: Off, Normal, or a multiple of the normal (`1.5×`).
fn motion_words(speed: f32) -> String {
    if speed == 0. {
        tr::settings::motion_off()
    } else if speed == 1. {
        tr::settings::motion_normal()
    } else {
        tr::settings::motion_times(i18n::number(speed))
    }
}

/// What Audio and video draws from: the account's calls, whose devices are kept current while
/// Settings is open, and the input and output volumes' sliders.
#[cfg(calls)]
struct AudioSettings {
    calls: Entity<crate::calls::live::Calls>,
    input: Entity<gpui_kit::component::slider::SliderState>,
    output: Entity<gpui_kit::component::slider::SliderState>,
    _devices: crate::calls::live::DeviceWatch,
}

#[cfg(calls)]
impl AudioSettings {
    fn new(sync: &Sync, calls: &Entity<crate::calls::live::Calls>, cx: &mut App) -> AudioSettings {
        use crate::calls::devices::volume_slider;
        use aspen_client_core::preferences::{INPUT_VOLUME, OUTPUT_VOLUME};
        AudioSettings {
            calls: calls.clone(),
            input: volume_slider(INPUT_VOLUME, sync, calls, cx),
            output: volume_slider(OUTPUT_VOLUME, sync, calls, cx),
            _devices: calls.update(cx, |calls, cx| calls.watch_devices(cx)),
        }
    }
}

/// Where the settings search finds the choice of the speaker notification sounds play through.
#[cfg(any(calls, target_family = "wasm"))]
fn notification_speaker(select: AnyElement, cx: &App) -> AnyElement {
    anchor(Setting::UserAudioNotificationOutput, select, cx)
}

/// How H.264 videos play, and the download of Cisco's codec where none is there (`h264`), on the
/// builds that look for it.
#[cfg(calls)]
fn h264_entry(cx: &App) -> Option<AnyElement> {
    #[cfg(target_os = "linux")]
    return crate::h264::Entry::in_settings(cx).map(|entry| {
        anchor(
            Setting::UserAudioH264,
            crate::manage::labelled(tr::openh264::heading().into(), entry),
            cx,
        )
    });
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        None
    }
}

/// Whether Settings has H.264's entry (`h264::has_entry`).
fn h264_offered(cx: &App) -> bool {
    #[cfg(all(calls, target_os = "linux"))]
    return crate::h264::has_entry(cx);
    #[cfg(not(all(calls, target_os = "linux")))]
    {
        let _ = cx;
        false
    }
}

/// Which spell checker is used and what it checks (`spelling::Entry`), on the builds that look for
/// one the system may lack.
fn spelling_entry(cx: &App) -> Option<AnyElement> {
    #[cfg(target_os = "linux")]
    return crate::spelling::Entry::in_settings(cx).map(|entry| {
        anchor(
            Setting::UserLanguageSpelling,
            crate::manage::labelled(tr::spelling::heading().into(), entry),
            cx,
        )
    });
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cx;
        None
    }
}

/// A section of Settings: a heading over what it holds.
pub(crate) fn section(id: &'static str, heading: String, cx: &App) -> Stateful<Div> {
    let tokens = cx.tokens();
    v_flex()
        .id(id)
        .role(Role::Group)
        .aria_label(heading.clone())
        .gap_2()
        .p_3()
        .rounded_lg()
        .bg(tokens.surface_raised)
        .child(
            spoken::heading(SharedString::from(format!("{id}-heading")), 3, heading)
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tokens.ink_muted),
        )
}

/// Choices offered as radio buttons under a label, which names their group, anchored as
/// `setting` for the settings search.
fn radio_choices(
    id: &'static str,
    setting: Setting,
    label: String,
    options: Vec<String>,
    selected: Option<usize>,
    on_choose: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let choices = v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(label.clone()),
        )
        .child(
            div()
                .id(SharedString::from(format!("{id}-group")))
                .role(Role::RadioGroup)
                .aria_label(label)
                .child(
                    RadioGroup::horizontal(id)
                        .children(
                            options
                                .into_iter()
                                .enumerate()
                                .map(|(at, option)| Radio::new((id, at)).label(option)),
                        )
                        .selected_index(selected)
                        .on_click(move |at, window, cx| on_choose(*at, window, cx)),
                ),
        );
    anchor(setting, choices, cx)
}

/// A checkbox with a hint beneath it, anchored as `setting` for the settings search.
pub(crate) fn toggle(
    id: &'static str,
    setting: Setting,
    label: String,
    detail: String,
    checked: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    anchor(
        setting,
        choice(id, label, detail, checked, false, on_change, cx),
        cx,
    )
}

/// Asks the browser to allow notifications, and keeps them on where it does.
#[cfg(target_family = "wasm")]
fn ask_to_notify(keep: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
    crate::notify::ask(
        move |allowed, cx| keep(allowed == crate::notify::Allowed::Yes, cx),
        cx,
    );
}

/// Only a browser asks: elsewhere notifications are allowed, or not shown at all.
#[cfg(not(target_family = "wasm"))]
fn ask_to_notify(keep: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
    keep(false, cx);
}

/// A checkbox with a hint beneath it (`ChoiceCheckbox`), which takes no press while `disabled`.
pub(crate) fn choice(
    id: &'static str,
    label: String,
    detail: String,
    checked: bool,
    disabled: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    v_flex()
        .gap_1()
        .child(
            Checkbox::new(id)
                .label(label)
                .checked(checked)
                .disabled(disabled)
                .on_click(move |checked, window, cx| on_change(*checked, window, cx)),
        )
        .child(hint(detail, cx).pl(px(24.)))
}

/// How large the whole window is drawn (`ZoomSlider.tsx`), stepping through the zoom's steps as
/// Ctrl + and Ctrl − do. Where the app has no zoom of its own, what zooms it instead.
fn zoom_choice(slider: &StepSlider, window: &mut Window, cx: &mut App) -> AnyElement {
    if !crate::zoom::AVAILABLE {
        let instead = if cfg!(target_os = "ios") {
            tr::settings::zoom_on_ios()
        } else if cfg!(target_os = "android") {
            tr::settings::zoom_on_android()
        } else {
            tr::settings::zoom_in_browser()
        };
        return hint(instead, cx).into_any_element();
    }
    let percent = |factor: f32| i18n::percent((factor * 100.).round() as u32);
    let current = crate::zoom::nearest_step(window.zoom());
    let shown = slider.shown(current as f32).round() as usize;
    let key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    slider
        .element(
            "settings-zoom",
            tr::settings::zoom(),
            current as f32,
            Value::said(percent(
                crate::zoom::STEPS[shown.min(crate::zoom::STEPS.len() - 1)],
            )),
            window,
            cx,
        )
        .child(hint(tr::settings::zoom_keys_hint(key), cx))
        .into_any_element()
}

fn palette_name(palette: Palette) -> String {
    match palette {
        Palette::Aspen => tr::palettes::aspen(),
        Palette::Dusk => tr::palettes::dusk(),
        Palette::Ember => tr::palettes::ember(),
        Palette::Sakura => tr::palettes::sakura(),
        Palette::Orchid => tr::palettes::orchid(),
        Palette::Lagoon => tr::palettes::lagoon(),
        Palette::Glacier => tr::palettes::glacier(),
        Palette::Harbor => tr::palettes::harbor(),
        Palette::Parchment => tr::palettes::parchment(),
        Palette::Citrus => tr::palettes::citrus(),
        Palette::Arcade => tr::palettes::arcade(),
        Palette::Graphite => tr::palettes::graphite(),
    }
}

/// What a beta translation asks of its reader, its link opening the project's issue tracker
/// where the build names one (`languageBetaHint` in `LanguageSection.tsx`).
fn beta_hint(cx: &App) -> AnyElement {
    let Some(issues) = crate::about::shipped(cx).map(|shipped| shipped.issues) else {
        return hint(
            tr::settings::language_beta_hint(tr::settings::language_beta_link()),
            cx,
        )
        .into_any_element();
    };
    let pieces = i18n::parts(
        tr::settings::LANGUAGE_BETA_HINT,
        &[("link", i18n::Value::Slot)],
    )
    .into_iter()
    .map(|part| match part {
        i18n::Part::Text(text) => div().child(text).into_any_element(),
        i18n::Part::Slot(_) => Button::new("language-beta-link")
            .link()
            .label(tr::settings::language_beta_link())
            .on_click(move |_, _, cx| cx.open_url(issues))
            .into_any_element(),
    });
    div()
        .flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_baseline()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .children(pieces)
        .into_any_element()
}

/// A language's name in itself, as its speakers would look for it, and marked when its
/// translation is in beta (`nativeName` in `LanguageSection.tsx`).
fn language_name(tag: &str) -> String {
    match tag {
        ACCENTED => tr::settings::pseudo_accented(),
        MIRRORED => tr::settings::pseudo_mirrored(),
        "en" => "English".to_owned(),
        "es" => tr::settings::language_beta("Español (Latinoamérica)"),
        other => other.to_owned(),
    }
}

impl Settings {
    fn set_device<T: Serialize>(
        &self,
        preference: &DevicePreference<T>,
        value: &T,
        cx: &mut Context<Self>,
    ) {
        self.sync.set_device_preference(preference, value);
        cx.notify();
    }

    /// Writes an account preference, saying in a toast why the deployment refused it. The write
    /// outlives Settings, so closing it straight after a change keeps the change.
    fn set_account<T: Serialize>(
        &mut self,
        preference: &AccountPreference<T>,
        value: &T,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.write_account(preference, value, window, cx).detach();
    }

    /// [`Settings::set_account`], done once the deployment has answered.
    fn write_account<T: Serialize>(
        &mut self,
        preference: &AccountPreference<T>,
        value: &T,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let values = vec![AccountValue::new(preference, value)];
        let sync = self.sync.clone();
        let settings = cx.entity().downgrade();
        window.spawn(cx, async move |cx| {
            let answer = sync.set_account_preferences(&values).await;
            let _ = cx.update(|window, cx| {
                if let Err(error) = answer {
                    let problem = failure_text(&error, sync.client().base_url());
                    window.push_notification(problem, cx);
                }
                let _ = settings.update(cx, |_, cx| cx.notify());
            });
        })
    }

    fn choose_look(
        &mut self,
        change: impl FnOnce(&mut Choices),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut choices = cx.global::<Look>().choices;
        change(&mut choices);
        if let Some(storage) = cx.try_global::<InstallStorage>() {
            choices.store(&*storage.0);
        }
        theme::apply(choices, window.appearance(), cx);
        cx.notify();
    }

    fn choose_language(&mut self, choice: String, window: &mut Window, cx: &mut Context<Self>) {
        crate::language::choose(&choice, cx);
        self.set_account(&LANGUAGE, &choice, window, cx);
    }

    /// Signs this account out at home and at every deployment it uses from there; the window's
    /// root moves to the next account, or to signing in (`AccountsHandle::sign_out`). Settings
    /// closes as the requests start, which are left to run on their own.
    fn sign_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_all_dialogs(cx);
        let accounts = self.accounts.clone();
        accounts.sign_out(accounts.account(), window, cx);
    }

    /// Whether the account section offers Email (`email::offered`).
    fn email_offered(&self) -> bool {
        crate::email::offered(self.email_policy.as_ref(), self.sync.store().me())
    }

    /// Takes the reader to what the search picked: empties the field, which brings the sections
    /// back, and reveals the setting among them, or in the dialog it lives in, opened over them.
    fn go(&mut self, pick: Pick<()>, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        match pick.dialog {
            None => crate::settings_search::Reveal::go(
                pick.setting,
                self.scroll.clone(),
                &self.surface,
                window,
                cx,
            ),
            Some(SettingDialog::Security) => {
                let (sync, io, accounts) = (&self.sync, &self.io, &self.accounts);
                crate::security::open(sync, io, accounts, Some(pick.setting), window, cx)
            }
            Some(SettingDialog::Email) => {
                crate::email::open(&self.sync, &self.io, Some(pick.setting), window, cx)
            }
        }
    }

    fn account(&self, cx: &mut Context<Self>) -> AnyElement {
        let me = self.sync.store().me().cloned();
        let (sync, io) = (self.sync.clone(), self.io.clone());
        let (security_sync, security_io, accounts) =
            (self.sync.clone(), self.io.clone(), self.accounts.clone());
        let (email_sync, email_io) = (self.sync.clone(), self.io.clone());
        let email = self.email_offered();
        section("settings-account", tr::settings::account(), cx)
            .children(me.map(|me| {
                let name = shown_name(&me).to_owned();
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(avatar(&name, me.icon, AvatarSize::Lg, &self.sync, cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(div().font_weight(FontWeight::MEDIUM).truncate().child(name))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.tokens().ink_muted)
                                    .truncate()
                                    .child(handle_of(&me)),
                            ),
                    )
                    .child(
                        Button::new("settings-edit-profile")
                            .outline()
                            .icon(Icon::PencilSimple)
                            .label(tr::profile::edit())
                            .on_click(move |_, window, cx| {
                                crate::edit_profile::open(&sync, &io, window, cx)
                            }),
                    )
            }))
            .child(anchor(
                Setting::UserSecurity,
                div().child(
                    Button::new("settings-security")
                        .outline()
                        .icon(Icon::ShieldCheck)
                        .label(tr::security::open())
                        .on_click(move |_, window, cx| {
                            let (sync, io) = (&security_sync, &security_io);
                            crate::security::open(sync, io, &accounts, None, window, cx)
                        }),
                ),
                cx,
            ))
            .when(email, |section| {
                section.child(anchor(
                    Setting::UserEmail,
                    div().child(
                        Button::new("settings-email")
                            .outline()
                            .icon(Icon::EnvelopeSimple)
                            .label(tr::email::open())
                            .on_click(move |_, window, cx| {
                                crate::email::open(&email_sync, &email_io, None, window, cx)
                            }),
                    ),
                    cx,
                ))
            })
            .into_any_element()
    }

    /// The microphone and how loud it is sent, the speaker and how loud the call plays, and the
    /// camera (`AudioSection`).
    #[cfg(calls)]
    fn audio(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::calls::devices::{Kind, device_select, volume};
        let AudioSettings {
            calls,
            input,
            output,
            _devices,
        } = &self.audio;
        let capabilities = crate::calls::CAPABILITIES;
        section("settings-audio", tr::settings::audio(), cx)
            .when(capabilities.audio_device_choice, |section| {
                section.child(anchor(
                    Setting::UserAudioMicrophone,
                    device_select(Kind::Microphone, &self.sync, calls, cx),
                    cx,
                ))
            })
            .when(capabilities.input_volume, |section| {
                section.child(anchor(
                    Setting::UserAudioInputVolume,
                    volume(tr::voice::input_volume(), input, cx),
                    cx,
                ))
            })
            .when(capabilities.audio_device_choice, |section| {
                section.child(anchor(
                    Setting::UserAudioSpeaker,
                    device_select(Kind::Speaker, &self.sync, calls, cx),
                    cx,
                ))
            })
            .child(anchor(
                Setting::UserAudioOutputVolume,
                volume(tr::voice::output_volume(), output, cx),
                cx,
            ))
            .child(notification_speaker(
                device_select(Kind::NotificationSpeaker, &self.sync, calls, cx),
                cx,
            ))
            .child(anchor(
                Setting::UserAudioCamera,
                device_select(Kind::Camera, &self.sync, calls, cx),
                cx,
            ))
            .children(h264_entry(cx))
            .into_any_element()
    }

    /// The speaker notification sounds play through: a browser's build makes no calls, so it has
    /// no other device to choose.
    #[cfg(target_family = "wasm")]
    fn audio(&self, cx: &mut Context<Self>) -> AnyElement {
        let select = crate::sounds::web_speakers::notification_speaker(&self.sync, &self.audio, cx);
        section("settings-audio", tr::settings::audio(), cx)
            .child(notification_speaker(select, cx))
            .into_any_element()
    }

    /// How this install tells the user of what their notification settings ask for
    /// (`NotificationsSection`): the system's notifications, which the browser must allow and
    /// the phones do not show, and a sound.
    fn notifications(&self, cx: &mut Context<Self>) -> AnyElement {
        use crate::notify::{Allowed, OFFERED, allowed};
        let preferences = self.sync.preferences();
        let (desktop, sounds) = (
            preferences.device(&DESKTOP_NOTIFICATIONS),
            preferences.device(&NOTIFICATION_SOUNDS),
        );
        drop(preferences);
        let allowed = allowed();
        let (supported, denied) = (allowed != Allowed::Unsupported, allowed == Allowed::Denied);
        let hint = if !supported {
            tr::notifications::desktop_unsupported()
        } else if denied {
            tr::notifications::desktop_denied()
        } else {
            tr::notifications::desktop_hint()
        };
        let view = cx.entity().downgrade();
        let sounds_view = view.clone();
        section("settings-notifications", tr::notifications::settings(), cx)
            .when(OFFERED, |section| {
                section.child(anchor(
                    Setting::UserNotificationsSystem,
                    choice(
                        "settings-desktop-notifications",
                        tr::notifications::desktop(),
                        hint,
                        desktop && supported && !denied,
                        !supported,
                        move |checked, _, cx| {
                            let view = view.clone();
                            let keep = move |on: bool, cx: &mut App| {
                                let _ = view.update(cx, |settings: &mut Settings, cx| {
                                    settings.set_device(&DESKTOP_NOTIFICATIONS, &on, cx)
                                });
                            };
                            match (checked, crate::notify::allowed()) {
                                (false, _) => keep(false, cx),
                                (true, Allowed::Yes) => keep(true, cx),
                                (true, Allowed::Denied | Allowed::Unsupported) => {
                                    // The browser decided; its answer shows beneath.
                                    keep(false, cx)
                                }
                                // The browser asks the user once; its answer decides whether
                                // this can be on.
                                (true, Allowed::NotAsked) => ask_to_notify(keep, cx),
                            }
                        },
                        cx,
                    ),
                    cx,
                ))
            })
            .child(toggle(
                "settings-notification-sounds",
                Setting::UserNotificationsSounds,
                tr::notifications::sounds(),
                tr::notifications::sounds_hint(),
                sounds,
                move |checked, _, cx| {
                    let _ = sounds_view.update(cx, |settings: &mut Settings, cx| {
                        settings.set_device(&NOTIFICATION_SOUNDS, &checked, cx)
                    });
                },
                cx,
            ))
            .into_any_element()
    }

    fn language(&self, cx: &mut Context<Self>) -> AnyElement {
        let choice = crate::language::choice(cx);
        let automatic =
            tr::settings::language_automatic(language_name(crate::language::automatic().language));
        let options: Vec<(String, String)> = std::iter::once((AUTOMATIC.to_owned(), automatic))
            .chain(
                i18n::languages()
                    .into_iter()
                    .map(|tag| (tag.to_owned(), language_name(tag))),
            )
            .collect();
        let shown = options
            .iter()
            .find(|(tag, _)| *tag == choice)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| choice.clone());
        let view = cx.entity().downgrade();
        let beta = i18n::shown().language == "es";
        section("settings-language", tr::settings::language(), cx)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr::settings::language_label()),
            )
            .child(
                h_flex().child(
                    Button::new("settings-language-choice")
                        .outline()
                        .label(shown)
                        .icon(KitIcon::new(Icon::CaretDown).xsmall())
                        .accessibility_label(tr::settings::language_label())
                        .named_menu(tr::settings::language_label(), move |menu, _, _| {
                            options.iter().fold(menu, |menu, (tag, name)| {
                                let (view, tag) = (view.clone(), tag.clone());
                                menu.item(
                                    PopupMenuItem::new(name.clone())
                                        .checked(tag == choice)
                                        .on_click(move |_, window, cx| {
                                            let _ =
                                                view.update(cx, |settings: &mut Settings, cx| {
                                                    settings.choose_language(
                                                        tag.clone(),
                                                        window,
                                                        cx,
                                                    )
                                                });
                                        }),
                                )
                            })
                        }),
                ),
            )
            .child(hint(tr::settings::language_hint(), cx))
            .when(beta, |section| section.child(beta_hint(cx)))
            .children(spelling_entry(cx))
            .into_any_element()
    }

    fn appearance(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let choices = cx.global::<Look>().choices;
        let preferences = self.sync.preferences();
        let (size, spacing, speed, name_colors) = (
            preferences.account(&MESSAGE_TEXT_SIZE),
            preferences.account(&MESSAGE_SPACING),
            preferences.account(&MOTION_SPEED),
            preferences.device(&NAME_COLORS),
        );
        drop(preferences);
        let sliders = &self.sliders;
        let size_at = MESSAGE_TEXT_SIZES
            .iter()
            .position(|step| *step == size)
            .unwrap_or_default();
        let spacing_at = MESSAGE_SPACINGS
            .iter()
            .position(|step| *step == spacing)
            .unwrap_or_default();
        // The preview follows the thumb while it moves, as the TypeScript client's does.
        let size_shown = MESSAGE_TEXT_SIZES[(sliders.text_size.shown(size_at as f32).round()
            as usize)
            .min(MESSAGE_TEXT_SIZES.len() - 1)];
        let spacing_shown = (sliders.spacing.shown(spacing_at as f32).round() as usize)
            .min(MESSAGE_SPACINGS.len() - 1);
        let text = MessageText::current(cx).at(size_shown, MESSAGE_SPACINGS[spacing_shown]);
        let speed_shown = sliders.motion.shown(speed as f32);
        let view = cx.entity().downgrade();
        let palettes = {
            let view = view.clone();
            Button::new("settings-palette")
                .outline()
                .label(palette_name(choices.palette))
                .icon(KitIcon::new(Icon::CaretDown).xsmall())
                .accessibility_label(tr::palette_label())
                .named_menu(tr::palette_label(), move |menu, _, _| {
                    Palette::ALL.into_iter().fold(menu, |menu, palette| {
                        let view = view.clone();
                        menu.item(
                            PopupMenuItem::new(palette_name(palette))
                                .checked(palette == choices.palette)
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |settings: &mut Settings, cx| {
                                        settings.choose_look(
                                            |chosen| chosen.palette = palette,
                                            window,
                                            cx,
                                        )
                                    });
                                }),
                        )
                    })
                })
        };
        const SCHEMES: [SchemeChoice; 3] = [
            SchemeChoice::System,
            SchemeChoice::Light,
            SchemeChoice::Dark,
        ];
        const CONTRASTS: [ContrastChoice; 3] = [
            ContrastChoice::System,
            ContrastChoice::Standard,
            ContrastChoice::More,
        ];
        let scheme_view = view.clone();
        let contrast_view = view.clone();
        let colors_view = view.clone();
        let spacing_names = [
            tr::settings::message_spacing_normal(),
            tr::settings::message_spacing_wide(),
            tr::settings::message_spacing_wider(),
        ];
        section("settings-appearance", tr::settings::appearance(), cx)
            .child(anchor(
                Setting::UserAppearancePalette,
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::palette_label()),
                    )
                    .child(h_flex().child(palettes)),
                cx,
            ))
            .child(radio_choices(
                "settings-scheme",
                Setting::UserAppearanceTheme,
                tr::theme_mode_label(),
                vec![
                    tr::theme_modes::system(),
                    tr::theme_modes::light(),
                    tr::theme_modes::dark(),
                ],
                SCHEMES.iter().position(|scheme| *scheme == choices.scheme),
                move |at, window, cx| {
                    let _ = scheme_view.update(cx, |settings: &mut Settings, cx| {
                        settings.choose_look(|chosen| chosen.scheme = SCHEMES[at], window, cx)
                    });
                },
                cx,
            ))
            .child(radio_choices(
                "settings-contrast",
                Setting::UserAppearanceContrast,
                tr::contrast_label(),
                vec![
                    tr::contrast_modes::system(),
                    tr::contrast_modes::standard(),
                    tr::contrast_modes::more(),
                ],
                CONTRASTS
                    .iter()
                    .position(|contrast| *contrast == choices.contrast),
                move |at, window, cx| {
                    let _ = contrast_view.update(cx, |settings: &mut Settings, cx| {
                        settings.choose_look(|chosen| chosen.contrast = CONTRASTS[at], window, cx)
                    });
                },
                cx,
            ))
            .child(hint(tr::contrast_hint(), cx))
            .child(anchor(
                Setting::UserAppearanceZoom,
                zoom_choice(&sliders.zoom, window, cx),
                cx,
            ))
            .child(anchor(
                Setting::UserAppearanceMessageTextSize,
                sliders
                    .text_size
                    .element(
                        "settings-text-size",
                        tr::settings::message_text_size(),
                        size_at as f32,
                        Value::said(tr::settings::message_text_size_value(size_shown)),
                        window,
                        cx,
                    )
                    .child(
                        text.scaled(
                            div()
                                .text_sm()
                                .child(tr::settings::message_text_size_sample()),
                        ),
                    )
                    .child(hint(tr::settings::message_text_size_hint(), cx)),
                cx,
            ))
            .child(anchor(
                Setting::UserAppearanceMessageSpacing,
                sliders
                    .spacing
                    .element(
                        "settings-spacing",
                        tr::settings::message_spacing(),
                        spacing_at as f32,
                        Value::said(spacing_names[spacing_shown].clone()),
                        window,
                        cx,
                    )
                    .child(
                        text.scaled(
                            v_flex()
                                .text_sm()
                                .gap(text.paragraph_gap(message_text::BODY))
                                .child(tr::settings::message_spacing_sample())
                                .child(tr::settings::message_spacing_sample_paragraph()),
                        ),
                    )
                    .child(hint(tr::settings::message_spacing_hint(), cx)),
                cx,
            ))
            .child(anchor(
                Setting::UserAppearanceMotionSpeed,
                sliders
                    .motion
                    .element(
                        "settings-motion",
                        tr::settings::motion_speed(),
                        speed as f32,
                        // Read out as a share of the normal speed, 0% for off, as the
                        // TypeScript client's is.
                        Value::said(motion_words(speed_shown))
                            .read_out(i18n::percent((speed_shown * 100.).round() as u32)),
                        window,
                        cx,
                    )
                    .child(hint(tr::settings::motion_hint(), cx)),
                cx,
            ))
            .child(toggle(
                "settings-name-colors",
                Setting::UserAppearanceNameColors,
                tr::settings::name_colors(),
                tr::settings::name_colors_hint(),
                name_colors,
                move |checked, _, cx| {
                    let _ = colors_view.update(cx, |settings: &mut Settings, cx| {
                        settings.set_device(&NAME_COLORS, &checked, cx)
                    });
                },
                cx,
            ))
            .when(crate::title_bar::CHOOSABLE, |section| {
                let storage = cx.global::<InstallStorage>().0.clone();
                section.child(toggle(
                    "settings-title-bar",
                    Setting::UserAppearanceTitleBar,
                    tr::settings::title_bar(),
                    tr::settings::title_bar_hint(),
                    crate::title_bar::chosen(&*storage),
                    move |checked, window, _| {
                        crate::title_bar::choose(checked, &*storage, window);
                        window.refresh();
                    },
                    cx,
                ))
            })
            .into_any_element()
    }

    fn account_toggle(
        &self,
        id: &'static str,
        setting: Setting,
        preference: &'static AccountPreference<bool>,
        label: String,
        detail: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.sync.preferences().account(preference);
        let view = cx.entity().downgrade();
        toggle(
            id,
            setting,
            label,
            detail,
            on,
            move |checked, window, cx| {
                let _ = view.update(cx, |settings: &mut Settings, cx| {
                    settings.set_account(preference, &checked, window, cx)
                });
            },
            cx,
        )
    }

    /// What helps with assistive technology: whether messages arriving in the conversation on
    /// screen are read out (`ANNOUNCE_MESSAGES`, `announce::Arrivals`), kept with this install.
    fn accessibility(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.sync.preferences().device(&ANNOUNCE_MESSAGES);
        let view = cx.entity().downgrade();
        section("settings-accessibility", tr::settings::accessibility(), cx)
            .child(toggle(
                "settings-announce-messages",
                Setting::UserAccessibilityAnnounce,
                tr::settings::announce_messages(),
                tr::settings::announce_messages_hint(),
                on,
                move |checked, _, cx| {
                    let _ = view.update(cx, |settings: &mut Settings, cx| {
                        settings.set_device(&ANNOUNCE_MESSAGES, &checked, cx)
                    });
                },
                cx,
            ))
            .into_any_element()
    }

    /// Whether this install holds several accounts, and which (`AccountsSection.tsx`). It is
    /// the install's choice rather than an account's, kept with the list of accounts.
    fn accounts(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.accounts.enabled(cx);
        let entries = self.accounts.entries(cx);
        let others = entries.len().saturating_sub(1);
        let view = cx.entity().downgrade();
        let hint = if cfg!(target_arch = "wasm32") {
            tr::accounts::use_several_hint_web()
        } else {
            tr::accounts::use_several_hint()
        };
        let several = toggle(
            "settings-use-several",
            Setting::UserAccountsUseSeveral,
            tr::accounts::use_several(),
            hint,
            enabled,
            move |on, window, cx| {
                let _ = view.update(cx, |settings, cx| {
                    settings.use_several(on, others, window, cx)
                });
            },
            cx,
        );
        let alone = entries.len() == 1;
        let count = entries.len();
        let rows: Vec<AnyElement> = entries
            .iter()
            .map(|entry| {
                let summary = AccountSummary::of(entry, None, cx);
                self.account_row(&entry.account.id, entry.front, alone, &summary, cx)
            })
            .collect();
        let tokens = cx.tokens();
        section("settings-accounts", tr::accounts::heading(), cx)
            .child(several)
            .when(self.confirming_off, |section| {
                section.child(
                    v_flex()
                        .id("settings-accounts-off")
                        .role(Role::Alert)
                        .gap_2()
                        .text_sm()
                        .child(tr::accounts::turn_off_confirm(others))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    Button::new("settings-accounts-turn-off")
                                        .danger()
                                        .label(tr::accounts::turn_off())
                                        .on_click(cx.listener(|settings, _, window, cx| {
                                            settings.confirming_off = false;
                                            settings.accounts.set_enabled(false, window, cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("settings-accounts-keep")
                                        .outline()
                                        .label(tr::accounts::keep())
                                        .on_click(cx.listener(|settings, _, _, cx| {
                                            settings.confirming_off = false;
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
            })
            .when(enabled, |section| {
                section
                    .child(v_flex().gap_1().children(rows))
                    .map(|section| {
                        if count < MAX_ACCOUNTS {
                            section.child(
                                div().child(
                                    Button::new("settings-accounts-add")
                                        .outline()
                                        .label(tr::accounts::add())
                                        .on_click(cx.listener(|settings, _, window, cx| {
                                            settings.accounts.add(window, cx)
                                        })),
                                ),
                            )
                        } else {
                            section.child(
                                div()
                                    .text_sm()
                                    .text_color(tokens.ink_muted)
                                    .child(tr::accounts::limit(MAX_ACCOUNTS)),
                            )
                        }
                    })
            })
            .into_any_element()
    }

    /// Turns several accounts on at once, or off once confirmed while others are held.
    fn use_several(
        &mut self,
        on: bool,
        others: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !on && others > 0 {
            self.confirming_off = true;
        } else {
            self.accounts.set_enabled(on, window, cx);
        }
        cx.notify();
    }

    /// One account held: its picture, name, and handle, a way to switch to it unless it is in
    /// front, and, while others are held, to sign out of it, pressed twice.
    fn account_row(
        &self,
        id: &str,
        front: bool,
        alone: bool,
        summary: &AccountSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tokens = cx.tokens();
        let name = summary.name.clone();
        let confirming = self.confirming_sign_out.as_deref() == Some(id);
        let (switching, signing_out) = (id.to_owned(), id.to_owned());
        v_flex()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(tokens.line)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(summary.picture(AvatarSize::Sm, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(tokens.ink_muted)
                                    .child(summary.line.clone()),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .map(|row| {
                        if front {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(tokens.ink_muted)
                                    .child(tr::accounts::current()),
                            )
                        } else {
                            row.child(
                                Button::new(ElementId::Name(format!("switch-account-{id}").into()))
                                    .small()
                                    .outline()
                                    .label(tr::accounts::switch_to())
                                    .accessibility_label(tr::accounts::switch_to_named(&name))
                                    .on_click(cx.listener(move |settings, _, window, cx| {
                                        window.close_all_dialogs(cx);
                                        settings.accounts.switch(&switching, window, cx);
                                    })),
                            )
                        }
                    })
                    .when(!alone, |row| {
                        let label = tr::accounts::sign_out_named(&name);
                        row.child(
                            Button::new(ElementId::Name(format!("sign-out-account-{id}").into()))
                                .small()
                                .map(|button| {
                                    if confirming {
                                        button.danger()
                                    } else {
                                        button.outline()
                                    }
                                })
                                .label(if confirming {
                                    tr::accounts::sign_out_confirm()
                                } else {
                                    label.clone()
                                })
                                .accessibility_label(label)
                                .on_click(cx.listener(move |settings, _, window, cx| {
                                    if settings.confirming_sign_out.as_deref()
                                        == Some(signing_out.as_str())
                                    {
                                        settings.confirming_sign_out = None;
                                        settings.accounts.sign_out(&signing_out, window, cx);
                                    } else {
                                        settings.confirming_sign_out = Some(signing_out.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn blocked(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.sync.store().blocked_users().len();
        let sync = self.sync.clone();
        section("settings-blocked", tr::blocking::blocked_users(), cx)
            .child(hint(tr::blocking::blocked_users_hint(), cx))
            .when(count == 0, |section| {
                section.child(hint(tr::blocking::none_blocked(), cx))
            })
            .when(count > 0, |section| {
                section.child(
                    h_flex().child(
                        Button::new("settings-show-blocked")
                            .outline()
                            .icon(Icon::Prohibit)
                            .label(tr::blocking::show_blocked(count))
                            .on_click(move |_, window, cx| open_blocked(&sync, window, cx)),
                    ),
                )
            })
            .into_any_element()
    }
}

impl Settings {
    /// Developer mode, kept with the account (`DeveloperSection`): the ID wizard it turns on
    /// (its copy buttons and menu entries, [`crate::copy_id`]) and the user's bots
    /// ([`crate::bots`]) are offered only while it is on, and say why while it is off. Bots
    /// others offer the user show whether or not it is.
    fn developer(&self, cx: &mut Context<Self>) -> AnyElement {
        let preferences = self.sync.preferences();
        let (on, wizard) = (
            preferences.account(&DEVELOPER_MODE),
            preferences.account(&ID_WIZARD),
        );
        let (mode_view, wizard_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let wizard_toggle = v_flex()
            .gap_1()
            .child(
                Checkbox::new("settings-id-wizard")
                    .label(tr::bots::id_wizard())
                    .checked(wizard)
                    .disabled(!on)
                    .on_click(move |checked, window, cx| {
                        let checked = *checked;
                        let _ = wizard_view.update(cx, |settings: &mut Settings, cx| {
                            settings.set_account(&ID_WIZARD, &checked, window, cx)
                        });
                    }),
            )
            .child(hint(tr::bots::id_wizard_hint(), cx).pl(px(24.)))
            .when(!on, |toggle| {
                toggle.child(hint(tr::bots::developer_mode_required(), cx).pl(px(24.)))
            });
        section("settings-developer", tr::bots::developer_mode(), cx)
            .child(toggle(
                "settings-developer-mode",
                Setting::UserDeveloperMode,
                tr::bots::developer_mode(),
                tr::bots::developer_mode_hint(),
                on,
                move |checked, window, cx| {
                    let _ = mode_view.update(cx, |settings: &mut Settings, cx| {
                        settings.set_account(&DEVELOPER_MODE, &checked, window, cx)
                    });
                },
                cx,
            ))
            .child(anchor(Setting::UserDeveloperIdWizard, wizard_toggle, cx))
            .child(anchor(
                Setting::UserDeveloperBots,
                self.bots_button(on, cx),
                cx,
            ))
            .child(self.bot_offers.clone())
            .into_any_element()
    }

    fn bots_button(&self, on: bool, cx: &App) -> Div {
        let (sync, io) = (self.sync.clone(), self.io.clone());
        v_flex()
            .gap_1()
            .child(
                h_flex().child(
                    Button::new("settings-bots")
                        .outline()
                        .icon(Icon::Robot)
                        .label(tr::bots::manage())
                        .disabled(!on)
                        .on_click(move |_, window, cx| crate::bots::open(&sync, &io, window, cx)),
                ),
            )
            .when(!on, |button| {
                button.child(hint(tr::bots::developer_mode_required(), cx))
            })
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_string();
        let found = (!query.trim().is_empty()).then(|| {
            let context = crate::settings_search::index::UserContext {
                call: crate::calls::CAPABILITIES,
                notification_speaker: crate::sounds::CHOOSES_SPEAKER,
                other_servers: self.other_servers.read(cx).any(),
                title_bar: crate::title_bar::CHOOSABLE,
                system_notifications: crate::notify::OFFERED,
                desktop: crate::background::offered(cx),
                home: !self
                    .sync
                    .store()
                    .me()
                    .is_some_and(|me| me.home_domain.is_some()),
                email: self.email_offered(),
                fonts: self.fonts.is_some(),
                h264: h264_offered(cx),
                spelling: spelling_entry(cx).is_some(),
            };
            let found = crate::settings_search::find(
                crate::settings_search::index::USER_SETTINGS,
                &query,
                &context,
            );
            let view = cx.entity().downgrade();
            crate::settings_search::results(
                found,
                move |pick, window, cx| {
                    let _ = view.update(cx, |settings: &mut Settings, cx| {
                        settings.go(pick, window, cx)
                    });
                },
                cx,
            )
        });
        let account = self.account(cx);
        let accounts = self.accounts(cx);
        #[cfg(any(calls, target_family = "wasm"))]
        let audio = Some(self.audio(cx));
        #[cfg(not(any(calls, target_family = "wasm")))]
        let audio: Option<AnyElement> = None;
        let notifications = self.notifications(cx);
        let desktop = crate::background::settings_section(cx);
        let language = self.language(cx);
        let appearance = self.appearance(window, cx);
        let messages =
            section("settings-emoticons", tr::settings::messages(), cx).child(self.account_toggle(
                "settings-emoticons",
                Setting::UserMessagesEmoticons,
                &EMOTICON_EMOJI,
                tr::settings::emoticon_emoji(),
                tr::settings::emoticon_emoji_hint(),
                cx,
            ));
        let privacy = section("settings-typing-notices", tr::settings::privacy(), cx).child(
            self.account_toggle(
                "settings-typing-notices",
                Setting::UserPrivacyTyping,
                &TYPING_NOTICES,
                tr::settings::typing_notices(),
                tr::settings::typing_notices_hint(),
                cx,
            ),
        );
        let accessibility = self.accessibility(cx);
        let blocked = self.blocked(cx);
        let other_servers = self.other_servers.read(cx).any().then(|| {
            section("settings-servers", tr::deployments::other_servers(), cx)
                .child(self.other_servers.clone())
        });
        let developer = self.developer(cx);
        let sync = self.sync.clone();
        // The sections scroll and the foot stays in view, within the window's height less the
        // dialog's margins and title.
        let room = (window.viewport_size().height - px(260.)).max(px(240.));
        v_flex()
            .gap_3()
            .child(crate::settings_search::field(&self.search))
            .child(
                v_flex()
                    .id("settings")
                    .role(Role::ScrollView)
                    .gap_3()
                    .max_h(room)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .map(|sections| match found {
                        Some(found) => sections.child(found),
                        None => {
                            let planes = [
                                Some(anchor(Setting::UserAccount, account, cx).into_any_element()),
                                Some(
                                    anchor(Setting::UserAccounts, accounts, cx).into_any_element(),
                                ),
                                audio.map(|audio| {
                                    anchor(Setting::UserAudio, audio, cx).into_any_element()
                                }),
                                Some(
                                    anchor(Setting::UserNotifications, notifications, cx)
                                        .into_any_element(),
                                ),
                                desktop.map(|desktop| {
                                    anchor(Setting::UserDesktop, desktop, cx).into_any_element()
                                }),
                                Some(
                                    anchor(Setting::UserLanguage, language, cx).into_any_element(),
                                ),
                                Some(
                                    anchor(Setting::UserAppearance, appearance, cx)
                                        .into_any_element(),
                                ),
                                Some(messages.into_any_element()),
                                Some(accessibility.into_any_element()),
                                self.fonts.clone().map(|fonts| {
                                    anchor(Setting::UserFonts, fonts, cx).into_any_element()
                                }),
                                Some(privacy.into_any_element()),
                                Some(anchor(Setting::UserBlocked, blocked, cx).into_any_element()),
                                other_servers.map(|servers| {
                                    anchor(Setting::UserOtherServers, servers, cx)
                                        .into_any_element()
                                }),
                                Some(developer.into_any_element()),
                            ];
                            sections.child(self.planes.draw(
                                "settings-planes",
                                planes.into_iter().flatten().collect(),
                                window,
                            ))
                        }
                    })
                    .test_support(),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_between()
                    .child(
                        Button::new("settings-about")
                            .ghost()
                            .icon(Icon::Info)
                            .label(tr::about::heading())
                            .on_click(move |_, window, cx| crate::about::open(&sync, window, cx)),
                    )
                    .child(
                        Button::new("sign-out")
                            .danger()
                            .icon(Icon::SignOut)
                            .label(tr::sign_out())
                            .on_click(
                                cx.listener(|settings, _, window, cx| {
                                    settings.sign_out(window, cx)
                                }),
                            ),
                    ),
            )
    }
}

/// Everyone the caller has blocked, each with a way to lift the block, in a dialog of its own
/// (`BlockedUsersDialog`): found by their name or handle, and drawn only as far as the list is
/// scrolled, so the thousands the deployment allows open as quickly as a few.
fn open_blocked(sync: &Sync, window: &mut Window, cx: &mut App) {
    let list = cx.new(|cx| BlockedUsers::new(sync.clone(), window, cx));
    dialogs::open(window, cx, Enter::Nothing, move |dialog, _, _| {
        dialog
            .w(px(440.))
            .title(tr::blocking::blocked_users())
            .child(list.clone())
    });
}

/// A row's height: its picture, name, and button on one line.
const ROW_HEIGHT: Pixels = px(44.);

struct BlockedUsers {
    sync: Sync,
    query: Entity<InputState>,
    /// Unblocks on their way, and why the last for each person failed.
    pending: std::collections::HashSet<UserId>,
    errors: std::collections::HashMap<UserId, String>,
    scroll: UniformListScrollHandle,
    _query: Subscription,
}

impl BlockedUsers {
    fn new(sync: Sync, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let watch = cx.subscribe_in(&query, window, |_, _, _: &InputEvent, _, cx| cx.notify());
        BlockedUsers {
            sync,
            query,
            pending: Default::default(),
            errors: Default::default(),
            scroll: UniformListScrollHandle::new(),
            _query: watch,
        }
    }

    /// Those blocked whose name or handle the search finds. Their records come with the blocks
    /// as the sync starts.
    fn shown(&self, cx: &App) -> Vec<UserId> {
        let query = self.query.read(cx).value().trim().to_owned();
        let store = self.sync.store();
        store
            .blocked_users()
            .into_iter()
            .filter(|user| {
                query.is_empty() || store.user(*user).is_some_and(|held| finds(held, &query))
            })
            .collect()
    }

    fn unblock(&mut self, user: UserId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pending.insert(user) {
            return;
        }
        self.errors.remove(&user);
        let sync = self.sync.clone();
        cx.spawn_in(window, async move |list, cx| {
            let answer = sync.set_blocked(user, false).await;
            let _ = list.update(cx, |list, cx| {
                list.pending.remove(&user);
                if let Err(error) = answer {
                    list.errors
                        .insert(user, failure_text(&error, list.sync.client().base_url()));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn row(&self, at: usize, user: UserId, cx: &mut Context<Self>) -> AnyElement {
        let store = self.sync.store();
        let held = store.user(user).cloned();
        drop(store);
        if held.is_none() {
            self.sync.ensure_user(user);
        }
        let name = held
            .as_ref()
            .map_or_else(tr::unknown_user, |held| shown_name(held).to_owned());
        let icon = held.as_ref().and_then(|held| held.icon);
        let error = self.errors.get(&user).cloned();
        h_flex()
            .id(("blocked-user", at))
            .role(Role::ListItem)
            .aria_label(name.clone())
            .w_full()
            .h(ROW_HEIGHT)
            .gap_2()
            .px_1()
            .items_center()
            .child(avatar(&name, icon, AvatarSize::Xs, &self.sync, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(name.clone()))
                    .children(error.map(|error| {
                        div()
                            .text_xs()
                            .text_color(cx.tokens().danger)
                            .truncate()
                            .child(error)
                    })),
            )
            .child(
                Button::new(("unblock", at))
                    .outline()
                    .small()
                    .label(tr::blocking::unblock())
                    .disabled(self.pending.contains(&user))
                    .on_click(
                        cx.listener(move |list, _, window, cx| list.unblock(user, window, cx)),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

impl Render for BlockedUsers {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let any = !self.sync.store().blocked_users().is_empty();
        let shown = Rc::new(self.shown(cx));
        let rows = shown.clone();
        let list = uniform_list(
            "blocked-users-list",
            shown.len(),
            cx.processor(move |list, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|at| rows.get(at).map(|user| list.row(at, *user, cx)))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .h(ROW_HEIGHT * 8.);
        v_flex()
            .gap_3()
            .child(hint(tr::blocking::blocked_users_hint(), cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr::blocking::search()),
                    )
                    .child(Input::new(&self.query).aria_label(tr::blocking::search())),
            )
            .map(|column| {
                if !any {
                    column.child(hint(tr::blocking::none_blocked(), cx))
                } else if shown.is_empty() {
                    column.child(hint(tr::blocking::none_match(), cx))
                } else {
                    column.child(
                        div()
                            .id("blocked-users")
                            .role(Role::List)
                            .aria_label(tr::blocking::blocked_users())
                            .child(list),
                    )
                }
            })
    }
}
