//! End-to-end TSX + Headless verification of P0 canvas & rich-editor primitives:
//! 1. `<RichEditor>` in TSX with `createRichEditor`, `defineExtension` (`atom: true`
//!    `addNodeView` + `updateAttributes`/`deleteNode` + `suggestion` `/`), `bubbleMenu` +
//!    `bubbleMenuAnchor="selectionHead"`, `onSelectionChange`, `onSelectionDragChange`,
//!    `onEscape`, `classes`/`styles` (`RichEditorStyles`), and `contentLayer`.
//! 2. `<View onWheel onPinch style={{ transform }}>` viewport + `<Canvas>` + `PanResponder`
//!    (`pointerType` exposure) + `keymap.bind` (`when`, `passThrough`, unmount cleanup).

use std::time::Duration;

use nsh_core::{
    ApproxTextEngine, EventKind, EventPayload, PinchEvent, PinchPhase, PointerType, Size,
    TouchEvent, TouchPhase, TouchPoint,
    geometry::{Percentage, point, px},
    keymap::Modifiers,
    platform::Os,
};
use nsh_engine::{Bundle, EngineConfig};
use nsh_testing::Headless;

fn start_tsx(source: &str) -> Headless {
    static APPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "nsh-p0-tsx-{}-{}",
        std::process::id(),
        APPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let entry = dir.join("App.tsx");
    std::fs::write(&entry, source).unwrap();
    let ui_sets = vec![nsh_base::registry()];
    let bundle = nsh_bundler::bundle(&nsh_bundler::BundleOptions {
        entry,
        minify: false,
        split: false,
        ui_sets: ui_sets.iter().map(Into::into).collect(),
        ..Default::default()
    })
    .unwrap();
    let bytecode = nsh_js::compile_bytecode_with(
        &bundle.code,
        false,
        &ui_sets.iter().map(Into::into).collect::<Vec<_>>(),
    )
    .unwrap();
    // SAFETY: compiled above in this test run with matching `ui_sets`.
    let app = unsafe { Bundle::bytecode(bytecode) };
    let mut config = EngineConfig::new(app);
    config.viewport = Size::new(px(900.0), px(700.0));
    config.environment.os = Os::MacOs;
    config.ui_sets = ui_sets;
    Headless::start_with_text_engine(config, || ApproxTextEngine).unwrap()
}

const RICH_EDITOR_TSX: &str = r##"
import { mount, signal, Text, View } from "nsh";
import {
  createRichEditor,
  defineExtension,
  replaceSuggestion,
  RichEditor,
  setTextSelection,
  StarterKit,
  suggestion,
  type RichNodeViewProps,
} from "nsh/base";

function CardChipNodeView(props: RichNodeViewProps) {
  return (
    <View
      testID="chip-card"
      onPress={() => props.updateAttributes({ title: "EditedCard" })}
      style={{ flexDirection: "row", padding: 6 }}
    >
      <Text>{`Chip:${String(props.node.attrs.title)}:${String(props.selected)}`}</Text>
      <View testID="chip-delete" onPress={() => props.deleteNode()}>
        <Text>DeleteChip</Text>
      </View>
    </View>
  );
}

const CardChip = defineExtension({
  name: "cardChip",
  node: {
    group: "block",
    atom: true,
    attrs: {
      title: { default: "DraftCard" },
    },
  },
  addNodeView: () => CardChipNodeView,
});

const SlashMenuExtension = defineExtension({
  name: "cardSlash",
  addProseMirrorPlugins: () => [
    suggestion({
      key: "slash",
      char: "/",
    }),
  ],
});

