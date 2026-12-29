import { expect, test } from "vitest";
import type { Overview, Pc } from "./api";
import { translator } from "./i18n";
import { hasMouse, landing, room, state, summary } from "./words";

const t = translator("en");
const pc = (part: Partial<Pc>): Pc => ({ id: "a", name: "DESK", x: 0, y: 0, me: false, linked: true, apart: false, there: false, guest: false, ...part });
const me = pc({ id: "me", me: true });

test("a PC says where the mouse is before anything else", () => {
  expect(state(pc({ there: true }))).toBe("there");
  expect(state(pc({ guest: true }))).toBe("guest");
  expect(state(me)).toBe("me");
  expect(state(pc({}))).toBe("linked");
  expect(state(pc({ linked: false }))).toBe("off");
});

test("the mouse is on this PC unless it went to another", () => {
  expect([me, pc({})].map((one, _, all) => hasMouse(one, all))).toEqual([true, false]);
  expect([me, pc({ there: true })].map((one, _, all) => hasMouse(one, all))).toEqual([false, true]);
});

test("the picture has room for one more on each side, and nothing leaves it", () => {
  const all = room([me, pc({ x: 1 }), pc({ x: -2, y: 1 })]);
  expect(all).toEqual({ left: -3, top: -1, wide: 6, high: 4 });
  expect(landing({ x: 1, y: 0 }, { x: -1.4, y: 0.6 }, all)).toEqual({ x: 0, y: 1 });
  expect(landing({ x: 1, y: 0 }, { x: 9, y: -9 }, all)).toEqual({ x: 2, y: -1 });
});

test("the card says the one thing that matters now", () => {
  const overview = (part: Partial<Overview>): Overview => ({
    on: true, hasKey: true, starting: false, problem: null, pcs: [me], kept: null, addresses: [], sharesText: true,
    settings: { keepRunning: true, autoUpdate: true, language: "en" }, startWithWindows: false, version: "1", hasCast: false, ...part,
  });
  const title = (part: Partial<Overview>) => summary(overview(part), t).title;
  expect(title({ on: false })).toBe("Switched off");
  expect(title({ hasKey: false })).toBe("No key yet");
  expect(title({ problem: "port", on: true })).toBe("Something is wrong");
  expect(summary(overview({}), t)).toEqual({ title: "The mouse is on this PC", text: "No other PC found yet" });
  expect(summary(overview({ pcs: [me, pc({ there: true })] }), t)).toEqual({ title: "The mouse is on DESK", text: "Connected PCs: 1" });
  expect(title({ pcs: [me, pc({ guest: true, name: "" })] })).toBe("Unnamed PC controls this PC");
});
