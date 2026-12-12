import { expect, open, test } from "nsh/test";

test("a parent list follows a transformed card inside the canvas clip", async () => {
  const app = await open("./App.tsx", { width: 360, height: 600 });
  await app.waitFor("Window 0–5");
  expect(app.texts()).not.toContain("Row 30");

  await app.press("id:pan");
  await app.waitFor("Window 30–35");
  expect(app.texts()).not.toContain("Row 0");

  await app.press("id:zoom");
  await app.waitFor("Window 60–71");

  await app.press("id:pan-past-edge");
  await app.waitFor("Window empty");
  expect(app.texts().some((value) => value.startsWith("Row "))).toBe(false);
});