function App() {
  const editor = createRichEditor({
    extensions: [StarterKit, CardChip, SlashMenuExtension],
    content: "Notes ",
  });

  const slashQuery = signal<string | null>(null);
  const slashRange = signal<{ from: number; to: number } | null>(null);
  const selectionSummary = signal("sel:init");
  const dragSummary = signal("drag:idle");
  const escapes = signal(0);

  const syncSuggestion = () => {
    const s = editor.suggestion("slash");
    if (s && s.active) {
      slashQuery.set(s.query);
      slashRange.set(s.range);
    } else {
      slashQuery.set(null);
      slashRange.set(null);
    }
  };
  editor.on("selectionUpdate", syncSuggestion);
  editor.on("update", syncSuggestion);

  const insertChipFromSlash = () => {
    const range = slashRange();
    if (!range) return;
    editor.run(
      replaceSuggestion(
        {
          type: "cardChip",
          attrs: { title: `Slash:${slashQuery() ?? ""}` },
        },
        "slash",
      ),
    );
    syncSuggestion();
  };

  return (
    <View style={{ flex: 1, padding: 16 }}>
      <Text>{`Escapes:${escapes()}`}</Text>
      <Text>{selectionSummary()}</Text>
      <Text>{dragSummary()}</Text>
      {() =>
        slashQuery() !== null ? (
          <View testID="slash-menu" onPress={insertChipFromSlash}>
            <Text>{`Slash:${slashQuery() ?? ""}`}</Text>
          </View>
        ) : null
      }
      <View testID="select-range" onPress={() => editor.run(setTextSelection(1, 5))}>
        <Text>SelectRange</Text>
      </View>
      <RichEditor
        testID="rich"
        editor={editor}
        autoHeight={true}
        editable={true}
        bubbleMenuAnchor="selectionHead"
        bubbleMenuOffset={6}
        bubbleMenu={() => (
          <View testID="bubble-menu">
            <Text>BubbleToolbar</Text>
          </View>
        )}
        contentLayer={
          <View testID="content-layer" pointerEvents="none" style={{ alignSelf: "flex-end" }}>
            <Text>CardOverlay</Text>
          </View>
        }
        classes={{ root: "card-rich-root" }}
        styles={{
          caret: { color: "#112233" },
          selectedNode: { borderColor: "#445566" },
          nodes: { blockquote: { paddingLeft: 12, borderLeftColor: "#334455" } },
          marks: { bold: { fontWeight: "700" } },
        }}
        onSelectionChange={({ selection }) => {
          selectionSummary.set(`sel:${selection.from}-${selection.to}:${selection.empty}`);
          syncSuggestion();
        }}
        onSelectionDragChange={({ drag }) => {
          dragSummary.set(`drag:${drag.dragging}`);
        }}
        onEscape={() => escapes.update((n) => n + 1)}
      />
    </View>
  );
}

mount(App);
"##;

#[test]
fn tsx_rich_editor_extensions_suggestion_nodeview_bubble_menu_styles_and_escape() {
    let mut app = start_tsx(RICH_EDITOR_TSX);
    app.first_render().unwrap();
    assert!(app.screen().shows("CardOverlay"));
    assert!(app.screen().shows("Escapes:0"));

    // Type `/` trigger + query inside RichEditor -> slash suggestion activates.
    app.type_text("id:rich", "/card").unwrap();
    app.wait_until("slash suggestion open", Duration::from_secs(3), |s| {
        s.shows("Slash:card")
    })
    .unwrap();

    // Pressing slash item replaces suggestion range with custom atom NodeView `CardChip`.
    app.press("id:slash-menu").unwrap();
    app.wait_until("atom node view mounted", Duration::from_secs(3), |s| {
        s.shows("Chip:Slash:card:false")
    })
    .unwrap();

    // Clicking NodeView runs `props.updateAttributes(...)`.
    app.press("id:chip-card").unwrap();
    app.wait_until(
        "node view updated attributes",
        Duration::from_secs(3),
        |s| s.shows("Chip:EditedCard:false"),
    )
    .unwrap();

    // Triggering non-empty selection shows bubbleMenu (`bubbleMenuAnchor="selectionHead"`).
    app.press("id:select-range").unwrap();
    app.wait_until("bubble menu shown", Duration::from_secs(3), |s| {
        s.shows("BubbleToolbar") && s.shows("sel:1-5:false")
    })
    .unwrap();

    // Dragging inside the editor fires `onSelectionDragChange`.
    app.drag_and_hold_at(
        "text:Notes",
        point(px(1.0), px(4.0)),
        point(px(20.0), px(0.0)),
    )
    .unwrap();
    app.wait_until("selection drag active", Duration::from_secs(3), |s| {
        s.shows("drag:true")
    })
    .unwrap();
    app.drop_held().unwrap();
    app.wait_until("selection drag ended", Duration::from_secs(3), |s| {
        s.shows("drag:false")
    })
    .unwrap();

    // Pressing Escape when suggestion is closed invokes `onEscape`.
    app.press("text:Notes").unwrap();
    app.press_key("escape").unwrap();
    app.wait_until("escape callback fired", Duration::from_secs(3), |s| {
        s.shows("Escapes:1")
    })
    .unwrap();

    // Clicking delete invokes `props.deleteNode()`.
    app.press("id:chip-delete").unwrap();
    app.wait_until("node view deleted", Duration::from_secs(3), |s| {
        !s.shows("Chip:EditedCard:false")
    })
    .unwrap();
}

