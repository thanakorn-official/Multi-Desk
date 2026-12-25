import type { Overview, Pc } from "./api";
import type { T } from "./i18n";

export type State = "there" | "guest" | "me" | "linked" | "off";

/** What there is to say about a PC, the most telling first. */
export function state(pc: Pc): State {
  if (pc.there) return "there";
  if (pc.guest) return "guest";
  if (pc.me) return "me";
  return pc.linked ? "linked" : "off";
}

export const nameOf = (pc: Pc, t: T) => pc.name || t("unnamed");

/** The one that this PC's mouse acts on. */
export const hasMouse = (pc: Pc, pcs: readonly Pc[]) => (pcs.some((other) => other.there) ? pc.there : pc.me);

export interface Room { left: number; top: number; wide: number; high: number }

/** The places to show: all that are taken, and room for one more on each side. */
export function room(pcs: readonly Pc[]): Room {
  const [xs, ys] = [pcs.map(({ x }) => x), pcs.map(({ y }) => y)];
  const [left, top] = [Math.min(...xs) - 1, Math.min(...ys) - 1];
  return { left, top, wide: Math.max(...xs) - left + 2, high: Math.max(...ys) - top + 2 };
}

/** Where something ends that is moved so many places from where it stands, without leaving the picture. */
export function landing({ x, y }: { x: number; y: number }, by: { x: number; y: number }, { left, top, wide, high }: Room) {
  const within = (at: number, from: number, size: number) => Math.max(from, Math.min(from + size - 1, at));
  return { x: within(x + Math.round(by.x), left, wide), y: within(y + Math.round(by.y), top, high) };
}

/** The first line of the card beside the tray, and the one below it. */
export function summary({ on, hasKey, problem, pcs }: Overview, t: T): { title: string; text: string } {
  if (problem) return { title: t("card.problem"), text: t(problem) };
  if (!hasKey) return { title: t("card.key"), text: t("what") };
  if (!on) return { title: t("card.off"), text: "" };
  const others = pcs.filter((pc) => pc.linked && !pc.me);
  const text = others.length > 0 ? t("card.linked", { count: others.length }) : t("card.nobody");
  const there = pcs.find((pc) => pc.there);
  if (there) return { title: t("card.there", { name: nameOf(there, t) }), text };
  const guest = pcs.find((pc) => pc.guest);
  return { title: guest ? t("card.guest", { name: nameOf(guest, t) }) : t("card.here"), text };
}
