//! `Button`: `hitSlop` widens where presses count past its bounds, as a
//! view's does: the platforms get it on the button's pressable view, it
//! follows a binding, and a button without one gets none. The mouse over
//! it reaches the view that placed it, as over any component. `expanded`
//! and `hasPopup` reach screen readers, as a menu trigger's or a
//! disclosure's, and follow signals.

use std::sync::{Arc, Mutex};

use nsh_base::button;
use nsh_core::{EdgeInsets, MountBatch, MountItem, NodeId, Size, platform::Os, prelude::*};
use nsh_engine::EngineConfig;
use nsh_testing::Headless;

/// Every batch's items.
type Seen = Arc<Mutex<Vec<MountItem>>>;

fn start<C: Component<Props = ()>>() -> (Headless, Seen) {
    let mut config = EngineConfig {
        viewport: Size::new(px(390.0), px(844.0)),
        ..EngineConfig::new(nsh_testing::windowed_root::<C>())
    };
    // A desktop: the mouse hovers.
    config.environment.os = Os::MacOs;
    let mut app = Headless::start(config).unwrap();
    let seen = Seen::default();
    let log = seen.clone();
    app.observe(move |_: &str, batch: &MountBatch| {
        log.lock().unwrap().extend(batch.items.iter().cloned());
    });
    app.first_render().unwrap();
    (app, seen)
}

/// The hit slop the platforms last got for view `id` (none: zero).
fn hit_slop(seen: &Seen, id: NodeId) -> EdgeInsets {
    seen.lock()
        .unwrap()
        .iter()
        .filter_map(|item| match item {
            MountItem::ViewProps { id: of, props } if *of == id => Some(props.hit_slop),
            _ => None,
        })
        .next_back()
        .unwrap_or_default()
}

/// A small close button with a slop on every side, a button whose slop the
/// app widens, and a button with none.
#[component]
fn Buttons() -> impl IntoElement {
    let presses = signal(0u32);
    let started = signal(false);
    let wide = signal(false);
    view()
        .child(
            button()
                .test_id("cu-close-button")
                .hit_slop(EdgeInsets::all(px(12.0)))
                .accessibility_label("Close")
                .on_press_start(move |event: &nsh_base::ButtonPressEvent| {
                    assert!(event.x.is_finite() && event.y.is_finite());
                    assert!(event.page_x.is_finite() && event.page_y.is_finite());
                    started.set(true);
                })
                .on_press(move || presses.update(|n| *n += 1))
                .child(text("×")),
        )
        .child(
            button()
                .hit_slop(Prop::bind(move || match wide.get() {
                    true => EdgeInsets {
                        top: px(4.0),
                        left: px(2.0),
                        ..EdgeInsets::default()
                    },
                    false => EdgeInsets::default(),
                }))
                .child(text("Grows")),
        )
        .child(
            button()
                .on_press(move || wide.set(true))
                .child(text("Widen")),
        )
        .child(text(move || format!("presses:{}", presses.get())))
        .child(text(move || format!("started:{}", started.get())))
}

fn target(app: &Headless, selector: &str) -> NodeId {
    app.screen()
        .press_target(selector)
        .unwrap()
        .unwrap_or_else(|| panic!("no pressable {selector}"))
}

// MagicTutor fork: 验证 Button test_id、PressStart 与 Activate 输入来源区分；退场条件：上游 Button 原生提供同类测试。
#[test]
fn generated_button_id_names_the_pressable_root_without_a_wrapper() {
    let (mut app, _) = start::<Buttons>();
    assert_eq!(
        target(&app, "id:cu-close-button"),
        target(&app, "label:Close")
    );
    app.press("id:cu-close-button").unwrap();
    app.wait_for("text:presses:1").unwrap();
    app.wait_for("text:started:true").unwrap();
}

#[component]
fn ActivationSources() -> impl IntoElement {
    let sources = signal(Vec::<bool>::new());
    view()
        .child(
            button()
                .accessibility_label("Activate")
                .on_activate(move |event: &nsh_base::ButtonActivationEvent| {
                    sources.update(|sources| sources.push(event.pointer))
                })
                .child(text("Activate")),
        )
        .child(text(move || format!("sources:{:?}", sources.get())))
}

#[test]
fn activation_distinguishes_pointer_from_keyboard() {
    let mut config = EngineConfig::new(nsh_testing::windowed_root::<ActivationSources>());
    config.environment.os = nsh_core::platform::Os::MacOs;
    config.environment.idiom = nsh_core::platform::Idiom::Desktop;
    let mut app = Headless::start(config).unwrap();
    app.wait_for("label:Activate").unwrap();
    app.press("label:Activate").unwrap();
    app.wait_for("text:sources:[true]").unwrap();
    app.press_key("Tab").unwrap();
    app.press_key("Return").unwrap();
    app.wait_for("text:sources:[true, false]").unwrap();
}

