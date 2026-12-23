use super::entrance::{DialogEntrance, EntranceSurface};
// Aspen fork: a dialog drawn as a sheet, beneath this module to read a dialog's own fields.
#[path = "bottom_sheet.rs"]
mod bottom_sheet;
use crate::root::WindowState;
use gpui_base::TestSupportExt as _;
use std::{rc::Rc, sync::LazyLock, time::Duration};

use gpui::{
    Action, Anchor, AnyElement, App, BoxShadow, Bounds, ClickEvent, Edges, FocusHandle, Hsla,
    InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, SharedString,
    StyleRefinement, Styled, Window, WindowControlArea, anchored, div, hsla, point,
    prelude::FluentBuilder, px, relative,
};
use gpui_base::{ElementExt as _, LogicalStyledExt as _, TextSelectionScopeId, motion::Transition};
use rust_i18n::t;

use crate::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt, TITLE_BAR_HEIGHT, WindowExt as _,
    animation::cubic_bezier,
    button::{Button, ButtonVariant, ButtonVariants as _},
    dialog::{DialogContent, DialogDispatchAnchor, DialogTitle},
    scroll::ScrollableElement as _,
    styled::FOCUS_RING_WIDTH,
    v_flex,
};

pub static ANIMATION_DURATION: LazyLock<Duration> = LazyLock::new(|| Duration::from_secs_f64(0.25));
pub use gpui_base::actions::{Cancel, Confirm};

type OkHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static>;
type CancelHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static>;
type CloseHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Overwrite `slot` only when `value` was explicitly set.
fn merge_field<T>(slot: &mut Option<T>, value: Option<T>) {
    if value.is_some() {
        *slot = value;
    }
}

/// Dialog button props.
///
/// Every field is unset until a builder sets it, and an unset field falls back
/// to its documented default when the dialog renders. Handing a value to
/// [`Dialog::button_props`] or [`crate::dialog::AlertDialog::button_props`]
/// therefore overrides only the fields that value sets: whatever the dialog
/// already carries — the Cancel button `AlertDialog::confirm` asked for, a
/// callback an earlier `on_ok` installed — survives.
#[derive(Clone, Default)]
pub struct DialogButtonProps {
    pub(crate) ok_text: Option<SharedString>,
    pub(crate) ok_variant: Option<ButtonVariant>,
    pub(crate) cancel_text: Option<SharedString>,
    pub(crate) cancel_variant: Option<ButtonVariant>,
    pub(crate) show_cancel: Option<bool>,
    pub(crate) on_ok: Option<OkHandler>,
    pub(crate) on_cancel: Option<CancelHandler>,
    pub(crate) on_close: Option<CloseHandler>,
}

impl DialogButtonProps {
    /// Sets the text of the OK button. Default is `OK`.
    pub fn ok_text(mut self, ok_text: impl Into<SharedString>) -> Self {
        self.ok_text = Some(ok_text.into());
        self
    }

    /// Sets the variant of the OK button. Default is `ButtonVariant::Primary`.
    pub fn ok_variant(mut self, ok_variant: ButtonVariant) -> Self {
        self.ok_variant = Some(ok_variant);
        self
    }

    /// Sets the text of the Cancel button. Default is `Cancel`.
    pub fn cancel_text(mut self, cancel_text: impl Into<SharedString>) -> Self {
        self.cancel_text = Some(cancel_text.into());
        self
    }

    /// Sets the variant of the Cancel button. Default is `ButtonVariant::default()`.
    pub fn cancel_variant(mut self, cancel_variant: ButtonVariant) -> Self {
        self.cancel_variant = Some(cancel_variant);
        self
    }

    /// Sets whether to show the Cancel button. Default is `false`.
    pub fn show_cancel(mut self, show_cancel: bool) -> Self {
        self.show_cancel = Some(show_cancel);
        self
    }

    /// Sets the callback for when the dialog is has been confirmed.
    ///
    /// The callback should return `true` to close the dialog, if return `false` the dialog will not be closed.
    pub fn on_ok(
        mut self,
        on_ok: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_ok = Some(Rc::new(on_ok));
        self
    }

    /// Sets the callback for when the dialog is has been canceled.
    ///
    /// The callback should return `true` to close the dialog, if return `false` the dialog will not be closed.
    pub fn on_cancel(
        mut self,
        on_cancel: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_cancel = Some(Rc::new(on_cancel));
        self
    }

    /// Takes over every field `other` sets and keeps the rest.
    pub(crate) fn merge(&mut self, other: Self) {
        merge_field(&mut self.ok_text, other.ok_text);
        merge_field(&mut self.ok_variant, other.ok_variant);
        merge_field(&mut self.cancel_text, other.cancel_text);
        merge_field(&mut self.cancel_variant, other.cancel_variant);
        merge_field(&mut self.show_cancel, other.show_cancel);
        merge_field(&mut self.on_ok, other.on_ok);
        merge_field(&mut self.on_cancel, other.on_cancel);
        merge_field(&mut self.on_close, other.on_close);
    }

    /// Whether the default footer renders a Cancel button. Default is `false`.
    pub(crate) fn is_cancel_shown(&self) -> bool {
        self.show_cancel.unwrap_or(false)
    }

    /// The confirm callback, defaulting to one that closes the dialog.
    pub(crate) fn ok_handler(&self) -> OkHandler {
        self.on_ok
            .clone()
            .unwrap_or_else(|| Rc::new(|_, _, _| true))
    }

    /// The cancel callback, defaulting to one that closes the dialog.
    pub(crate) fn cancel_handler(&self) -> CancelHandler {
        self.on_cancel
            .clone()
            .unwrap_or_else(|| Rc::new(|_, _, _| true))
    }

    /// The close callback, defaulting to one that does nothing.
    pub(crate) fn close_handler(&self) -> CloseHandler {
        self.on_close
            .clone()
            .unwrap_or_else(|| Rc::new(|_, _, _| {}))
    }

    pub(crate) fn render_ok(&self, _: &mut Window, _: &mut App) -> AnyElement {
        let ok_text = self
            .ok_text
            .clone()
            .unwrap_or_else(|| t!("Dialog.ok").into());

        DialogButton {
            anchor_key: "dialog-ok-anchor",
            button: Button::new("ok")
                .label(ok_text)
                .with_variant(self.ok_variant.unwrap_or(ButtonVariant::Primary)),
            action: Rc::new(Confirm { secondary: false }),
        }
        .into_any_element()
    }

    pub(crate) fn render_cancel(&self, _: &mut Window, _: &mut App) -> AnyElement {
        let cancel_text = self
            .cancel_text
            .clone()
            .unwrap_or_else(|| t!("Dialog.cancel").into());

        DialogButton {
            anchor_key: "dialog-cancel-anchor",
            button: Button::new("cancel")
                .label(cancel_text)
                .with_variant(self.cancel_variant.unwrap_or_default()),
            action: Rc::new(Cancel),
        }
        .into_any_element()
    }
}

/// A default dialog button: activating it dispatches `action` on the dialog
/// it sits in, whatever holds focus at that moment.
#[derive(IntoElement)]
struct DialogButton {
    /// Distinct per button: OK and Cancel render as siblings in one scope.
    anchor_key: &'static str,
    button: Button,
    action: Rc<dyn Action>,
}

impl RenderOnce for DialogButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let anchor = DialogDispatchAnchor::new(self.anchor_key, window, cx);
        self.button
            .child(anchor.element())
            .on_click(move |_, window, cx| anchor.dispatch(&*self.action, window, cx))
    }
}

type ContentBuilderFn = Rc<dyn Fn(DialogContent, &mut Window, &mut App) -> DialogContent + 'static>;

/// Aspen fork: which side of what opened it a popover's dialog shows on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Beside {
    /// [`Dialog::beside`].
    Below,
    /// [`Dialog::beside_end`].
    End,
}

#[derive(Clone)]
pub(crate) struct DialogProps {
    width: Pixels,
    max_width: Option<Pixels>,
    margin_top: Option<Pixels>,
    centered: bool,
    /// Aspen fork: see [`Dialog::beside`] and [`Dialog::beside_end`].
    beside: Option<(Bounds<Pixels>, Beside)>,
    close_button: bool,
    /// Aspen fork: see [`Dialog::fills`].
    fills: bool,
    /// Aspen fork: see [`Dialog::bottom_sheet`].
    bottom_sheet: Option<bottom_sheet::BottomSheetProps>,

    overlay: bool,
    overlay_closable: bool,
    pub(crate) overlay_visible: bool,
    /// Aspen fork: how far in the dialogs that also dim the window are, the furthest of them,
    /// from 0 to 1: a dialog opening over one or in its place dims at least that much, so the
    /// window does not lighten between them.
    pub(crate) overlay_beneath: f32,
    keyboard: bool,
    /// Aspen fork: see [`Dialog::closes_on_back`].
    back: Option<bool>,
    entrance: DialogEntrance,
}

impl Default for DialogProps {
    fn default() -> Self {
        Self {
            margin_top: None,
            centered: false,
            beside: None,
            width: px(448.),
            max_width: None,
            overlay: true,
            keyboard: true,
            back: None,
            overlay_visible: false,
            overlay_beneath: 0.,
            close_button: true,
            fills: false,
            bottom_sheet: None,
            overlay_closable: true,
            entrance: DialogEntrance::default(),
        }
    }
}

enum BaseDialogRoot {
    Dialog(gpui_base::Dialog),
    AlertDialog(gpui_base::AlertDialog),
}

macro_rules! map_base_root {
    ($self:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match $self {
            BaseDialogRoot::Dialog(root) => BaseDialogRoot::Dialog(root.$method($($arg),*)),
            BaseDialogRoot::AlertDialog(root) => {
                BaseDialogRoot::AlertDialog(root.$method($($arg),*))
            }
        }
    };
}

impl BaseDialogRoot {
    fn layer(self, index: usize, topmost: bool) -> Self {
        map_base_root!(self, layer(index, topmost))
    }
    fn stacked_at(self, place: usize) -> Self {
        map_base_root!(self, stacked_at(place))
    }
    fn focus_handle(self, focus: FocusHandle) -> Self {
        map_base_root!(self, focus_handle(focus))
    }
    fn close_on_escape(self, value: bool) -> Self {
        map_base_root!(self, close_on_escape(value))
    }
    /// Aspen fork
    fn close_on_back(self, value: bool) -> Self {
        map_base_root!(self, close_on_back(value))
    }
    fn close_on_backdrop_press(self, value: bool) -> Self {
        match self {
            Self::Dialog(root) => Self::Dialog(root.close_on_backdrop_press(value)),
            Self::AlertDialog(root) => Self::AlertDialog(root),
        }
    }
    /// Aspen fork: an alert is never drawn beside what opened it, so only a dialog is.
    fn passes_secondary_press(self, value: bool) -> Self {
        match self {
            Self::Dialog(root) => Self::Dialog(root.passes_secondary_press(value)),
            Self::AlertDialog(root) => Self::AlertDialog(root),
        }
    }
    fn dismiss_below_y(self, value: Pixels) -> Self {
        map_base_root!(self, dismiss_below_y(value))
    }
    fn accessibility_label(self, label: Option<SharedString>) -> Self {
        match label {
            Some(label) => map_base_root!(self, accessibility_label(label)),
            None => self,
        }
    }
    fn accessibility_description(self, description: Option<SharedString>) -> Self {
        match description {
            Some(description) => map_base_root!(self, accessibility_description(description)),
            None => self,
        }
    }
    fn backdrop(self, element: impl IntoElement) -> Self {
        map_base_root!(self, backdrop(element))
    }
    fn popup(self, element: impl IntoElement) -> Self {
        map_base_root!(self, popup(element))
    }
    fn on_ok(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static) -> Self {
        map_base_root!(self, on_ok(handler))
    }
    fn on_cancel(
        self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        map_base_root!(self, on_cancel(handler))
    }
    fn on_close(self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        map_base_root!(self, on_close(handler))
    }
    fn request_close(self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        map_base_root!(self, request_close(handler))
    }
}

