import { test } from "node:test";
import assert from "node:assert/strict";
const { roomBeside } = await import(process.env.BIGPICTURE_JS);
const covers = (a, b) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;

test("no call buttons: the whole window under the title bar", () => {
  assert.deepEqual(roomBeside({ width: 1000, height: 700 }, null, 30), { left: 8, top: 38, right: 992, bottom: 692 });
});
test("the buttons of a call are never covered, wherever they are and whatever shape the window has", () => {
  for (const win of [{ width: 1264, height: 1392 }, { width: 1264, height: 808 }, { width: 900, height: 560 }, { width: 2500, height: 700 }]) {
    for (const bar of [{ left: 70, right: 320, top: win.height - 270, bottom: win.height - 55 }, { left: 320, right: win.width, top: 60, bottom: 110 }]) {
      const b = roomBeside(win, bar, 30);
      assert.ok(!covers(b, bar), JSON.stringify([win, bar, b]));
      assert.ok(b.top >= 38 && b.right <= win.width && b.bottom <= win.height && b.right - b.left > 400 && b.bottom - b.top > 250, JSON.stringify(b));
    }
  }
});