#[test]
fn hit_slop_reaches_the_pressable_view() {
    let (mut app, seen) = start::<Buttons>();
    let close = target(&app, "label:Close");
    assert_eq!(hit_slop(&seen, close), EdgeInsets::all(px(12.0)));
    // The slop changes nothing of what a press does.
    app.press("label:Close").unwrap();
    app.wait_for("text:presses:1").unwrap();
}

#[test]
fn hit_slop_follows_a_binding_and_is_none_by_default() {
    let (mut app, seen) = start::<Buttons>();
    let grows = target(&app, "text:Grows");
    let widen = target(&app, "text:Widen");
    assert_eq!(hit_slop(&seen, grows), EdgeInsets::default());
    app.press("text:Widen").unwrap();
    let expected = EdgeInsets {
        top: px(4.0),
        left: px(2.0),
        ..EdgeInsets::default()
    };
    assert_eq!(hit_slop(&seen, grows), expected);
    // A button without `hitSlop` never gets one.
    assert_eq!(hit_slop(&seen, widen), EdgeInsets::default());
}

/// Two buttons whose mouse the view placing them hears, each with where
/// it is in the button and in the root view; the text logs it in order.
#[component]
fn Hovered() -> impl IntoElement {
    let log = signal(Vec::<String>::new());
    let say = move |s: String| log.update(|l| l.push(s));
    let reporting = move |name: &'static str| {
        button()
            .on_mouse_enter(move |e: &MouseEvent| {
                say(format!(
                    "{name} enter {},{}",
                    e.position.y.0, e.page_position.y.0
                ))
            })
            .on_mouse_move(move |e: &MouseEvent| say(format!("{name} move {}", e.position.y.0)))
            .on_mouse_leave(move |_: &MouseEvent| say(format!("{name} leave")))
            .child(text(name))
    };
    view()
        .child(reporting("A"))
        .child(reporting("B"))
        .child(text(move || log.with(|l| format!("log:{}", l.join(";")))))
}

#[test]
fn the_view_placing_it_hears_the_mouse_come_move_and_leave() {
    let (mut app, _) = start::<Hovered>();
    app.hover("text:A").unwrap();
    app.wait_for("text:log:A enter 8.5,8.5;A move 8.5").unwrap();
    app.hover("text:B").unwrap();
    app.wait_for("text:log:A enter 8.5,8.5;A move 8.5;A leave;B enter 8.5,25.5;B move 8.5")
        .unwrap();
}

/// A menu's trigger whose popup the app shows itself, a disclosure, and a
/// button that opens nothing.
#[component]
fn Openers() -> impl IntoElement {
    let open = signal(false);
    let shown = signal(false);
    view()
        .child(
            button()
                .has_popup(true)
                .expanded(move || Some(open.get()))
                .on_press(move || open.update(|o| *o = !*o))
                .child(text("Actions")),
        )
        .child(
            button()
                .expanded(move || Some(shown.get()))
                .on_press(move || shown.update(|s| *s = !*s))
                .child(text("Details")),
        )
        .child(button().child(text("Plain")))
}

#[test]
fn expanded_and_has_popup_reach_screen_readers_and_follow_signals() {
    let (mut app, _) = start::<Openers>();
    let state = |app: &Headless, name: &str| {
        app.screen()
            .accessibility_state(&format!("role:button[{name}]"))
            .unwrap()
    };
    let trigger = state(&app, "Actions");
    assert_eq!(trigger.expanded, Some(false));
    assert!(trigger.has_popup, "a menu's trigger opens a popup");
    let disclosure = state(&app, "Details");
    assert_eq!(disclosure.expanded, Some(false));
    assert!(
        !disclosure.has_popup,
        "a disclosure shows its content in place"
    );
    // A button that opens nothing says neither.
    let plain = state(&app, "Plain");
    assert_eq!(plain.expanded, None);
    assert!(!plain.has_popup);

    app.press("text:Actions").unwrap();
    assert_eq!(state(&app, "Actions").expanded, Some(true));
    assert!(state(&app, "Actions").has_popup);
    assert_eq!(state(&app, "Details").expanded, Some(false));
    app.press("text:Details").unwrap();
    assert_eq!(state(&app, "Details").expanded, Some(true));
    app.press("text:Actions").unwrap();
    assert_eq!(state(&app, "Actions").expanded, Some(false));
}