impl Styled for BaseDialogRoot {
    fn style(&mut self) -> &mut StyleRefinement {
        match self {
            Self::Dialog(root) => root.style(),
            Self::AlertDialog(root) => root.style(),
        }
    }
}

impl IntoElement for BaseDialogRoot {
    type Element = <gpui_base::Dialog as IntoElement>::Element;
    fn into_element(self) -> Self::Element {
        match self {
            Self::Dialog(root) => root.into_element(),
            Self::AlertDialog(root) => root.into_element(),
        }
    }
}

/// The shared entrance and exit sample for a mounted dialog.
///
/// Built by the window dialog layer with stable per-dialog identity.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DialogMotion {
    pub(crate) visibility: f32,
    pub(crate) closing: bool,
}

/// A modal to display content in a dialog box.
#[derive(IntoElement)]
pub struct Dialog {
    base: Option<BaseDialogRoot>,
    pub(crate) style: StyleRefinement,
    children: Vec<AnyElement>,
    trigger: Option<AnyElement>,
    title: Option<AnyElement>,
    /// The dialog's accessible name and description, taken from a plain-text
    /// title and description.
    pub(crate) accessible_title: Option<SharedString>,
    pub(crate) accessible_description: Option<SharedString>,
    pub(crate) header: Option<AnyElement>,
    pub(crate) footer: Option<AnyElement>,
    pub(crate) content_builder: Option<ContentBuilderFn>,
    pub(crate) props: DialogProps,

    pub(crate) button_props: DialogButtonProps,

    /// This will be change when open the dialog, the focus handle is create when open the dialog.
    pub(crate) focus_handle: FocusHandle,
    pub(crate) layer_ix: usize,
    /// The open dialogs beneath this one, which set its stacking offset.
    pub(crate) stack_depth: usize,
    pub(crate) selection_scope: TextSelectionScopeId,
    pub(crate) motion: Option<DialogMotion>,
    pub(crate) id: usize,
}

/// The text of a plain-text element, for the dialog's accessible name. A
/// composed element has no text to read before it renders, so it yields none.
pub(crate) fn plain_text(value: &dyn std::any::Any) -> Option<SharedString> {
    if let Some(text) = value.downcast_ref::<&'static str>() {
        Some(SharedString::new_static(text))
    } else if let Some(text) = value.downcast_ref::<String>() {
        Some(text.clone().into())
    } else {
        value.downcast_ref::<SharedString>().cloned()
    }
}

pub(crate) fn overlay_color(overlay: bool, cx: &App) -> Hsla {
    if !overlay {
        return hsla(0., 0., 0., 0.);
    }

    cx.theme().overlay
}

fn dialog_shadow(delta: f32) -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(0., 0., 0., 0.1 * delta),
            offset: point(px(0.), px(20.)),
            blur_radius: px(25.),
            spread_radius: px(-5.),
            inset: false,
        },
        BoxShadow {
            color: hsla(0., 0., 0., 0.1 * delta),
            offset: point(px(0.), px(8.)),
            blur_radius: px(10.),
            spread_radius: px(-6.),
            inset: false,
        },
    ]
}

impl Dialog {
    /// Create a new dialog.
    pub fn new(cx: &mut App) -> Self {
        Self {
            base: Some(BaseDialogRoot::Dialog(gpui_base::Dialog::new(cx))),
            focus_handle: cx.focus_handle(),
            style: StyleRefinement::default(),
            trigger: None,
            title: None,
            accessible_title: None,
            accessible_description: None,
            header: None,
            footer: None,
            content_builder: None,
            props: DialogProps::default(),
            children: Vec::new(),
            layer_ix: 0,
            stack_depth: 0,
            selection_scope: TextSelectionScopeId::default(),
            button_props: DialogButtonProps::default(),
            motion: None,
            id: 0,
        }
    }

    /// Sets the trigger element for the dialog.
    ///
    /// When a trigger is set, the dialog will render as a trigger button that opens the dialog when clicked.
    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }

    /// Sets the content of the dialog.
    pub fn content<F>(mut self, builder: F) -> Self
    where
        F: Fn(DialogContent, &mut Window, &mut App) -> DialogContent + 'static,
    {
        self.content_builder = Some(Rc::new(builder));
        self
    }

    /// Sets the title of the dialog.
    ///
    /// A plain-text title (`&str`, `String` or `SharedString`) also names the
    /// dialog for assistive technology.
    pub fn title(mut self, title: impl IntoElement + 'static) -> Self {
        self.accessible_title = plain_text(&title);
        self.title = Some(title.into_any_element());
        self
    }

    /// Aspen fork: names the dialog for assistive technology without drawing a title, for one whose
    /// contents head themselves (a person's card, headed by their name).
    pub fn accessibility_label(mut self, name: impl Into<SharedString>) -> Self {
        self.accessible_title = Some(name.into());
        self
    }

    /// Sets the header of the dialog, rendered above the title and content.
    pub(crate) fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }

    /// Sets the footer of the dialog, the footer will render at the bottom of the dialog, usually for action buttons.
    ///
    /// A plain `Dialog` never renders buttons from `button_props`: the props
    /// only install the callbacks behind the `Confirm` and `Cancel` actions.
    /// Compose the action buttons yourself — typically with a
    /// [`DialogFooter`](crate::dialog::DialogFooter) — or use an
    /// [`AlertDialog`](crate::dialog::AlertDialog), which builds a default
    /// footer from `button_props` when no footer is set.
    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }

    /// Set the button props of the dialog.
    ///
    /// This overrides only the fields `button_props` sets; the rest of the
    /// dialog's button configuration is kept, so the call order does not
    /// matter.
    ///
    /// On a plain `Dialog` these props install the callbacks behind the
    /// `Confirm` and `Cancel` actions and the labels an
    /// [`AlertDialog`](crate::dialog::AlertDialog) default footer would use;
    /// the dialog surface itself renders no buttons from them, see
    /// [`Self::footer`].
    pub fn button_props(mut self, button_props: DialogButtonProps) -> Self {
        self.button_props.merge(button_props);
        self
    }

    pub(crate) fn with_base_alert_dialog(mut self, base: gpui_base::AlertDialog) -> Self {
        self.base = Some(BaseDialogRoot::AlertDialog(base));
        self.props.overlay_closable = false;
        self
    }

    /// Sets the callback for when the dialog is closed.
    ///
    /// Called after [`Self::on_ok`] or [`Self::on_cancel`] callback.
    pub fn on_close(
        mut self,
        on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.button_props.on_close = Some(Rc::new(on_close));
        self
    }

    /// Sets the callback for when the dialog is has been confirmed.
    ///
    /// The callback should return `true` to close the dialog, if return `false` the dialog will not be closed.
    pub fn on_ok(
        mut self,
        on_ok: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.button_props = self.button_props.on_ok(on_ok);
        self
    }

    /// Sets the callback for when the dialog is has been canceled.
    ///
    /// The callback should return `true` to close the dialog, if return `false` the dialog will not be closed.
    pub fn on_cancel(
        mut self,
        on_cancel: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.button_props = self.button_props.on_cancel(on_cancel);
        self
    }

    /// Sets the false to hide close icon, default: true
    pub fn close_button(mut self, close_button: bool) -> Self {
        self.props.close_button = close_button;
        self
    }

    /// Set the top offset of the dialog, defaults to None, will use the 1/10 of the viewport height.
    pub fn margin_top(mut self, margin_top: impl Into<Pixels>) -> Self {
        self.props.margin_top = Some(margin_top.into());
        self
    }

    /// Centers the dialog vertically in the window, whatever its height, in
    /// place of the [`Self::margin_top`] offset.
    pub fn centered(mut self) -> Self {
        self.props.centered = true;
        self
    }

    /// Aspen fork: shows the dialog as a popover over what opened it: its
    /// surface below `bounds` at their start, or above them where there is no
    /// room below, and the window behind it left undimmed. A press outside it
    /// still closes it, and it keeps the focus as any dialog does. `bounds`
    /// may be a point (a size of zero), as where a context menu was opened.
    pub fn beside(mut self, bounds: Bounds<Pixels>) -> Self {
        self.props.beside = Some((bounds, Beside::Below));
        self
    }

    /// Aspen fork: shows the dialog as a popover, as [`Self::beside`] does,
    /// at the end of `bounds` (their right in a language read left to right),
    /// centred on them, or at their start where there is no room at their end:
    /// a list row's card.
    pub fn beside_end(mut self, bounds: Bounds<Pixels>) -> Self {
        self.props.beside = Some((bounds, Beside::End));
        self
    }

    /// Aspen fork: the dialog fills the window, with no margin, border, or
    /// rounded corners, clear only of what the system draws over the window's
    /// edges: one that holds enough to fill a phone's screen. Its width and
    /// margins say nothing then. It opens on no control, since a field would
    /// raise the on-screen keyboard over it; content that is to be written in
    /// at once focuses its field itself.
    pub fn fills(mut self) -> Self {
        self.props.fills = true;
        self
    }

    /// Sets the width of the dialog, defaults to 448px.
    ///
    /// The dialog is never wider than the viewport minus a margin on each side.
    ///
    /// See also [`Self::width`]
    pub fn w(mut self, width: impl Into<Pixels>) -> Self {
        self.props.width = width.into();
        self
    }

    /// Sets the width of the dialog, defaults to 448px.
    ///
    /// The dialog is never wider than the viewport minus a margin on each side.
    pub fn width(mut self, width: impl Into<Pixels>) -> Self {
        self.props.width = width.into();
        self
    }

    /// Set the maximum width of the dialog, defaults to `None`.
    pub fn max_w(mut self, max_width: impl Into<Pixels>) -> Self {
        self.props.max_width = Some(max_width.into());
        self
    }

    /// Set the overlay of the dialog, defaults to `true`.
    pub fn overlay(mut self, overlay: bool) -> Self {
        self.props.overlay = overlay;
        self
    }

    /// Set the overlay closable of the dialog, defaults to `true`.
    ///
    /// When the overlay is clicked, the dialog will be closed.
    pub fn overlay_closable(mut self, overlay_closable: bool) -> Self {
        self.props.overlay_closable = overlay_closable;
        self
    }

    /// Set whether to support keyboard esc to close the dialog, defaults to `true`.
    pub fn keyboard(mut self, keyboard: bool) -> Self {
        self.props.keyboard = keyboard;
        self
    }

    /// Aspen fork: whether the platform's back gesture closes it; by default, whether Escape does
    /// ([`Self::keyboard`]). Over one it does not close, the gesture does nothing at all.
    pub fn closes_on_back(mut self, closes: bool) -> Self {
        self.props.back = Some(closes);
        self
    }

    /// Sets how the dialog enters, defaulting to [`DialogEntrance::Grow`].
    ///
    /// This controls the surface and backdrop together, and closing animates
    /// both back out. Reduced motion skips both and shows the final state
    /// immediately, as does [`DialogEntrance::None`].
    pub fn entrance(mut self, entrance: DialogEntrance) -> Self {
        self.props.entrance = entrance;
        self
    }

    /// How long the exit transition runs; `Duration::ZERO` closes in one frame.
    ///
    /// Mirrors the entrance: [`DialogEntrance::None`], reduced motion, and a
    /// zero theme duration leave nothing to animate out.
    pub(crate) fn exit_duration(&self, cx: &App) -> Duration {
        if cx.reduce_motion() {
            return Duration::ZERO;
        }
        // Aspen fork: a sheet slides its whole height, whatever its entrance.
        if self.props.bottom_sheet.is_some() {
            return cx.theme().motion_tokens().duration_slow;
        }

        match self.props.entrance {
            DialogEntrance::None => Duration::ZERO,
            DialogEntrance::SlideDown => *ANIMATION_DURATION,
            _ => cx.theme().motion_tokens().duration_normal,
        }
    }

    pub(crate) fn motion_transition(&self, cx: &App) -> Transition {
        let transition = Transition::new(self.exit_duration(cx));
        // Use the same curve in both directions: changing the curve at the
        // reversal would resample the entrance at a different position.
        if self.props.bottom_sheet.is_some() {
            crate::sheet::Sheet::motion_transition(cx)
        } else if self.props.entrance == DialogEntrance::SlideDown {
            transition.ease(cubic_bezier(1. / 3., 0.72, 2. / 3., 1.))
        } else {
            let easing = cx.theme().motion_tokens().easing_enter.clone();
            transition.ease(move |delta| easing.sample(delta).clamp(0., 1.))
        }
    }

    /// Aspen fork: whether the window behind the dialog is dimmed, which a
    /// popover ([`Self::beside`]) leaves undimmed.
    pub(crate) fn dims(&self) -> bool {
        self.props.overlay && self.props.beside.is_none()
    }

    /// Aspen fork: whether focus moves to the first control as the dialog opens, rather than
    /// staying on the dialog.
    pub(crate) fn focuses_its_first_control(&self) -> bool {
        self.props.bottom_sheet.is_none() && !self.props.fills
    }

    /// Whether it is the newest dialog still open, which owns Escape, the backdrop, and the
    /// focus trap; a closing dialog keeps its layer only to finish leaving.
    fn is_topmost(&self, window: &mut Window, cx: &mut App) -> bool {
        WindowState::read(window, cx)
            .active_dialogs
            .iter()
            .rposition(|dialog| !dialog.closing)
            == Some(self.layer_ix)
    }

    /// The base dialog that owns the focus, the keys, the backdrop's press, and what closing
    /// calls, for its popup to be put in.
    fn host(
        &mut self,
        is_topmost: bool,
        closing: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> BaseDialogRoot {
        let on_close = self.button_props.close_handler();
        let on_ok = self.button_props.ok_handler();
        let on_cancel = self.button_props.cancel_handler();
        let window_paddings = crate::window_border::dialog_paddings(window, cx);
        let view_size = window.viewport_size()
            - gpui::size(
                window_paddings.left + window_paddings.right,
                window_paddings.top + window_paddings.bottom,
            );
        self.base
            .take()
            .expect("Dialog base host is always present")
            .layer(self.id, is_topmost)
            // Aspen fork: its identity says nothing of what it is drawn over.
            .stacked_at(self.layer_ix)
            // Base anchors the host to the whole viewport, which includes the client-decoration
            // shadow inset; keep it and its backdrop inside the visible window frame.
            .top(window_paddings.top)
            .left(window_paddings.left)
            .w(view_size.width)
            .h(view_size.height)
            .focus_handle(self.focus_handle.clone())
            .accessibility_label(self.accessible_title.clone())
            .accessibility_description(self.accessible_description.clone())
            .close_on_escape(self.props.keyboard && !closing)
            // Aspen fork
            .when_some(self.props.back, |this, closes| {
                this.close_on_back(closes && !closing)
            })
            .close_on_backdrop_press(self.props.overlay_closable && !closing)
            .dismiss_below_y(TITLE_BAR_HEIGHT)
            .passes_secondary_press(self.props.beside.is_some())
            .when(self.props.overlay && !closing, |this| {
                this.backdrop(
                    div()
                        .absolute()
                        .size_full()
                        .window_control_area(WindowControlArea::Drag),
                )
            })
            .on_ok(move |event, window, cx| !closing && on_ok(event, window, cx))
            .on_cancel(move |event, window, cx| !closing && on_cancel(event, window, cx))
            .on_close(move |event, window, cx| on_close(event, window, cx))
            .request_close(move |deferred, window, cx| {
                // A dialog already leaving must not close whatever sits below it.
                if closing {
                    return;
                }
                if deferred {
                    Self::defer_close_dialog(window, cx);
                } else {
                    window.close_dialog(cx);
                }
            })
    }

    pub(crate) fn with_props(mut self, props: DialogProps) -> Self {
        self.props = props;
        self
    }

    fn defer_close_dialog(window: &mut Window, cx: &mut App) {
        WindowState::update(window, cx, |root, window, cx| {
            root.defer_close_dialog(window, cx);
        });
    }
}

