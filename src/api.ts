import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Language = "th" | "en";
export interface Pc {
  id: string;
  name: string;
  x: number;
  y: number;
  me: boolean;
  linked: boolean;
  /** The pointer cannot get there, because it stands askew. */
  apart: boolean;
  /** The mouse and keyboard of this PC act on it. */
  there: boolean;
  /** Its mouse and keyboard act on this PC. */
  guest: boolean;
}
/** Windows kept the mouse and keyboard from the program in front: on that PC if `there`, or those of that PC here. */
export interface Kept { there: boolean; name: string }
export interface Settings { keepRunning: boolean; autoUpdate: boolean; language: Language }
export type Problem = "disk" | "wrongKey" | "lostKey" | "noKey" | "wrongAddress" | "port" | "start";
export interface Overview {
  on: boolean;
  hasKey: boolean;
  starting: boolean;
  problem: Problem | null;
  pcs: Pc[];
  kept: Kept | null;
  addresses: string[];
  sharesText: boolean;
  settings: Settings;
  startWithWindows: boolean;
  version: string;
  hasCast: boolean;
}
export type SelfUpdate =
  | { step: "idle" | "checking" | "upToDate" }
  | { step: "available" | "ready"; version: string; notes: string }
  | { step: "downloading"; version: string; percent: number }
  | { step: "failed"; reason: "offline" | "signature" | "install" };

export const api = {
  overview: () => invoke<Overview>("overview"),
  setOn: (on: boolean) => invoke<void>("set_on", { on }),
  retry: () => invoke<void>("retry"),
  readKept: () => invoke<void>("read_kept"),
  goToCast: () => invoke<void>("go_to_cast"),
  makeKey: () => invoke<void>("make_key"),
  useKey: (typed: string) => invoke<void>("use_key", { typed }),
  readKey: () => invoke<string>("read_key"),
  movePc: (id: string, x: number, y: number) => invoke<void>("move_pc", { id, x, y }),
  forgetPc: (id: string) => invoke<void>("forget_pc", { id }),
  addAddress: (typed: string) => invoke<void>("add_address", { typed }),
  removeAddress: (address: string) => invoke<void>("remove_address", { address }),
  setSharesText: (on: boolean) => invoke<void>("set_shares_text", { on }),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  setStartWithWindows: (on: boolean) => invoke<void>("set_start_with_windows", { on }),
  selfUpdate: () => invoke<SelfUpdate>("self_update_state"),
  checkUpdate: () => invoke<void>("self_update_check"),
  installUpdate: () => invoke<void>("self_update_install"),
  fitCard: (height: number, first: boolean) => invoke<void>("card_fit", { height, first }),
  closeCard: () => invoke<void>("card_close"),
};
export const onChanged = (run: () => void) => listen("multi-desk://changed", run);
export const onSelfUpdate = (run: (state: SelfUpdate) => void) =>
  listen<SelfUpdate>("noah://self-update", (event) => run(event.payload));
