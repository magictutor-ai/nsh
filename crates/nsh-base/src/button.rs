//! `Button`: a press target with no look of its own.

use nsh_core::{AccessibilityState, element::Style, prelude::*};

use crate::roving::bar_item_with_entry;

/// The props of [`Button`].
#[derive(Debug, Clone, PartialEq, Props)]
pub struct ButtonProps {
    /// No presses, no press feedback; `disabled:` styles apply and screen
    /// readers say it is dimmed. A button in a disabled `Toolbar` is
    /// disabled too.
    #[prop(default)]
    pub disabled: Prop<bool>,
    /// Selected (a toggled trigger, the current tab): screen readers say so.
    /// The app owns the value and styles it.
    #[prop(default)]
    pub selected: Prop<bool>,
    // MagicTutor fork: 允许按钮声明自身为工具栏首选键盘入口（toolbar_focus_entry）；退场条件：上游 ButtonProps 原生支持 toolbar_focus_entry。
    /// Prefer this button as the keyboard entry of its Toolbar before any
    /// item has had focus.
    #[prop(default)]
    pub toolbar_focus_entry: Prop<bool>,
    /// The style while `selected` (and not disabled), as `selected:`
    /// classes.
    #[prop(default)]
    pub selected_style: Prop<Style>,
    /// Busy: its action is running (a "Saving…" button), and screen readers
    /// say so. Presses still count; the app sets `disabled` as well to
    /// refuse them.
    #[prop(default)]
    pub busy: Prop<bool>,
    /// Expanded or collapsed (ARIA's `aria-expanded`), for a button that
    /// opens something: `Some(true)` while what it opens is shown. `None`
    /// (the default): it opens nothing, and screen readers say neither.
    pub expanded: Prop<Option<bool>>,
    /// Opens a popup (ARIA's `aria-haspopup`): a menu or a popover the app
    /// shows itself, whose being open `expanded` says. Without it, an
    /// `expanded` button is a disclosure that shows its content in place.
    #[prop(default)]
    pub has_popup: Prop<bool>,
    /// What screen readers say, when its content is not enough (an icon).
    pub accessibility_label: Prop<Option<SharedString>>,
    /// What activating the button does, for screen readers, as a view's
    /// `accessibilityHint`.
    pub accessibility_hint: Prop<Option<SharedString>>,
    // MagicTutor fork: 补充无障碍附加说明，支持禁用原因提示；退场条件：上游 ButtonProps 原生支持 accessibility_description。
    /// Extra description for assistive technologies (e.g. why a button is disabled).
    pub accessibility_description: Prop<Option<SharedString>>,
    /// What it is for screen readers (default `"button"`: a link, a tab, a
    /// menu item, ...).
    pub role: Prop<Option<AccessibilityRole>>,
    /// The app's state for screen readers, as a view's
    /// `accessibilityState`: a toggle button's `pressed`, a radio's
    /// `checked`. `selected`, `busy` and `hasPopup` are on when either the
    /// prop or this says so; `expanded` given as a prop wins over this.
    #[prop(default)]
    pub accessibility_state: Prop<AccessibilityState>,
    /// How far outside its bounds presses still count, as a view's
    /// `hitSlop`: one number for every side, or the sides named (each left
    /// out 0). A small target (an icon) takes presses a finger lands near
    /// it, with no change to its layout or look.
    #[prop(default)]
    pub hit_slop: Prop<EdgeInsets>,
    /// The content.
    pub children: Prop<Children>,
    // MagicTutor fork: 指针按下时将按钮设为工具栏键盘入口并主动聚焦；退场条件：上游 ButtonProps 原生支持 focus_on_press。
    /// A pointer press makes this item the toolbar's keyboard entry and focuses it.
    #[prop(default)]
    pub focus_on_press: Prop<bool>,
}

// MagicTutor fork: 暴露按下坐标事件 ButtonPressEvent 与激活输入来源事件 ButtonActivationEvent；退场条件：上游 ButtonEvent 原生提供 Activate 与 PressStart。
/// Coordinates of the pointer press that begins a [`Button`] gesture.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ButtonPressEvent {
    /// Horizontal position in the button, in points.
    pub x: f32,
    /// Vertical position in the button, in points.
    pub y: f32,
    /// Horizontal position in the root surface, in points.
    pub page_x: f32,
    /// Vertical position in the root surface, in points.
    pub page_y: f32,
}