const VIEWPORT_KEYMAP_TSX: &str = r##"
import { Canvas, Text, View, keymap, mount, signal } from "nsh";
import { Input } from "nsh/base";

function DynamicShortcutChild(props: { onHit: () => void }) {
  keymap.bind("mod+j", props.onHit, { when: "always" });
  return (
    <View testID="dynamic-child">
      <Text>ChildMounted</Text>
    </View>
  );
}

function App() {
  const wheelText = signal("wheel:0,0");
  const pinchText = signal("pinch:1.00");
  const pointerText = signal("ptr:none");
  const modKCount = signal(0);
  const escCount = signal(0);
  const modJCount = signal(0);
  const mountChild = signal(true);
  const scale = signal(1);
  const tx = signal(0);
  const ty = signal(0);

  keymap.bind("mod+k", () => modKCount.update((n) => n + 1), { when: "notEditing" });
  keymap.bind("Escape", () => escCount.update((n) => n + 1), {
    when: "always",
    passThrough: true,
  });

  return (
    <View style={{ flex: 1, padding: 12 }}>
      <Text>{wheelText()}</Text>
      <Text>{pinchText()}</Text>
      <Text>{pointerText()}</Text>
      <Text>{`ModK:${modKCount()}|Esc:${escCount()}|ModJ:${modJCount()}`}</Text>
      <View testID="unmount-child" onPress={() => mountChild.set(false)}>
        <Text>UnmountChild</Text>
      </View>
      <Input testID="note-input" placeholder="edit here" style={{ width: 200, height: 32 }} />
      {() => (mountChild() ? <DynamicShortcutChild onHit={() => modJCount.update((n) => n + 1)} /> : null)}
      <View
        testID="viewport"
        style={{
          width: 400,
          height: 260,
          transform: [{ translateX: tx() }, { translateY: ty() }, { scale: scale() }],
        }}
        onWheel={(e) => {
          tx.update((v) => v - e.delta.x);
          ty.update((v) => v - e.delta.y);
          wheelText.set(`wheel:${e.delta.x},${e.delta.y}:${e.deltaMode}`);
        }}
        onPinch={(e) => {
          const next = scale() * (1 + e.delta);
          scale.set(next);
          pinchText.set(`pinch:${next.toFixed(2)}:${e.phase}`);
        }}
      >
        <View
          testID="ink-surface"
          style={{ width: 400, height: 260 }}
          onStartShouldSetResponder={() => true}
          onResponderGrant={(e) => pointerText.set(`ptr:${e.pointerType}`)}
        >
          <Canvas
            testID="ink-canvas"
            style={{ width: 400, height: 260 }}
            draw={(cx) => {
              cx.strokeStyle = "#112233";
              cx.lineWidth = 2;
              cx.beginPath();
              cx.moveTo(10, 10);
              cx.lineTo(120, 80);
              cx.stroke();
            }}
          />
        </View>
      </View>
    </View>
  );
}