impl ParentElement for Dialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Styled for Dialog {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        &mut self.style
    }
}

impl Dialog {
    fn render_trigger(self, trigger: AnyElement, _: &mut Window, _: &mut App) -> AnyElement {
        let content_builder = self.content_builder.clone();
        let style = self.style.clone();
        let props = self.props.clone();
        let button_props = self.button_props.clone();

        gpui_base::DialogTrigger::new(trigger)
            .on_open(move |window, cx| {
                let content_builder = content_builder.clone();
                let style = style.clone();
                let props = props.clone();
                let button_props = button_props.clone();
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .refine_style(&style)
                        .button_props(button_props.clone())
                        .with_props(props.clone())
                        .content({
                            let content_builder = content_builder.clone();
                            move |content, window, cx| {
                                if let Some(builder) = content_builder.clone() {
                                    builder(content, window, cx)
                                } else {
                                    content
                                }
                            }
                        })
                });
            })
            .into_any_element()
    }
}

impl RenderOnce for Dialog {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if let Some(trigger) = self.trigger.take() {
            return self.render_trigger(trigger, window, cx);
        }
        if let Some(sheet) = self.props.bottom_sheet.take() {
            return self.render_bottom_sheet(sheet, window, cx);
        }

        let layer_ix = self.layer_ix;
        let selection_scope = self.selection_scope;
        // Aspen fork: below the title bar the application draws, and clear of a touch screen's
        // keyboard.
        let window_paddings = crate::window_border::dialog_paddings(window, cx);
        let view_size = window.viewport_size()
            - gpui::size(
                window_paddings.left + window_paddings.right,
                window_paddings.top + window_paddings.bottom,
            );
        // The dialog keeps this much of the viewport clear around its edges,
        // so a small window shrinks the surface instead of letting it run off
        // the window. A dialog that fits keeps `margin_top` (a tenth of the
        // viewport by default); an overflowing one is snapped up to this edge
        // margin so that the preferred offset does not waste usable height.
        let margin = cx.theme().spacing_tokens().lg;
        // Aspen fork: a centred one opens in the middle over others too, as it does over the page.
        let layer_offset = if self.props.centered {
            px(0.)
        } else {
            px(self.stack_depth as f32 * 16.)
        };
        // Aspen fork: it is laid out between the system's insets, where they are deeper than that.
        let covered = crate::window_border::dialog_covered(window_paddings, margin, window);
        let room = view_size
            - gpui::size(
                covered.left + covered.right,
                covered.top + covered.bottom,
            );
        let (anchor, y) = if self.props.centered {
            (Anchor::LeftCenter, covered.top + room.height / 2.)
        } else {
            let y = self.props.margin_top.unwrap_or(room.height / 10.);
            (Anchor::TopLeft, covered.top + y)
        };
        let y = y + layer_offset;
        let entrance = self.props.entrance;
        let motion = cx.theme().motion_tokens();
        let closing = self.motion.is_some_and(|motion| motion.closing);
        let visibility = self
            .motion
            .map_or(1.0, |motion| motion.visibility.clamp(0., 1.));
        // The backdrop paints in the base's deferred pass, where this
        // layer's opacity no longer applies, so the dim is painted here
        // instead: it then fades with the surface on the entrance too,
        // as it already did on the exit.
        let paint_overlay = self.props.overlay_visible;
        let overlay_beneath = self.props.overlay_beneath;
        let travel = motion.distance_short.to_pixels(window.rem_size());
        let zoom = motion.zoom_enter;
        // `max_w` caps the surface below the requested width, so center the
        // width that actually paints instead of the one that was asked for.
        let width = self
            .props
            .width
            .min(self.props.max_width.unwrap_or(self.props.width))
            .min((room.width - margin * 2.).max(px(0.)));
        let x = covered.left + (room.width - width) / 2.;
        let max_height = (room.height - margin * 2. - layer_offset).max(px(0.));
        // Aspen fork: one that fills the window is laid out between the system's insets.
        let fills = self.props.fills.then(|| {
            let insets = crate::window_border::window_safe_insets(window);
            Bounds::from_corners(
                point(
                    window_paddings.left.max(insets.left),
                    window_paddings.top.max(insets.top),
                ),
                point(
                    window.viewport_size().width - window_paddings.right.max(insets.right),
                    window.viewport_size().height - window_paddings.bottom.max(insets.bottom),
                ),
            )
        });
        let (anchor, margin) = match fills {
            Some(_) => (Anchor::TopLeft, px(0.)),
            None => (anchor, margin),
        };
        let corner = match fills {
            Some(filled) => filled.origin,
            None => point(window_paddings.left + x, window_paddings.top + y),
        };

        let base_size = window.text_style().font_size;
        let rem_size = window.rem_size();

        // Aspen fork: a dialog in the window's middle has more room between its title, what it
        // holds, and its footer than a popover does, and around them where the window is wide.
        let popover = self.props.beside.is_some();
        let (title_gap, footer_gap) = if popover {
            (px(8.), px(16.))
        } else {
            (px(16.), px(16.))
        };
        let roomy = !popover && window.viewport_size().width >= px(640.);
        let mut paddings = Edges::all(if roomy { px(20.) } else { px(16.) });
        if let Some(pl) = self.style.padding.left {
            paddings.left = pl.to_pixels(base_size, rem_size);
        }
        if let Some(pr) = self.style.padding.right {
            paddings.right = pr.to_pixels(base_size, rem_size);
        }
        if let Some(pt) = self.style.padding.top {
            paddings.top = pt.to_pixels(base_size, rem_size);
        }
        if let Some(pb) = self.style.padding.bottom {
            paddings.bottom = pb.to_pixels(base_size, rem_size);
        }

        // Aspen fork: the Close button's icon stands at the end of the title's line, level with
        // what the dialog holds, the button reaching `close_room` past it on each side, and the
        // title wraps before it.
        let (close_icon, close_room) = (rem_size * 1.125, rem_size * 0.25);
        let title_end = if self.props.close_button {
            paddings.right + close_icon + close_room * 3.
        } else {
            paddings.right
        };

        let is_topmost = !closing && self.is_topmost(window, cx);

