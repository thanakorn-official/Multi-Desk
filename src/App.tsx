/** One window: the PCs as they stand beside each other, and the key that keeps them together. */
import { About, Actions, Button, Choice, Field, Hint, IconButton, Keys, Mark, Panel, Problem as Wrong, Switch } from "@noah/ui";
import { Settings2, X } from "lucide-react";
import { useCallback, useEffect, useState, type FormEvent } from "react";
import { api, onChanged, onSelfUpdate, type Overview, type Problem, type SelfUpdate, type Settings } from "./api";
import { translator, type T } from "./i18n";
import { KeyBox, NewKey } from "./KeyBox";
import { Picture } from "./Picture";
import { nameOf } from "./words";
import licence from "../LICENSE?raw";

const parts = () => import("../THIRD_PARTY_NOTICES.txt?raw").then((file) => file.default);

type Keep = (work: Promise<void>) => void;

function selfText(self: SelfUpdate, t: T): string {
  if (self.step === "failed") return t(`self.${self.reason}`);
  if (self.step === "downloading") return t("self.downloading", { percent: self.percent });
  if (self.step === "available" || self.step === "ready") return t("update", { version: self.version });
  return t(`self.${self.step}`);
}

/** PCs on other networks, which have to be called by their name. */
function Addresses({ addresses, t, keep }: { addresses: string[]; t: T; keep: Keep }) {
  const [typed, setTyped] = useState("");
  const submit = (event: FormEvent) => { event.preventDefault(); keep(api.addAddress(typed).then(() => setTyped(""))); };
  return (
    <section aria-labelledby="addresses">
      <h2 id="addresses">{t("addresses")}</h2>
      {addresses.length > 0 && (
        <ul className="addresses">
          {addresses.map((address) => <li key={address}>{address}<IconButton kind="quiet" icon={X} name={t("remove", { address })} onClick={() => keep(api.removeAddress(address))} /></li>)}
        </ul>
      )}
      <form className="add" onSubmit={submit}>
        <Field label={t("address")} value={typed} maxLength={253} placeholder="100.64.0.9" onChange={(event) => setTyped(event.target.value)} />
        <Button type="submit" disabled={!typed.trim()}>{t("add")}</Button>
      </form>
    </section>
  );
}

function Options({ overview, self, t, keep, close }: { overview: Overview; self: SelfUpdate; t: T; keep: Keep; close: () => void }) {
  const { settings } = overview;
  const change = (part: Partial<Settings>) => keep(api.saveSettings({ ...settings, ...part }));
  return (
    <Panel title={t("settings")} close={{ name: t("closeSettings"), run: close }}>
      <Switch label={t("startWithWindows")} on={overview.startWithWindows} onChange={(on) => keep(api.setStartWithWindows(on))} />
      <Switch label={t("keepRunning")} on={settings.keepRunning} onChange={(keepRunning) => change({ keepRunning })} />
      <Switch label={t("sharesText")} on={overview.sharesText} onChange={(on) => keep(api.setSharesText(on))} />
      <Switch label={t("autoUpdate")} on={settings.autoUpdate} onChange={(autoUpdate) => change({ autoUpdate })} />
      <Choice label={t("language")} value={settings.language} options={[["th", "ไทย"], ["en", "English"]]} onPick={(language) => change({ language })} />
      <div className="version">
        <Hint role="status">{t("version", { version: overview.version })} {selfText(self, t)}</Hint>
        <Button disabled={self.step === "checking" || self.step === "downloading"} onClick={() => void api.checkUpdate()}>{t("check")}</Button>
      </div>
      <About of="multidesk" name="Multi-Desk" language={settings.language} licence={licence} parts={parts} />
    </Panel>
  );
}

