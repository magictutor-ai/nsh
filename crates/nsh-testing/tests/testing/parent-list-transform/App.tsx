import { List, Text, View, mount, signal } from "nsh";

const rows = Array.from({ length: 100 }, (_, index) => index);

function App() {
  const camera = signal({ x: 0, y: 0, scale: 1 });
  const window = signal("empty");
  return (
    <View style={{ flex: 1 }}>
      <View style={{ flexDirection: "row", gap: 12 }}>
        <View testID="pan" onPress={() => camera.set({ x: 0, y: -600, scale: 1 })}>
          <Text>Pan</Text>
        </View>
        <View testID="zoom" onPress={() => camera.set({ x: 0, y: -600, scale: 0.5 })}>
          <Text>Zoom</Text>
        </View>
        <View testID="pan-past-edge" onPress={() => camera.set({ x: 260, y: -600, scale: 0.5 })}>
          <Text>Pan past edge</Text>
        </View>
      </View>
      <Text>{`Window ${window()}`}</Text>
      <View style={{ position: "relative", width: 200, height: 120, overflow: "hidden" }}>
        <View style={{
          position: "absolute", top: 0, left: 0, width: 160, transformOrigin: "top left",
          transform: [{ translateX: camera().x }, { translateY: camera().y }, { scale: camera().scale }],
        }}>
          <List
            viewport="parent"
            each={rows}
            estimatedItemSize={20}
            onViewableItemsChange={({ viewableItems }) => {
              const indices = viewableItems.map(({ index }) => index);
              window.set(indices.length ? `${indices[0]}–${indices.at(-1)}` : "empty");
            }}
          >
            {(index) => <Text style={{ height: 20 }}>{`Row ${index()}`}</Text>}
          </List>
        </View>
      </View>
    </View>
  );
}

mount(App);
