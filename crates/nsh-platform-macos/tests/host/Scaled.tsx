import { mount, signal, Text, View } from "nsh";
function App() {
  const pressed = signal(0);
  return <View style={{ flex: 1 }}>
    <Text>{`Scaled presses: ${pressed()}`}</Text>
    <View style={{ position: "absolute", left: 100, top: 100, width: 200, height: 200,
      scale: 0.5, transformOrigin: "top left" }}>
      <View testID="scaled-target" role="button" onPress={() => pressed.set(pressed() + 1)}
        style={{ position: "absolute", left: 20, top: 180, width: 100, height: 12, backgroundColor: "#336699" }} />
    </View>
  </View>;
}
mount(App);