function Shared({ overview, t, keep }: { overview: Overview; t: T; keep: Keep }) {
  const { pcs, starting, problem } = overview;
  const apart = pcs.find((pc) => pc.apart);
  return (
    <>
      {starting && !problem && <Hint role="status">{t("starting")}</Hint>}
      {pcs.length > 0 && (
        <section aria-label={t("drag")}>
          <Picture pcs={pcs} t={t} onMove={(pc, x, y) => keep(api.movePc(pc.id, x, y))} onForget={(pc) => keep(api.forgetPc(pc.id))} />
          {pcs.length > 1 ? <Hint>{t("drag")}</Hint> : <div className="nobody"><h2>{t("nobody")}</h2><Hint>{t("nobodyHint")}</Hint></div>}
          {apart && <Hint role="status">{t("apart", { name: nameOf(apart, t) })}</Hint>}
          {pcs.length > 1 && <p className="how">{t("how")} <Keys keys={["Ctrl", "Alt", "Esc"]} /></p>}
        </section>
      )}
      <KeyBox t={t} keep={keep} />
      <Addresses addresses={overview.addresses} t={t} keep={keep} />
      <Hint>{t("limits")}</Hint>
    </>
  );
}

export function App() {
  const [overview, setOverview] = useState<Overview | null>(null);
  const [self, setSelf] = useState<SelfUpdate>({ step: "idle" });
  const [problem, setProblem] = useState<Problem | null>(null);
  const [options, setOptions] = useState(false);
  const load = useCallback(() => { void api.overview().then(setOverview); }, []);
  const keep = useCallback((work: Promise<void>) => {
    void work.then(() => setProblem(null), (error: Problem) => setProblem(error)).finally(load);
  }, [load]);

  useEffect(() => {
    load();
    void api.selfUpdate().then(setSelf);
    const stops = [onChanged(load), onSelfUpdate(setSelf)];
    const down = (event: KeyboardEvent) => { if (event.key === "Escape") setOptions(false); };
    window.addEventListener("focus", load);
    window.addEventListener("keydown", down);
    return () => {
      window.removeEventListener("focus", load);
      window.removeEventListener("keydown", down);
      for (const stop of stops) void stop.then((off) => off());
    };
  }, [load]);
  const language = overview?.settings.language ?? "th";
  useEffect(() => { document.documentElement.lang = language; }, [language]);

  if (!overview) return null;
  const t = translator(language);
  return (
    <>
      <div className="top">
        <Mark of="multidesk" size={40} />
        <h1>Multi-Desk</h1>
        {(self.step === "available" || self.step === "ready") && <Actions><Button kind="primary" onClick={() => void api.installUpdate()}>{t("update", { version: self.version })}</Button></Actions>}
        <IconButton icon={Settings2} name={t("settings")} aria-pressed={options} onClick={() => setOptions(!options)} />
      </div>
      <main>
        {problem && <Wrong close={{ name: t("dismiss"), run: () => setProblem(null) }}>{t(problem)}</Wrong>}
        {overview.kept && <Wrong close={{ name: t("dismiss"), run: () => keep(api.readKept()) }}>{t(overview.kept.there ? "keptThere" : "keptHere", { name: overview.kept.name || t("unnamed") })}</Wrong>}
        {options ? <Options overview={overview} self={self} t={t} keep={keep} close={() => setOptions(false)} /> : <>
        <div className="moved"><p>{t("moved")}</p><Button kind={overview.kept ? "primary" : "plain"} onClick={() => keep(api.goToCast())}>{t(overview.hasCast ? "openCast" : "getCast")}</Button></div>
        {overview.hasKey && <Switch label={t("share")} on={overview.on} onChange={(on) => keep(api.setOn(on))} />}
        {overview.problem && <div className="stuck"><Wrong>{t(overview.problem)}</Wrong>{overview.hasKey && <Button onClick={() => void api.retry()}>{t("retry")}</Button>}</div>}
        {!overview.hasKey && <><Hint>{t("what")}</Hint><NewKey t={t} keep={keep} first /></>}
        {overview.on && overview.hasKey && <Shared overview={overview} t={t} keep={keep} />}
        </>}
      </main>
    </>
  );
}
