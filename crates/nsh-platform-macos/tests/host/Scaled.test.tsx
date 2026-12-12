import { expect, open, test } from "nsh/test";
test("native selector presses follow ancestor layer transforms", async () => {
  const app = await open("./Scaled.tsx");
  await app.press("id:scaled-target");
  expect(app.shows("Scaled presses: 1")).toBe(true);
});