/// The input information known when a button activates.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub struct ButtonActivationEvent {
    /// A pointer payload was reported by the backend.
    pub pointer: bool,
}

/// The events of a [`Button`].
#[derive(Debug, Clone, PartialEq, Event)]
pub enum ButtonEvent {
    /// The button activated, with its input metadata.
    Activate(ButtonActivationEvent),
    /// The button was pressed.
    Press,
    /// A press went down on it (for the app's own press feedback).
    PressDown,
    /// The native press-down coordinates, for pointer-driven gestures.
    PressStart(ButtonPressEvent),
    /// The press ended: released, moved away or cancelled.
    PressUp,
}

/// A press target that owns its behavior (presses, the disabled, selected,
/// busy and expanded states, its role for screen readers) and leaves its look to the
/// app: no colors, sizes or label of its own. The app's `class` and `style`
/// style it, its states with `active:`, `hover:`, `focus-visible:` (the
/// keyboard's ring), `selected:` and `disabled:` classes or `activeStyle`,
/// `hoverStyle`, `focusVisibleStyle`, `selectedStyle` and `disabledStyle`,
/// and its children are its content: a string among them
/// (`<Button>Save</Button>`) shows as a text, in the button's color.
/// `hitSlop` widens where presses count past its bounds, as a view's does.
/// In a `Toolbar` (or a `ToggleGroup`), it is one of the toolbar's items:
/// a stop of the keyboard focus only while it is the item Tab enters the
/// toolbar at, disabled with the toolbar too.
#[component]
pub fn Button(props: ButtonProps, cx: Scope<ButtonEvent>) -> impl IntoElement {
    // MagicTutor fork: 接入 bar_item_with_entry（支持 selected/focus_on_press/toolbar_focus_entry）、accessibility_description、Activate/PressStart 事件（禁用无障碍态改用上游原生 accessibility_state，tooltip 改用上游原生 StyledComponent::tooltip）；退场条件：上游 Button 原生提供这些能力。
    let (view, disabled) = bar_item_with_entry(
        view(),
        Some(props.selected),
        props.disabled,
        props.focus_on_press.get_untracked(),
        props.toolbar_focus_entry,
    );
    view
        .disabled(disabled)
        .role(move || props.role.get().unwrap_or(AccessibilityRole::Button))
        .optional_label(props.accessibility_label)
        .optional_hint(props.accessibility_hint)
        .optional_accessibility_description(props.accessibility_description)
        // The app's own state (a toggle button's `pressed`, a radio's
        // `checked`) is kept beside the props': binding the props' alone
        // dropped it whenever one of them changed.
        .accessibility_state(move || {
            let app = props.accessibility_state.get();
            AccessibilityState {
                selected: props.selected.get() || app.selected,
                busy: props.busy.get() || app.busy,
                expanded: props.expanded.get().or(app.expanded),
                has_popup: props.has_popup.get() || app.has_popup,
                ..app
            }
        })
        .selected_style(props.selected_style)
        .hit_slop(props.hit_slop)
        .on_press(move |event: &nsh_core::PressEvent| {
            cx.emit(ButtonEvent::Activate(ButtonActivationEvent {
                pointer: event.clicks > 0,
            }));
            cx.emit(ButtonEvent::Press);
        })
        .on_press_down(move |event: &nsh_core::PressEvent| {
            cx.emit(ButtonEvent::PressDown);
            cx.emit(ButtonEvent::PressStart(ButtonPressEvent {
                x: event.position.x.0,
                y: event.position.y.0,
                page_x: event.page_position.x.0,
                page_y: event.page_position.y.0,
            }));
        })
        .on_press_up(move |_: &()| cx.emit(ButtonEvent::PressUp))
        // A string (`<Button>Apply</Button>`) goes in a text, where it
        // shows; anything else (a `Text`, an icon) as it is.
        .children_each(props.children, |child, _| {
            if child.__is_string() {
                text("").child(child).into_element()
            } else {
                child.into_element()
            }
        })
}