mount(App);
"##;

#[test]
fn tsx_canvas_viewport_wheel_pinch_touch_pointer_type_and_keymap() {
    let mut app = start_tsx(VIEWPORT_KEYMAP_TSX);
    app.first_render().unwrap();
    assert!(app.screen().shows("ChildMounted"));
    assert!(app.screen().shows("ModK:0|Esc:0|ModJ:0"));

    // Wheel reaches `<View onWheel={(e: WheelEvent) => ...}>`.
    app.wheel("id:viewport", point(px(-15.0), px(-30.0)))
        .unwrap();
    app.wait_until("wheel received", Duration::from_secs(3), |s| {
        s.shows("wheel:-15,-30:points")
    })
    .unwrap();

    // Pinch reaches `<View onPinch={(e: PinchEvent) => ...}>`.
    let viewport_id = app.screen().id("id:viewport").unwrap();
    app.engine().control().dispatch_event(
        viewport_id,
        EventKind::Pinch,
        EventPayload::Pinch(PinchEvent::new(
            point(px(50.0), px(50.0)),
            point(px(100.0), px(100.0)),
            Percentage(0.25),
            PinchPhase::Move,
            Modifiers::default(),
        )),
    );
    app.wait_until("pinch received", Duration::from_secs(3), |s| {
        s.shows("pinch:1.25:move")
    })
    .unwrap();

    // Pen touch exposes `e.pointerType === "pen"` to JSX responder handlers.
    let ink_id = app.screen().id("id:ink-surface").unwrap();
    app.engine().control().dispatch_event(
        ink_id,
        EventKind::Touch,
        EventPayload::Touch(Box::new(TouchEvent {
            phase: TouchPhase::Start,
            timestamp: 10.0,
            points: vec![TouchPoint {
                id: 1,
                target: ink_id,
                path: vec![ink_id],
                page: point(px(120.0), px(120.0)),
                location: point(px(20.0), px(20.0)),
                changed: true,
                pointer_type: PointerType::Pen,
            }],
            activated: None,
            modifiers: Modifiers::default(),
        })),
    );
    app.wait_until("pen pointerType received", Duration::from_secs(3), |s| {
        s.shows("ptr:pen")
    })
    .unwrap();

    // `keymap.bind`: Mod-k (`when: "notEditing"`), Escape (`when: "always"`), Mod-j (child).
    app.press_key("mod+k").unwrap();
    app.press_key("mod+j").unwrap();
    app.press_key("escape").unwrap();
    app.wait_until("unfocused keymaps fired", Duration::from_secs(3), |s| {
        s.shows("ModK:1|Esc:1|ModJ:1")
    })
    .unwrap();

    // While editing an `<Input>`, `notEditing` suppresses `Mod-k`, while `always` Escape fires.
    app.type_text("id:note-input", "abc").unwrap();
    app.press_key("mod+k").unwrap();
    app.press_key("escape").unwrap();
    app.wait_until("always fired while editing", Duration::from_secs(3), |s| {
        s.shows("ModK:1|Esc:2|ModJ:1")
    })
    .unwrap();

    // Unmounting `DynamicShortcutChild` unbinds `Mod-j` automatically.
    app.press("id:unmount-child").unwrap();
    app.wait_until("child unmounted", Duration::from_secs(3), |s| {
        !s.shows("ChildMounted")
    })
    .unwrap();
    app.press_key("mod+j").unwrap();
    app.wait(Duration::from_millis(50)).unwrap();
    assert!(app.screen().shows("ModK:1|Esc:2|ModJ:1"));
}
