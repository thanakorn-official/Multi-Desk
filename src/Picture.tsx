/** The PCs as they stand on the desk. Each is dragged to another place, or moved with the arrow keys. */
import { useRef, useState, type CSSProperties, type KeyboardEvent, type PointerEvent } from "react";
import { X } from "lucide-react";
import type { Pc } from "./api";
import type { T } from "./i18n";
import { hasMouse, landing, nameOf, room, state } from "./words";

const STEPS: Record<string, { x: number; y: number }> = { ArrowLeft: { x: -1, y: 0 }, ArrowRight: { x: 1, y: 0 }, ArrowUp: { x: 0, y: -1 }, ArrowDown: { x: 0, y: 1 } };
interface Drag { id: string; from: { x: number; y: number }; by: { x: number; y: number } }

export function Picture({ pcs, t, onMove, onForget }: { pcs: Pc[]; t: T; onMove: (pc: Pc, x: number, y: number) => void; onForget: (pc: Pc) => void }) {
  const ground = useRef<HTMLDivElement>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  const all = room(pcs);
  const at = ({ x, y }: { x: number; y: number }): CSSProperties => ({ gridColumn: x - all.left + 1, gridRow: y - all.top + 1 });

  /** How many places the pointer went. */
  const places = (by: { x: number; y: number }) => {
    const { clientWidth, clientHeight } = ground.current ?? { clientWidth: 1, clientHeight: 1 };
    return { x: (by.x * all.wide) / clientWidth, y: (by.y * all.high) / clientHeight };
  };
  const go = (pc: Pc, by: { x: number; y: number }) => {
    const to = landing(pc, by, all);
    if (to.x !== pc.x || to.y !== pc.y) onMove(pc, to.x, to.y);
  };
  const down = (event: PointerEvent<HTMLElement>, pc: Pc) => {
    if (event.button !== 0) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    setDrag({ id: pc.id, from: { x: event.clientX, y: event.clientY }, by: { x: 0, y: 0 } });
  };
  const move = (event: PointerEvent) => {
    if (drag) setDrag({ ...drag, by: { x: event.clientX - drag.from.x, y: event.clientY - drag.from.y } });
  };
  const up = (pc: Pc) => {
    if (drag) go(pc, places(drag.by));
    setDrag(null);
  };
  const key = (event: KeyboardEvent, pc: Pc) => {
    const step = STEPS[event.key];
    if (!step) return;
    event.preventDefault();
    go(pc, step);
  };

  const held = drag && pcs.find((pc) => pc.id === drag.id);
  const target = held && landing(held, places(drag.by), all);
  const spots = Array.from({ length: all.wide * all.high }, (_, i) => ({ x: all.left + (i % all.wide), y: all.top + Math.floor(i / all.wide) }));
  return (
    <div className="picture" ref={ground} style={{ "--wide": all.wide, "--high": all.high } as CSSProperties}>
      {spots.map((spot) => <span key={`${spot.x} ${spot.y}`} className="spot" style={at(spot)} data-target={target?.x === spot.x && target.y === spot.y ? "" : undefined} />)}
      {pcs.map((pc) => {
        const name = nameOf(pc, t);
        const says = t(`state.${state(pc)}`);
        const by = drag?.id === pc.id ? drag.by : null;
        return (
          <div key={pc.id} className="pc" style={{ ...at(pc), ...(by && { transform: `translate(${by.x}px, ${by.y}px)` }) }} data-held={by ? "" : undefined} data-linked={pc.linked ? "" : undefined} data-mouse={hasMouse(pc, pcs) ? "" : undefined}>
            <button type="button" aria-label={t("moves", { name, state: says })} onPointerDown={(event) => down(event, pc)} onPointerMove={move} onPointerUp={() => up(pc)} onPointerCancel={() => setDrag(null)} onKeyDown={(event) => key(event, pc)}>
              <strong title={name}>{name}</strong>
              <span>{says}</span>
            </button>
            {!pc.linked && <button type="button" className="forget" aria-label={t("forget", { name })} title={t("forget", { name })} onClick={() => onForget(pc)}><X size={16} aria-hidden="true" /></button>}
          </div>
        );
      })}
    </div>
  );
}