        anchored()
            .position(point(window_paddings.left, window_paddings.top))
            .snap_to_window()
            .child(
                div()
                    .id("dialog")
                    .test_support()
                    // A closing dialog is leaving: it must not swallow input
                    // aimed at what is already usable again beneath it.
                    .map(|this| match (closing, self.props.beside) {
                        (true, _) => this,
                        (false, None) => this.occlude(),
                        // Aspen fork: a popover, which a right click beside goes past.
                        (false, Some(_)) => this.occlude_except_secondary_press(),
                    })
                    .w(view_size.width)
                    .h(view_size.height)
                    .when(paint_overlay, |this| {
                        this.child(
                            div()
                                .absolute()
                                .inset_0()
                                .debug_selector(|| "dialog-dim".into())
                                .bg(overlay_color(true, cx)),
                        )
                    })
                    .child(
                        self.host(is_topmost, closing, window, cx)
                            .popup(
                                match self.props.beside {
                                    Some((bounds, Beside::Below)) => {
                                        gpui_base::Positioner::side(bounds)
                                            .placement(gpui_base::Placement::Bottom)
                                            .align(gpui_base::Align::Start)
                                            .offset(px(4.))
                                    }
                                    Some((bounds, Beside::End)) => {
                                        gpui_base::Positioner::side(bounds)
                                            .placement(
                                                if gpui_base::LayoutDirection::global(cx).is_rtl() {
                                                    gpui_base::Placement::Left
                                                } else {
                                                    gpui_base::Placement::Right
                                                },
                                            )
                                            .align(gpui_base::Align::Center)
                                            .offset(px(8.))
                                    }
                                    None => gpui_base::Positioner::corner(anchor, corner),
                                }
                                .margin(margin)
                                .child(
                                    v_flex()
                                        .id("surface")
                                        .test_support()
                                        .debug_selector(move || format!("dialog-{layer_ix}"))
                                        .bg(cx.theme().tokens.popover)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .rounded(cx.theme().radius_lg)
                                        .min_h_24()
                                        .pt(paddings.top)
                                        .pb(paddings.bottom)
                                        .gap(footer_gap)
                                        .shadow(dialog_shadow(visibility))
                                        .refine_style(&self.style)
                                        .px_0()
                                        .occlude()
                                        .w(width)
                                        .when_some(self.props.max_width, |this, w| this.max_w(w))
                                        .max_h(max_height)
                                        .when_some(fills, |this, filled| {
                                            this.w(filled.size.width)
                                                .max_w(filled.size.width)
                                                .h(filled.size.height)
                                                .max_h(filled.size.height)
                                                .border_0()
                                                .rounded_none()
                                        })
                                        .child(
                                            // Both this and the body clip their content. The
                                            // matching padding and negative margin leave room
                                            // for a control's focus ring, which is painted
                                            // outside its border, without moving anything.
                                            v_flex()
                                                .flex_1()
                                                .overflow_hidden()
                                                .py(FOCUS_RING_WIDTH)
                                                .my(-FOCUS_RING_WIDTH)
                                                .gap_y(title_gap)
                                                .when_some(self.header, |this, header| {
                                                    this.child(
                                                        div()
                                                            .pl(paddings.left)
                                                            .pr(paddings.right)
                                                            .child(header),
                                                    )
                                                })
                                                .when_some(self.title, |this, title| {
                                                    this.child(
                                                        DialogTitle::new()
                                                            .ps(paddings.left, cx)
                                                            .pe(title_end, cx)
                                                            .when(popover, |title| {
                                                                title
                                                                    .text_base()
                                                                    .line_height(relative(1.25))
                                                            })
                                                            .child(title),
                                                    )
                                                })
                                                .when_some(self.content_builder, |this, builder| {
                                                    this.child(builder(
                                                        DialogContent::new()
                                                            .gap(footer_gap)
                                                            .pl(paddings.left)
                                                            .pr(paddings.right),
                                                        window,
                                                        cx,
                                                    ))
                                                })
                                                .when(!self.children.is_empty(), |this| {
                                                    this.child(
                                                        div()
                                                            .flex_1()
                                                            .overflow_hidden()
                                                            .my(-FOCUS_RING_WIDTH)
                                                            .child(
                                                                // Body
                                                                v_flex()
                                                                    .size_full()
                                                                    .overflow_y_scrollbar()
                                                                    .py(FOCUS_RING_WIDTH)
                                                                    .pl(paddings.left)
                                                                    .pr(paddings.right)
                                                                    .children(self.children),
                                                            ),
                                                    )
                                                }),
                                        )
                                        .when_some(self.footer, |this, footer| {
                                            this.child(
                                                div()
                                                    .pl(paddings.left)
                                                    .pr(paddings.right)
                                                    .child(footer),
                                            )
                                        })
                                        .children(self.props.close_button.then(|| {
                                            gpui_base::DialogClose::new()
                                                .absolute()
                                                .top(paddings.top - close_room / 2.)
                                                .inset_e(paddings.right - close_room, cx)
                                                .trigger(|button| {
                                                    Button::new("close")
                                                        .with_base(button)
                                                        .with_size(close_icon + close_room * 2.)
                                                        .content_style(
                                                            StyleRefinement::default(),
                                                            close_icon.into(),
                                                        )
                                                        .ghost()
                                                        .icon(IconName::Close)
                                                        // Aspen fork: in the app's language (`set_close_label`).
                                                        .accessibility_label(crate::close_label(cx))
                                                })
                                        }))
                                        .when(closing, |surface| {
                                            // The shield is painted after the content, so
                                            // descendant hitboxes cannot receive input.
                                            surface
                                                .capture_any_mouse_down(|_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .capture_any_mouse_up(|_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .capture_key_down(|_, window, cx| {
                                                    window.prevent_default();
                                                    cx.stop_propagation();
                                                })
                                                .capture_key_up(|_, _, cx| cx.stop_propagation())
                                                .child(
                                                    div()
                                                        .absolute()
                                                        .inset_0()
                                                        .occlude()
                                                        .on_any_mouse_down(|_, _, cx| {
                                                            cx.stop_propagation()
                                                        })
                                                        .on_scroll(|_, _, cx| {
                                                            cx.stop_propagation()
                                                        }),
                                                )
                                        })
                                        // Base paints its popup in a deferred pass; the
                                        // surface must apply opacity itself.
                                        .opacity(visibility)
                                        .text_selection_scope(selection_scope)
                                        .map(|surface| {
                                            if entrance == DialogEntrance::FadeSlide {
                                                let mut surface = EntranceSurface::new(
                                                    surface.into_any_element(),
                                                    travel,
                                                    window_paddings.top + margin,
                                                );
                                                surface.progress = visibility;
                                                surface.into_any_element()
                                            } else if entrance == DialogEntrance::Grow {
                                                let mut surface = EntranceSurface::growing(
                                                    surface.into_any_element(),
                                                    zoom,
                                                );
                                                surface.progress = visibility;
                                                surface.into_any_element()
                                            } else {
                                                surface.into_any_element()
                                            }
                                        }),
                                )
                                .when(
                                    entrance == DialogEntrance::SlideDown,
                                    |positioner| {
                                        positioner.position(point(
                                            window_paddings.left + x,
                                            window_paddings.top + y * visibility,
                                        ))
                                    },
                                ),
                            ),
                    )
                    // Aspen fork: the dim alone is drawn at this, no lighter than what it
                    // opens over.
                    .opacity(visibility.max(overlay_beneath)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gpui::{
        AppContext as _, Bounds, Context, Render, StatefulInteractiveElement as _, TestAppContext,
        VisualTestContext, size,
    };
    use std::{cell::Cell, rc::Rc};

    struct DialogHost {
        clicks: Rc<Cell<usize>>,
    }

    impl Render for DialogHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            div().size_full().child(
                // A target beneath the dialog's backdrop, so tests can observe
                // whether presses reach the application while it is covered.
                div()
                    .id("background-target")
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(200.))
                    .on_click(move |_, _, _| clicks.set(clicks.get() + 1)),
            )
        }
    }

    /// A window of `window_size` whose root renders the dialog layer, with
    /// motion reduced so the entrance animation settles on its first frame.
    pub(crate) fn window(
        cx: &mut TestAppContext,
        window_size: gpui::Size<Pixels>,
    ) -> &mut VisualTestContext {
        let (cx, _) = window_with_click_count(cx, window_size);
        cx
    }

    /// [`window`], also returning how often the click target beneath the
    /// dialog was pressed.
    fn window_with_click_count(
        cx: &mut TestAppContext,
        window_size: gpui::Size<Pixels>,
    ) -> (&mut VisualTestContext, Rc<Cell<usize>>) {
        cx.update(|cx| {
            crate::init(cx);
            cx.set_reduce_motion(true);
        });
        let clicks = Rc::new(Cell::new(0));
        let counter = clicks.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|_| DialogHost { clicks: counter });
            crate::Root::new(view, window, cx)
        });
        cx.simulate_resize(window_size);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (cx, clicks)
    }

    fn open(
        cx: &mut VisualTestContext,
        build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
    ) {
        cx.update(|window, cx| window.open_dialog(cx, build));
        cx.run_until_parked();
        // Mount the layer and paint the current animation sample.
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// The dialog nodes in the last frame, as their role, label and
    /// description.
    #[cfg(feature = "test-support")]
    fn accessible_dialogs(window: &Window) -> Vec<(gpui::Role, Option<String>, Option<String>)> {
        let mut dialogs: Vec<_> = gpui_base::test_support::snapshots(window)
            .into_iter()
            .filter_map(|node| {
                let role = node.role()?;
                matches!(role, gpui::Role::Dialog | gpui::Role::AlertDialog).then(|| {
                    (
                        role,
                        node.label().map(str::to_owned),
                        node.description().map(str::to_owned),
                    )
                })
            })
            .collect();
        dialogs.sort_by_key(|(role, ..)| format!("{role:?}"));
        dialogs
    }

    /// A screen reader announces a dialog by its title, and an alert dialog
    /// with its description too, also when the alert is stacked on a dialog
    /// (#3595).
    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn a_dialog_is_named_by_its_title(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(900.), px(600.)));
        open(cx, |dialog, _, _| {
            dialog
                .title("Rename file")
                .child("Enter a new name for report.csv.")
        });
        cx.update(|window, cx| {
            window.open_alert_dialog(cx, |alert, _, _| {
                alert
                    .title(String::from("Replace existing file?"))
                    .description(SharedString::from(
                        "A file named report.csv already exists.",
                    ))
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));

        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            cx.update(|window, _| accessible_dialogs(window)),
            [
                (
                    gpui::Role::AlertDialog,
                    some("Replace existing file?"),
                    some("A file named report.csv already exists."),
                ),
                (gpui::Role::Dialog, some("Rename file"), None),
            ]
        );
    }

    /// Aspen fork: the Close button is named as `set_close_label` says, in
    /// the app's language, and "Close" until it is set.
    #[cfg(feature = "test-support")]
    #[gpui::test]
    fn the_close_button_is_named_in_the_apps_language(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(900.), px(600.)));
        let close_buttons = |cx: &mut VisualTestContext| {
            cx.update(|window, _| {
                gpui_base::test_support::snapshots(window)
                    .into_iter()
                    .filter(|node| node.role() == Some(gpui::Role::Button))
                    .filter_map(|node| node.label().map(str::to_owned))
                    .filter(|label| label == "Close" || label == "Cerrar")
                    .collect::<Vec<_>>()
            })
        };
        open(cx, |dialog, _, _| dialog.title("Rename file"));
        assert_eq!(close_buttons(cx), ["Close"]);
        cx.update(|window, cx| {
            crate::set_close_label("Cerrar", cx);
            window.refresh();
            window.draw(cx).clear(cx);
        });
        assert_eq!(close_buttons(cx), ["Cerrar"]);
    }

    /// A composed title has no text before it renders, so it does not name
    /// the dialog.
    #[test]
    fn only_plain_text_names_a_dialog() {
        assert_eq!(plain_text(&"Title").as_deref(), Some("Title"));
        assert_eq!(plain_text(&String::from("Title")).as_deref(), Some("Title"));
        assert_eq!(
            plain_text(&SharedString::from("Title")).as_deref(),
            Some("Title")
        );
        assert_eq!(plain_text(&div().child("Title")), None);
    }

    /// Draws one frame, so an exit transition samples the clock at its
    /// current value.
    fn frame(cx: &mut VisualTestContext) {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }

    fn surface(cx: &mut VisualTestContext, layer_ix: usize) -> Bounds<Pixels> {
        let selector = ["dialog-0", "dialog-1"][layer_ix];
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("dialog layer {layer_ix} was not painted"))
    }

    #[gpui::test]
    fn dialog_shadow_respects_the_callers_style(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(900.), px(600.)));
        let mut custom = dialog_shadow(1.).remove(0);
        custom.blur_radius = px(7.);
        for shadows in [None, Some(vec![]), Some(vec![custom])] {
            let expected = shadows.clone().unwrap_or_else(|| dialog_shadow(1.));
            open(cx, move |dialog, _, _| match &shadows {
                Some(shadows) => dialog.shadow(shadows.clone()),
                None => dialog,
            });
            cx.update(|window, _| {
                let painted = &window.rendered_scene().shadows;
                assert_eq!(painted.len(), expected.len());
                for (shadow, style) in painted.iter().zip(&expected) {
                    assert_eq!(
                        shadow.blur_radius,
                        style.blur_radius.scale(window.scale_factor())
                    );
                }
            });
            cx.update(|window, cx| window.close_dialog(cx));
            cx.run_until_parked();
        }
    }

    /// The clamp must not touch a dialog that already fits: the default width
    /// and the tenth-of-the-viewport top offset are the documented contract.
    #[gpui::test]
    fn a_dialog_that_fits_keeps_its_default_width_and_top_offset(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        open(cx, |dialog, _, _| dialog.title("Fits").child("body"));

        let bounds = surface(cx, 0);
        assert_eq!(bounds.size.width, px(448.));
        assert_eq!(bounds.origin.x, px(276.));
        assert_eq!(bounds.origin.y, px(80.));
    }

    /// `max_w` caps the surface below its requested width; the placement must
    /// use the width that actually paints, or the dialog sits off-center with
    /// a wide margin on one side and a narrow one on the other.
    #[gpui::test]
    fn a_dialog_capped_by_max_width_stays_centered(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        open(cx, |dialog, _, _| {
            dialog
                .w(px(600.))
                .max_w(px(300.))
                .title("Capped")
                .child("body")
        });

        let bounds = surface(cx, 0);
        assert_eq!(bounds.size.width, px(300.));
        assert_eq!(
            bounds.center().x,
            px(500.),
            "the capped surface should stay centered: {bounds:?}"
        );
    }

    /// A dialog wider and taller than the window must shrink to the viewport
    /// instead of running off both edges. It also gives up the usual top
    /// offset so that space is available to its content, while its footer
    /// remains inside the surface rather than clipped below it.
    #[gpui::test]
    fn a_dialog_larger_than_the_window_stays_inside_it(cx: &mut TestAppContext) {
        let viewport = size(px(400.), px(300.));
        let cx = window(cx, viewport);
        open(cx, |dialog, _, _| {
            dialog
                .w(px(800.))
                .title("Too big")
                .child(div().h(px(1000.)).child("tall body"))
                .footer(div().h(px(32.)).debug_selector(|| "footer-probe".into()))
        });

        let bounds = surface(cx, 0);
        let footer = cx.debug_bounds("footer-probe").unwrap();
        let margin = px(16.);
        assert!(
            bounds.origin.x >= margin && bounds.right() <= viewport.width - margin,
            "the dialog ran off the sides: {bounds:?}"
        );
        assert!(
            bounds.bottom() <= viewport.height - margin,
            "the dialog ran off the bottom: {bounds:?}"
        );
        assert_eq!(bounds.origin.y, margin);
        assert!(
            footer.bottom() <= bounds.bottom(),
            "the footer was clipped below the dialog: footer {footer:?}, dialog {bounds:?}"
        );
    }

    /// Aspen fork: on a phone the overlay dims the window under the notch and down to a keyboard
    /// drawn over it, as the TypeScript client's does (`overlayClass`), and the dialog stands
    /// between the notch and the home indicator, or the keyboard while it is up, its margin clear
    /// of either.
    #[gpui::test]
    fn the_overlay_ends_at_a_keyboard_and_the_dialog_keeps_clear_of_the_insets(
        cx: &mut TestAppContext,
    ) {
        let viewport = size(px(390.), px(844.));
        let cx = window(cx, viewport);
        let margin = px(16.);
        let safe_area = Edges {
            top: px(59.),
            bottom: px(34.),
            ..Edges::default()
        };
        cx.simulate_insets(gpui::WindowInsets {
            safe_area,
            ..gpui::WindowInsets::default()
        });
        open(cx, |dialog, _, _| {
            dialog
                .centered()
                .w(px(448.))
                .title("Add new")
                .child(div().h(px(200.)))
        });
        fn dim(cx: &mut VisualTestContext) -> Bounds<Pixels> {
            cx.debug_bounds("dialog-dim")
                .expect("the overlay was not painted")
        }
        let between = |surface: Bounds<Pixels>, top: Pixels, bottom: Pixels| {
            assert_eq!(surface.left(), margin, "{surface:?}");
            assert_eq!(surface.right(), viewport.width - margin, "{surface:?}");
            assert!(
                surface.top() >= top && surface.bottom() <= bottom,
                "{surface:?} is not between {top:?} and {bottom:?}"
            );
            // Centred, to the pixel it is snapped to.
            assert!(
                (surface.center().y - (top + bottom) / 2.).abs() <= px(1.),
                "{surface:?} is not centred between {top:?} and {bottom:?}"
            );
        };
        assert_eq!(dim(cx), Bounds::new(point(px(0.), px(0.)), viewport));
        between(
            surface(cx, 0),
            safe_area.top,
            viewport.height - safe_area.bottom,
        );

        let keyboard = px(300.);
        cx.simulate_insets(gpui::WindowInsets {
            safe_area,
            ime: Edges {
                bottom: keyboard,
                ..Edges::default()
            },
            ..gpui::WindowInsets::default()
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            dim(cx),
            Bounds::new(
                point(px(0.), px(0.)),
                size(viewport.width, viewport.height - keyboard)
            )
        );
        // The home indicator's depth is kept above the keyboard, as it is above the window's foot.
        between(
            surface(cx, 0),
            safe_area.top,
            viewport.height - keyboard - safe_area.bottom,
        );
    }

    /// `Dialog::button_props` overrides only the fields it sets.
    #[gpui::test]
    fn dialog_button_props_merge_with_what_the_dialog_already_carries(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(400.), px(300.)));
        cx.update(|_, cx| {
            let dialog = Dialog::new(cx)
                .button_props(DialogButtonProps::default().cancel_text("Keep"))
                .button_props(DialogButtonProps::default().ok_text("Delete"))
                .button_props(DialogButtonProps::default().ok_variant(ButtonVariant::Danger));

            assert_eq!(dialog.button_props.ok_text.as_deref(), Some("Delete"));
            assert_eq!(dialog.button_props.cancel_text.as_deref(), Some("Keep"));
            assert_eq!(dialog.button_props.ok_variant, Some(ButtonVariant::Danger));
        });
    }

    /// Each stacked dialog steps down 16px; the deepest one must still end
    /// above the bottom margin.
    #[gpui::test]
    fn stacked_dialogs_each_fit_the_window(cx: &mut TestAppContext) {
        let viewport = size(px(400.), px(300.));
        let cx = window(cx, viewport);
        open(cx, |dialog, _, _| {
            dialog.title("First").child(div().h(px(1000.)))
        });
        open(cx, |dialog, _, _| {
            dialog.title("Second").child(div().h(px(1000.)))
        });

        let first = surface(cx, 0);
        let second = surface(cx, 1);
        assert_eq!(second.origin.y, first.origin.y + px(16.));
        assert!(first.bottom() <= viewport.height - px(16.), "{first:?}");
        assert!(second.bottom() <= viewport.height - px(16.), "{second:?}");
        assert!(second.size.height < first.size.height);
    }

    #[gpui::test]
    fn test_dialog_entrance_builder(cx: &mut TestAppContext) {
        cx.update(crate::init);
        cx.update(|cx| {
            assert_eq!(Dialog::new(cx).props.entrance, DialogEntrance::Grow);
            for entrance in [
                DialogEntrance::SlideDown,
                DialogEntrance::Fade,
                DialogEntrance::FadeSlide,
                DialogEntrance::Grow,
                DialogEntrance::None,
            ] {
                assert_eq!(Dialog::new(cx).entrance(entrance).props.entrance, entrance);
            }
        });
    }

    #[gpui::test]
    fn reduced_motion_displays_every_entrance_at_rest(cx: &mut TestAppContext) {
        for entrance in [
            DialogEntrance::SlideDown,
            DialogEntrance::Fade,
            DialogEntrance::FadeSlide,
            DialogEntrance::Grow,
            DialogEntrance::None,
        ] {
            let cx = window(cx, size(px(1000.), px(800.)));
            open(cx, move |dialog, _, _| {
                dialog
                    .title("Entrance")
                    .child("body")
                    .entrance(entrance)
                    .margin_top(px(300.))
            });
            assert_eq!(surface(cx, 0).top(), px(300.));
        }
    }

    /// Aspen fork: a dialog that grows is where it comes to rest from its first frame, so a press
    /// aimed at what it shows arrives while it opens.
    #[gpui::test]
    fn a_growing_dialog_is_in_its_place_while_it_opens(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        open(cx, |dialog, _, _| {
            dialog.title("Growing").child("body").margin_top(px(300.))
        });
        let opening = surface(cx, 0);
        assert_eq!(opening.top(), px(300.));
        for passed in [Duration::from_millis(90), Duration::from_secs(1)] {
            cx.background_executor.advance_clock(passed);
            frame(cx);
            assert_eq!(surface(cx, 0), opening);
        }
    }

    #[gpui::test]
    fn no_entrance_displays_immediately_and_keeps_keyboard_dismissal(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        open(cx, |dialog, _, _| {
            dialog
                .title("Immediate")
                .child("body")
                .entrance(DialogEntrance::None)
                .margin_top(px(300.))
        });
        assert_eq!(surface(cx, 0).top(), px(300.));
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| assert!(WindowState::read(window, cx).active_dialogs.is_empty()));
    }

    /// Closing keeps the dialog mounted until the entrance plays back out, and
    /// the dialog stops counting as active before it leaves the screen.
    #[gpui::test]
    fn closing_plays_the_entrance_backwards_before_the_dialog_unmounts(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        open(cx, |dialog, _, _| {
            dialog
                .title("Closing")
                .child("body")
                .entrance(DialogEntrance::SlideDown)
                .margin_top(px(300.))
        });

        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| window.close_dialog(cx));
        frame(cx);
        // The exit starts from the resting position and the dialog is already
        // logically inactive, though it still paints.
        cx.update(|window, cx| {
            assert_eq!(WindowState::read(window, cx).active_dialogs.len(), 1);
            assert!(!window.has_active_dialog(cx));
        });
        assert_eq!(surface(cx, 0).top(), px(300.));

        // Halfway through, the surface has slid up between rest and the top.
        cx.background_executor
            .advance_clock(*ANIMATION_DURATION / 2);
        frame(cx);
        cx.update(|window, cx| assert_eq!(WindowState::read(window, cx).active_dialogs.len(), 1));
        let halfway = surface(cx, 0).top();
        assert!(
            halfway > px(0.) && halfway < px(300.),
            "the closing dialog should slide back up: {halfway:?}"
        );

        // Once the transition finishes the dialog leaves the window state.
        cx.background_executor
            .advance_clock(*ANIMATION_DURATION / 2 + Duration::from_millis(1));
        frame(cx);
        cx.update(|window, cx| {
            assert!(WindowState::read(window, cx).active_dialogs.is_empty());
            assert!(!window.has_active_dialog(cx));
        });
        assert!(cx.debug_bounds("dialog-0").is_none());
    }

    #[gpui::test]
    fn reduced_motion_closes_in_a_single_frame(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        open(cx, |dialog, _, _| dialog.title("Reduced").child("body"));
        cx.update(|window, cx| window.close_dialog(cx));
        cx.update(|window, cx| {
            assert!(WindowState::read(window, cx).active_dialogs.is_empty());
            assert!(!window.has_active_dialog(cx));
        });
    }

    #[gpui::test]
    fn zero_theme_duration_closes_fade_entrances_immediately(cx: &mut TestAppContext) {
        for entrance in [DialogEntrance::Fade, DialogEntrance::FadeSlide] {
            let cx = window(cx, size(px(1000.), px(800.)));
            cx.update(|_, cx| {
                cx.set_reduce_motion(false);
                crate::Theme::update(cx, |theme| theme.motion.duration_normal = Duration::ZERO);
            });
            open(cx, move |dialog, _, _| {
                dialog.title("Immediate").child("body").entrance(entrance)
            });
            cx.update(|window, cx| window.close_dialog(cx));
            cx.update(|window, cx| {
                assert!(WindowState::read(window, cx).active_dialogs.is_empty());
                assert!(!window.has_active_dialog(cx));
            });
        }
    }

    /// Opening a new dialog while the previous one is leaving keeps both
    /// mounted for the exit: the new dialog owns focus and survives it.
    #[gpui::test]
    fn reopening_during_the_exit_keeps_the_new_dialog(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        open(cx, |dialog, _, _| dialog.title("First").child("body"));
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| window.close_dialog(cx));
        frame(cx);

        open(cx, |dialog, _, _| dialog.title("Second").child("body"));
        cx.update(|window, cx| {
            let state = WindowState::read(window, cx);
            assert_eq!(state.active_dialogs.len(), 2);
            assert!(state.active_dialogs[0].closing);
            assert!(!state.active_dialogs[1].closing);
            assert!(
                state.active_dialogs[1]
                    .focus_handle()
                    .contains_focused(window, cx),
                "the reopened dialog owns focus while the old one leaves"
            );
        });

        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        // The old dialog is gone and the new one moves up to its layer.
        frame(cx);
        cx.update(|window, cx| {
            let state = WindowState::read(window, cx);
            assert_eq!(state.active_dialogs.len(), 1);
            assert!(!state.active_dialogs[0].closing);
            assert!(
                state.active_dialogs[0]
                    .focus_handle()
                    .contains_focused(window, cx)
            );
            assert!(window.has_active_dialog(cx));
        });
        assert_eq!(surface(cx, 0).top(), px(80.));
        assert!(cx.debug_bounds("dialog-1").is_none());
    }

    /// A dialog closed through its exit transition gives the focus back to
    /// what had it before it opened, once the transition is over.
    #[gpui::test]
    fn a_deferred_close_restores_the_focus_it_remembered(cx: &mut TestAppContext) {
        use crate::input::InputState;
        use gpui::Focusable as _;

        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let background = cx.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        cx.update(|window, cx| background.focus_handle(cx).focus(window, cx));

        open(cx, |dialog, _, _| dialog.title("Closing").child("body"));
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| Dialog::defer_close_dialog(window, cx));
        frame(cx);

        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        cx.update(|window, cx| {
            assert!(
                background.focus_handle(cx).is_focused(window),
                "the focus went back to what had it before the dialog opened"
            );
        });
    }

    /// A dialog closed through its exit transition does not take the focus
    /// back when the application has given it to its own content while the
    /// transition was still running.
    #[gpui::test]
    fn a_deferred_close_keeps_a_focus_moved_during_the_exit(cx: &mut TestAppContext) {
        use crate::input::InputState;
        use gpui::Focusable as _;

        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let before = cx.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        let after = cx.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        cx.update(|window, cx| before.focus_handle(cx).focus(window, cx));

        open(cx, |dialog, _, _| dialog.title("Closing").child("body"));
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| Dialog::defer_close_dialog(window, cx));
        frame(cx);
        // The application focuses its own content while the dialog is still
        // leaving.
        cx.update(|window, cx| after.focus_handle(cx).focus(window, cx));
        frame(cx);

        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        cx.update(|window, cx| {
            assert!(
                after.focus_handle(cx).is_focused(window),
                "the focus stayed with what the application focused during the exit"
            );
        });
    }

    /// A dialog opened while the previous one is leaving takes the place of a
    /// lone dialog, rather than stacking on the closing one and snapping into
    /// place when its exit ends.
    #[gpui::test]
    fn a_closing_dialog_does_not_offset_the_next_one(cx: &mut TestAppContext) {
        for body_height in [px(40.), px(1000.)] {
            let cx = window(cx, size(px(1000.), px(800.)));
            cx.update(|_, cx| cx.set_reduce_motion(false));
            open(cx, |dialog, _, _| dialog.title("First").child("body"));
            cx.background_executor.advance_clock(*ANIMATION_DURATION);
            frame(cx);
            cx.update(|window, cx| window.close_dialog(cx));
            frame(cx);

            open(cx, move |dialog, _, _| {
                dialog
                    .title("Second")
                    .child(div().h(body_height))
                    .entrance(DialogEntrance::None)
            });
            let during_exit = surface(cx, 1);

            cx.background_executor
                .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
            frame(cx);
            frame(cx);
            assert!(cx.debug_bounds("dialog-1").is_none());
            assert_eq!(during_exit, surface(cx, 0));
        }
    }

    /// Closing the top of a stack only removes that dialog: the one below stays
    /// mounted and becomes the active dialog for the duration of the exit.
    #[gpui::test]
    fn closing_the_top_dialog_leaves_the_one_below_mounted(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        open(cx, |dialog, _, _| dialog.title("First").child("body"));
        open(cx, |dialog, _, _| dialog.title("Second").child("body"));

        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| window.close_dialog(cx));
        frame(cx);
        cx.update(|window, cx| {
            assert_eq!(WindowState::read(window, cx).active_dialogs.len(), 2);
            assert!(window.has_active_dialog(cx));
        });
        assert!(
            cx.debug_bounds("dialog-0").is_some(),
            "the lower dialog stays"
        );
        assert!(
            cx.debug_bounds("dialog-1").is_some(),
            "the closing dialog still paints its exit"
        );

        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        cx.update(|window, cx| {
            assert_eq!(WindowState::read(window, cx).active_dialogs.len(), 1);
            assert!(window.has_active_dialog(cx));
        });
        assert!(cx.debug_bounds("dialog-0").is_some());
        assert!(cx.debug_bounds("dialog-1").is_none());
    }

    /// A leaving dialog releases input: a press that the open backdrop used to
    /// swallow now reaches the application beneath it.
    #[gpui::test]
    fn closing_dialog_does_not_block_input_beneath_it(cx: &mut TestAppContext) {
        let (cx, clicks) = window_with_click_count(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        open(cx, |dialog, _, _| {
            dialog
                .title("Closing")
                .child("body")
                .margin_top(px(300.))
                .overlay_closable(false)
        });

        // The open dialog covers the window: the backdrop stops the press
        // before it can reach the target underneath.
        let backdrop_point = point(px(100.), px(60.));
        cx.simulate_click(backdrop_point, gpui::Modifiers::default());
        assert_eq!(clicks.get(), 0, "an open dialog blocked the application");

        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| window.close_dialog(cx));
        frame(cx);
        cx.simulate_click(backdrop_point, gpui::Modifiers::default());
        assert_eq!(
            clicks.get(),
            1,
            "the closing dialog swallowed a press meant for the application"
        );
    }

    #[gpui::test]
    fn zero_theme_duration_displays_fade_entrances_immediately(cx: &mut TestAppContext) {
        for entrance in [DialogEntrance::Fade, DialogEntrance::FadeSlide] {
            let cx = window(cx, size(px(1000.), px(800.)));
            cx.update(|_, cx| {
                cx.set_reduce_motion(false);
                crate::Theme::update(cx, |theme| theme.motion.duration_normal = Duration::ZERO);
            });
            open(cx, move |dialog, _, _| {
                dialog
                    .title("Immediate")
                    .child("body")
                    .entrance(entrance)
                    .margin_top(px(300.))
            });
            assert_eq!(surface(cx, 0).top(), px(300.));
        }
    }

    #[gpui::test]
    fn alert_dialog_uses_the_same_entrance(cx: &mut TestAppContext) {
        for entrance in [
            DialogEntrance::SlideDown,
            DialogEntrance::Fade,
            DialogEntrance::FadeSlide,
            DialogEntrance::None,
        ] {
            let cx = window(cx, size(px(1000.), px(800.)));
            cx.update(|window, cx| {
                let alert = crate::dialog::AlertDialog::new(cx)
                    .title("Alert")
                    .entrance(entrance);
                assert_eq!(alert.build_surface(window, cx).props.entrance, entrance);
                window.open_alert_dialog(cx, move |alert, _, _| {
                    alert.title("Alert").entrance(entrance)
                });
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert_eq!(surface(cx, 0).top(), px(80.));
        }
    }

    /// Closing fades the surface itself, not only the layer: the base host
    /// paints in a deferred pass, where ancestor opacity no longer applies.
    #[gpui::test]
    fn closing_fades_the_dialog_surface(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        open(cx, |dialog, _, _| {
            dialog
                .title("Fading")
                .child("body")
                .margin_top(px(300.))
                .entrance(DialogEntrance::Fade)
        });
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| window.close_dialog(cx));
        frame(cx);
        assert_eq!(
            surface_alpha(cx),
            1.0,
            "the exit should start fully visible"
        );

        cx.background_executor
            .advance_clock(Duration::from_millis(90));
        frame(cx);
        let alpha = surface_alpha(cx);
        assert!(
            alpha > 0.0 && alpha < 1.0,
            "the closing surface should fade, but its background is {alpha}"
        );
    }

    #[gpui::test]
    fn closing_during_entrance_reverses_from_the_current_sample(cx: &mut TestAppContext) {
        for entrance in [
            DialogEntrance::SlideDown,
            DialogEntrance::Fade,
            DialogEntrance::FadeSlide,
        ] {
            let cx = window(cx, size(px(1000.), px(800.)));
            cx.update(|_, cx| cx.set_reduce_motion(false));
            open(cx, move |dialog, _, _| {
                dialog
                    .title("Interrupted")
                    .child("body")
                    .margin_top(px(300.))
                    .entrance(entrance)
            });
            cx.background_executor
                .advance_clock(Duration::from_millis(40));
            frame(cx);
            let before = surface(cx, 0);
            let alpha = surface_alpha(cx);
            assert!(alpha > 0. && alpha < 1.);
            cx.update(|window, cx| window.close_dialog(cx));
            frame(cx);
            assert_eq!(surface(cx, 0), before, "{entrance:?} jumped on close");
            assert!((surface_alpha(cx) - alpha).abs() < 0.001);
            cx.background_executor
                .advance_clock(Duration::from_millis(20));
            frame(cx);
            assert!(surface_alpha(cx) < alpha);
            assert!(surface(cx, 0).top() <= before.top());
        }
    }

    #[gpui::test]
    fn exiting_content_rejects_clicks_focus_and_text_input(cx: &mut TestAppContext) {
        use crate::input::{Input, InputState};
        use gpui::Focusable as _;

        for deferred in [false, true] {
            let cx = window(cx, size(px(1000.), px(800.)));
            let input = cx.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
            let clicks = Rc::new(Cell::new(0));
            let counter = clicks.clone();
            let field = input.clone();
            cx.update(|_, cx| cx.set_reduce_motion(false));
            open(cx, move |dialog, _, _| {
                let counter = counter.clone();
                dialog
                    .title("Form")
                    .child(
                        div()
                            .debug_selector(|| "exit-input".into())
                            .child(Input::new(&field)),
                    )
                    .footer(
                        div().debug_selector(|| "exit-button".into()).child(
                            Button::new("custom")
                                .label("Custom action")
                                .w_full()
                                .on_click(move |_, _, _| counter.set(counter.get() + 1)),
                        ),
                    )
            });
            cx.background_executor.advance_clock(*ANIMATION_DURATION);
            frame(cx);
            let button = cx.debug_bounds("exit-button").unwrap().center();
            cx.simulate_click(button, gpui::Modifiers::default());
            assert_eq!(clicks.get(), 1);
            cx.update(|window, cx| input.focus_handle(cx).focus(window, cx));
            cx.simulate_input("before");
            assert_eq!(input.read_with(cx, |input, _| input.value()), "before");
            cx.update(|window, cx| {
                if deferred {
                    Dialog::defer_close_dialog(window, cx);
                } else {
                    window.close_dialog(cx);
                }
            });
            frame(cx);
            let button = cx.debug_bounds("exit-button").unwrap().center();
            cx.simulate_click(button, gpui::Modifiers::default());
            assert_eq!(clicks.get(), 1, "a closing footer button ran its callback");
            let field = cx.debug_bounds("exit-input").unwrap().center();
            cx.simulate_click(field, gpui::Modifiers::default());
            cx.simulate_input("after");
            assert_eq!(input.read_with(cx, |input, _| input.value()), "before");
            for key in ["tab", "shift-tab"] {
                cx.simulate_keystrokes(key);
                frame(cx);
                cx.update(|window, cx| assert!(!input.focus_handle(cx).is_focused(window)));
            }
            // Keyboard/a11y focus requests must not revive the exiting scope.
            cx.update(|window, cx| input.focus_handle(cx).focus(window, cx));
            frame(cx);
            cx.update(|window, cx| assert!(!input.focus_handle(cx).is_focused(window)));
            cx.simulate_input("after");
            assert_eq!(input.read_with(cx, |input, _| input.value()), "before");
        }
    }

    /// Opening a dialog puts focus on its first control, so typing goes
    /// straight into the form (#2068).
    #[gpui::test]
    fn opening_focuses_the_first_input(cx: &mut TestAppContext) {
        use crate::input::{Input, InputState};
        use gpui::Focusable as _;

        let cx = window(cx, size(px(1000.), px(800.)));
        let input = cx.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        let field = input.clone();
        open(cx, move |dialog, _, _| {
            dialog
                .title("Rename")
                .child(Input::new(&field))
                .footer(Button::new("save").label("Save"))
        });
        cx.update(|window, cx| assert!(input.focus_handle(cx).is_focused(window)));
        cx.simulate_input("draft");
        assert_eq!(input.read_with(cx, |input, _| input.value()), "draft");
    }

    /// The focused input's ring is painted outside its border; the dialog's
    /// clipped body must leave room for it rather than cut its top and bottom.
    #[gpui::test]
    fn focus_ring_is_not_clipped_by_the_body(cx: &mut TestAppContext) {
        use crate::input::{Input, InputState};

        let cx = window(cx, size(px(1000.), px(800.)));
        let input = cx.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        open(cx, move |dialog, _, _| {
            dialog
                .title("Rename")
                .child(Input::new(&input))
                .footer(Button::new("save").label("Save"))
        });
        // Let the entrance finish so the surface is at its resting size.
        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        let ring = cx
            .debug_bounds("focus-ring")
            .expect("the focused input draws its ring");
        let scale = cx.update(|window, _| window.scale_factor());
        let (top, bottom) = (
            f32::from(ring.top()) * scale,
            f32::from(ring.bottom()) * scale,
        );
        // A rounded border is painted as several slices, each masked to its
        // band; together they must reach the ring's top and bottom edges.
        let (mask_top, mask_bottom) = cx.update(|window, _| {
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| {
                    (quad.bounds.origin.y.0 - top).abs() < 1.0
                        && (quad.bounds.bottom().0 - bottom).abs() < 1.0
                        && quad.border_widths.top.0 > 0.0
                })
                .map(|quad| quad.content_mask.bounds)
                .fold((f32::MAX, f32::MIN), |(lo, hi), mask| {
                    (lo.min(mask.origin.y.0), hi.max(mask.bottom().0))
                })
        });
        assert!(
            mask_top <= top + 0.5 && mask_bottom >= bottom - 0.5,
            "ring {top}..{bottom} is clipped to {mask_top}..{mask_bottom}"
        );
    }

    /// Without a text field, the first button in the tab order takes focus;
    /// the close button, painted last, does not.
    #[gpui::test]
    fn opening_focuses_the_first_button(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let (cancel, ok) = cx.update(|_, cx| (cx.focus_handle(), cx.focus_handle()));
        let (first, second) = (cancel.clone(), ok.clone());
        open(cx, move |dialog, _, _| {
            dialog.title("Delete?").child("body").footer(
                div()
                    .child(Button::new("cancel").label("Cancel").track_focus(&first))
                    .child(Button::new("ok").label("Delete").track_focus(&second)),
            )
        });
        cx.update(|window, _| {
            assert!(cancel.is_focused(window));
            assert!(!ok.is_focused(window));
        });
    }

    /// The button a dialog focuses on opening draws no focus ring, because
    /// the user did not move focus there; the ring shows once they press Tab.
    #[gpui::test]
    fn the_button_focused_on_opening_shows_its_ring_only_after_tab(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let (cancel, ok) = cx.update(|_, cx| (cx.focus_handle(), cx.focus_handle()));
        let (first, second) = (cancel.clone(), ok.clone());
        open(cx, move |dialog, _, _| {
            dialog.title("Delete?").child("body").footer(
                div()
                    .child(Button::new("cancel").label("Cancel").track_focus(&first))
                    .child(Button::new("ok").label("Delete").track_focus(&second)),
            )
        });
        cx.update(|window, _| assert!(cancel.is_focused(window)));
        assert!(
            cx.debug_bounds("focus-ring").is_none(),
            "the button focused on opening draws no ring"
        );

        cx.simulate_keystrokes("tab");
        frame(cx);
        cx.update(|window, _| assert!(ok.is_focused(window)));
        assert!(
            cx.debug_bounds("focus-ring").is_some(),
            "the button reached with Tab draws its ring"
        );
    }

    /// A control the application focuses while opening the dialog keeps
    /// focus instead of being moved to the first one.
    #[gpui::test]
    fn opening_keeps_focus_the_application_chose(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let (first, chosen) = cx.update(|_, cx| (cx.focus_handle(), cx.focus_handle()));
        let (first_button, chosen_button) = (first.clone(), chosen.clone());
        let focus = chosen.clone();
        cx.update(move |window, cx| {
            window.open_dialog(cx, move |dialog, _, _| {
                dialog.title("Choose").footer(
                    div()
                        .child(
                            Button::new("first")
                                .label("First")
                                .track_focus(&first_button),
                        )
                        .child(
                            Button::new("chosen")
                                .label("Chosen")
                                .track_focus(&chosen_button),
                        ),
                )
            });
            focus.focus(window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, _| {
            assert!(chosen.is_focused(window));
            assert!(!first.is_focused(window));
        });
    }

    /// A dialog with nothing focusable keeps focus on itself, so Escape and
    /// the dialog's actions still reach it.
    #[gpui::test]
    fn opening_without_controls_keeps_the_dialog_focused(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        open(cx, |dialog, _, _| {
            dialog.close_button(false).child("Read only")
        });
        cx.update(|window, cx| {
            let state = WindowState::read(window, cx);
            assert!(state.active_dialogs[0].focus_handle().is_focused(window));
        });
    }

    /// Closing returns focus to what held it before the dialog opened, after
    /// focus had moved to a control inside.
    #[gpui::test]
    fn closing_restores_focus_after_initial_focus(cx: &mut TestAppContext) {
        use crate::input::{Input, InputState};
        use gpui::Focusable as _;

        let cx = window(cx, size(px(1000.), px(800.)));
        let background = cx.update(|_, cx| cx.focus_handle());
        cx.update(|window, cx| background.focus(window, cx));
        let input = cx.update(|window, cx| cx.new(|cx| InputState::new(window, cx)));
        let field = input.clone();
        open(cx, move |dialog, _, _| {
            dialog.title("Rename").child(Input::new(&field))
        });
        cx.update(|window, cx| assert!(input.focus_handle(cx).is_focused(window)));

        cx.update(|window, cx| window.close_dialog(cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, _| assert!(background.is_focused(window)));
    }

    /// When the focused control leaves the tree, as in a section switch,
    /// focus returns to the dialog, so Escape still closes it.
    #[gpui::test]
    fn removing_the_focused_control_keeps_escape_working(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let button = cx.update(|_, cx| cx.focus_handle());
        let show_button = Rc::new(Cell::new(true));
        let (tracked, shown) = (button.clone(), show_button.clone());
        open(cx, move |dialog, _, _| {
            dialog
                .title("Settings")
                .child(div().when(shown.get(), |this| {
                    this.child(Button::new("theme").label("Theme").track_focus(&tracked))
                }))
        });
        cx.update(|window, _| assert!(button.is_focused(window)));

        show_button.set(false);
        frame(cx);
        cx.update(|window, cx| {
            let state = WindowState::read(window, cx);
            assert!(state.active_dialogs[0].focus_handle().is_focused(window));
        });

        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| assert!(WindowState::read(window, cx).active_dialogs.is_empty()));
    }

    /// Focus lost inside a dialog goes to the closest focusable ancestor that
    /// is still rendered, such as a panel the application tracks, before the
    /// dialog itself.
    #[gpui::test]
    fn removing_the_focused_control_focuses_its_closest_remaining_ancestor(
        cx: &mut TestAppContext,
    ) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let (panel, button) = cx.update(|_, cx| (cx.focus_handle(), cx.focus_handle()));
        let show_button = Rc::new(Cell::new(true));
        let (tracked_panel, tracked_button, shown) =
            (panel.clone(), button.clone(), show_button.clone());
        open(cx, move |dialog, window, _| {
            let panel_focused = tracked_panel.is_focused(window);
            dialog.title("Settings").child(
                div()
                    .track_focus(&tracked_panel)
                    .when(panel_focused, |this| {
                        this.child(div().size_1().debug_selector(|| "panel-focused".into()))
                    })
                    .when(shown.get(), |this| {
                        this.child(
                            Button::new("theme")
                                .label("Theme")
                                .track_focus(&tracked_button),
                        )
                    }),
            )
        });
        cx.update(|window, _| assert!(button.is_focused(window)));

        show_button.set(false);
        frame(cx);
        cx.update(|window, _| assert!(panel.is_focused(window)));
        assert!(
            cx.debug_bounds("panel-focused").is_some(),
            "a frame is drawn with the recovered focus"
        );
    }

    /// Confirming a dialog stacked on another gives the focus back to the
    /// control that opened it once the exit transition ends, rather than to
    /// the dialog below.
    #[gpui::test]
    fn a_deferred_close_above_a_dialog_returns_focus_to_its_trigger(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let trigger = cx.update(|_, cx| cx.focus_handle());
        let tracked = trigger.clone();
        open(cx, move |dialog, _, _| {
            dialog
                .title("Below")
                .child(Button::new("trigger").label("Delete").track_focus(&tracked))
        });
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| trigger.focus(window, cx));
        frame(cx);

        open(cx, |dialog, _, _| dialog.title("Confirm").child("body"));
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| Dialog::defer_close_dialog(window, cx));
        frame(cx);
        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        cx.update(|window, _| assert!(trigger.is_focused(window)));
    }

    /// Confirming a dialog opened from a sheet gives the focus back to the
    /// control in the sheet that opened it, rather than to the sheet.
    #[gpui::test]
    fn a_deferred_close_above_a_sheet_returns_focus_to_its_trigger(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let trigger = cx.update(|_, cx| cx.focus_handle());
        let tracked = trigger.clone();
        cx.update(|window, cx| {
            window.open_sheet(cx, move |sheet, _, _| {
                sheet
                    .title("Variables")
                    .child(Button::new("trigger").label("Delete").track_focus(&tracked))
            })
        });
        frame(cx);
        cx.update(|window, cx| trigger.focus(window, cx));
        frame(cx);

        open(cx, |dialog, _, _| dialog.title("Confirm").child("body"));
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        cx.update(|window, cx| Dialog::defer_close_dialog(window, cx));
        frame(cx);
        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        cx.update(|window, _| assert!(trigger.is_focused(window)));
    }

    /// When confirming removes the control that opened the dialog, as a
    /// "Delete this row?" confirmation does, focus goes to the sheet below
    /// once the exit transition ends, so Escape still closes it.
    #[gpui::test]
    fn a_deferred_close_that_removes_its_trigger_focuses_the_sheet(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let trigger = cx.update(|_, cx| cx.focus_handle());
        let show_trigger = Rc::new(Cell::new(true));
        let (tracked, shown) = (trigger.clone(), show_trigger.clone());
        cx.update(|window, cx| {
            window.open_sheet(cx, move |sheet, _, _| {
                sheet
                    .title("Variables")
                    .child(div().when(shown.get(), |this| {
                        this.child(Button::new("trigger").label("Delete").track_focus(&tracked))
                    }))
            })
        });
        frame(cx);
        cx.update(|window, cx| trigger.focus(window, cx));
        frame(cx);

        open(cx, |dialog, _, _| {
            dialog.title("Delete this row?").child("body")
        });
        cx.background_executor.advance_clock(*ANIMATION_DURATION);
        frame(cx);
        show_trigger.set(false);
        cx.update(|window, cx| Dialog::defer_close_dialog(window, cx));
        frame(cx);
        cx.background_executor
            .advance_clock(*ANIMATION_DURATION + Duration::from_millis(1));
        frame(cx);
        cx.update(|window, cx| {
            let state = WindowState::read(window, cx);
            let sheet = state
                .active_sheet
                .as_ref()
                .expect("the sheet is still open");
            assert!(sheet.focus_handle().is_focused(window));
        });

        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| assert!(WindowState::read(window, cx).active_sheet.is_none()));
    }

    /// A sheet keeps focus on itself when it opens. When a control the user
    /// focused leaves the tree, as when a list rebuilds its rows, focus
    /// returns to the sheet, so Escape still closes it.
    #[gpui::test]
    fn removing_the_focused_control_in_a_sheet_keeps_escape_working(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let button = cx.update(|_, cx| cx.focus_handle());
        let show_button = Rc::new(Cell::new(true));
        let (tracked, shown) = (button.clone(), show_button.clone());
        cx.update(|window, cx| {
            window.open_sheet(cx, move |sheet, _, _| {
                sheet
                    .title("Variables")
                    .child(div().when(shown.get(), |this| {
                        this.child(Button::new("row").label("Row").track_focus(&tracked))
                    }))
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| button.focus(window, cx));
        frame(cx);
        cx.update(|window, _| assert!(button.is_focused(window)));

        show_button.set(false);
        frame(cx);
        cx.update(|window, cx| {
            let state = WindowState::read(window, cx);
            let sheet = state
                .active_sheet
                .as_ref()
                .expect("the sheet is still open");
            assert!(sheet.focus_handle().is_focused(window));
        });

        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| assert!(WindowState::read(window, cx).active_sheet.is_none()));
    }

    /// The most opaque background painted at the surface's current bounds.
    fn surface_alpha(cx: &mut VisualTestContext) -> f32 {
        let bounds = cx.debug_bounds("dialog-0").unwrap();
        let scale = cx.update(|window, _| window.scale_factor());
        let left = f32::from(bounds.origin.x) * scale;
        let top = f32::from(bounds.origin.y) * scale;
        let width = f32::from(bounds.size.width) * scale;
        let height = f32::from(bounds.size.height) * scale;
        cx.update(|window, _| {
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| {
                    (quad.bounds.origin.x.0 - left).abs() < 1.0
                        && (quad.bounds.origin.y.0 - top).abs() < 1.0
                        && (quad.bounds.size.width.0 - width).abs() < 1.0
                        && (quad.bounds.size.height.0 - height).abs() < 1.0
                })
                .filter_map(|quad| quad.background.as_solid().map(|color| color.a))
                .fold(0.0_f32, f32::max)
        })
    }

    /// The dim behind a dialog fades with the surface on the way in, as it
    /// already does on the way out. The backdrop paints in the base's deferred
    /// pass, where the layer's own opacity no longer applies, so the entrance
    /// must paint the dim itself instead of leaving it at full strength.
    #[gpui::test]
    fn the_backdrop_fades_in_with_the_surface(cx: &mut TestAppContext) {
        for entrance in [
            DialogEntrance::SlideDown,
            DialogEntrance::Fade,
            DialogEntrance::FadeSlide,
        ] {
            let cx = window(cx, size(px(1000.), px(800.)));
            cx.update(|_, cx| cx.set_reduce_motion(false));
            open(cx, move |dialog, _, _| {
                dialog.title("Fading").child("body").entrance(entrance)
            });
            cx.background_executor
                .advance_clock(Duration::from_millis(20));
            frame(cx);

            let surface = surface_alpha(cx);
            let overlay = cx.update(|_, cx| cx.theme().overlay.a);
            let backdrop = backdrop_alpha(cx);
            assert!(
                surface < 0.95,
                "{entrance:?} should still be entering, surface alpha {surface}"
            );
            assert!(
                (backdrop - overlay * surface).abs() < 0.002,
                "{entrance:?}: the backdrop must fade with the surface, \
                 backdrop {backdrop}, overlay {overlay}, surface {surface}"
            );
        }
    }

    /// Aspen fork: a popover's dialog sits below what opened it at its start,
    /// turns above it where there is no room below, dims nothing, and closes on
    /// a press outside it.
    #[gpui::test]
    fn a_dialog_beside_its_opener_sits_below_it_or_above_without_room(cx: &mut TestAppContext) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let opener = Bounds::new(point(px(200.), px(100.)), size(px(80.), px(20.)));
        open(cx, move |dialog, _, _| {
            dialog
                .title("Card")
                .child(div().h(px(200.)))
                .beside(opener)
        });
        let card = surface(cx, 0);
        assert_eq!(card.origin, point(px(200.), px(124.)), "{card:?}");
        assert_eq!(backdrop_alpha(cx), 0., "a popover dimmed the window");

        cx.simulate_click(point(px(900.), px(700.)), gpui::Modifiers::default());
        frame(cx);
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx)));

        let at = Bounds::new(point(px(500.), px(700.)), size(px(0.), px(0.)));
        open(cx, move |dialog, _, _| {
            dialog.title("Card").child(div().h(px(200.))).beside(at)
        });
        let card = surface(cx, 0);
        assert_eq!(card.bottom(), px(696.), "{card:?}");
        assert_eq!(card.origin.x, px(500.), "{card:?}");
    }

    /// Aspen fork: a row's popover sits at the row's end, centred on it, and at
    /// its start where there is no room at its end; in a language read right to
    /// left the end is the left.
    #[gpui::test]
    fn a_dialog_beside_the_end_of_its_opener_sits_at_its_end_or_start_without_room(
        cx: &mut TestAppContext,
    ) {
        let cx = window(cx, size(px(1000.), px(800.)));
        let row = Bounds::new(point(px(0.), px(300.)), size(px(240.), px(40.)));
        open(cx, move |dialog, _, _| {
            dialog
                .w(px(300.))
                .title("Card")
                .child(div().h(px(200.)))
                .beside_end(row)
        });
        let card = surface(cx, 0);
        assert_eq!(card.origin.x, px(248.), "{card:?}");
        assert_eq!(card.center().y, row.center().y, "{card:?}");
        assert_eq!(backdrop_alpha(cx), 0., "a popover dimmed the window");
        cx.simulate_click(point(px(900.), px(700.)), gpui::Modifiers::default());
        frame(cx);
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx)));

        let near_the_end = Bounds::new(point(px(700.), px(300.)), size(px(240.), px(40.)));
        open(cx, move |dialog, _, _| {
            dialog
                .w(px(300.))
                .title("Card")
                .child(div().h(px(200.)))
                .beside_end(near_the_end)
        });
        let card = surface(cx, 0);
        assert_eq!(card.right(), px(692.), "{card:?}");
        cx.simulate_click(point(px(900.), px(700.)), gpui::Modifiers::default());
        frame(cx);
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx)));

        cx.update(|_, cx| gpui_base::LayoutDirection::Rtl.set_global(cx));
        let at_the_right = Bounds::new(point(px(760.), px(300.)), size(px(240.), px(40.)));
        open(cx, move |dialog, _, _| {
            dialog
                .w(px(300.))
                .title("Card")
                .child(div().h(px(200.)))
                .beside_end(at_the_right)
        });
        let card = surface(cx, 0);
        assert_eq!(card.right(), px(752.), "{card:?}");
    }

    /// The alpha of the dim painted behind the dialog, sampled in a corner the
    /// surface and its shadow never reach.
    fn backdrop_alpha(cx: &mut VisualTestContext) -> f32 {
        let scale = cx.update(|window, _| window.scale_factor());
        let at = point(px(5.), px(5.));
        let (x, y) = (f32::from(at.x) * scale, f32::from(at.y) * scale);
        cx.update(|window, _| {
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| {
                    x >= quad.bounds.origin.x.0
                        && x <= quad.bounds.right().0
                        && y >= quad.bounds.origin.y.0
                        && y <= quad.bounds.bottom().0
                })
                .filter_map(|quad| quad.background.as_solid().map(|color| color.a))
                .filter(|alpha| *alpha < 1.0)
                .fold(0.0_f32, f32::max)
        })
    }
}
