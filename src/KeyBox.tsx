/** The key that decides which PCs belong together: made or typed at first, then shown, copied and changed. */
import { Actions, Ask, Button, Field, Hint } from "@noah/ui";
import { Check, Copy, Eye, EyeOff, KeyRound } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";
import { api } from "./api";
import type { T } from "./i18n";

type Keep = (work: Promise<void>) => void;
const HIDDEN = "•••••-•••••-•••••-•••••";

export function NewKey({ t, keep, first }: { t: T; keep: Keep; first: boolean }) {
  const [typed, setTyped] = useState("");
  const submit = (event: FormEvent) => { event.preventDefault(); keep(api.useKey(typed)); };
  return (
    <div className="new-key">
      <div>
        <h2>{t("first")}</h2>
        <Hint>{t("firstHint")}</Hint>
        <Button kind={first ? "primary" : "plain"} icon={KeyRound} onClick={() => keep(api.makeKey())}>{t("make")}</Button>
      </div>
      <form onSubmit={submit}>
        <h2>{t("next")}</h2>
        <Field label={t("typed")} value={typed} maxLength={40} placeholder="XXXXX-XXXXX-XXXXX-XXXXX" onChange={(event) => setTyped(event.target.value)} />
        <Button type="submit" disabled={!typed.trim()}>{t("use")}</Button>
      </form>
    </div>
  );
}

export function KeyBox({ t, keep }: { t: T; keep: Keep }) {
  const [shown, setShown] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [changing, setChanging] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const wait = setTimeout(() => setCopied(false), 1800);
    return () => clearTimeout(wait);
  }, [copied]);
  const show = () => keep(api.readKey().then(setShown));
  const copy = () => keep(api.readKey().then((key) => navigator.clipboard.writeText(key)).then(() => setCopied(true)));
  return (
    <section className="key" aria-labelledby="key">
      <h2 id="key">{t("key")}</h2>
      <code>{shown ?? HIDDEN}</code>
      <Actions>
        <Button icon={shown ? EyeOff : Eye} onClick={() => (shown ? setShown(null) : show())}>{t(shown ? "hide" : "show")}</Button>
        <Button icon={copied ? Check : Copy} onClick={copy}><span aria-live="polite">{t(copied ? "copied" : "copy")}</span></Button>
        <Button onClick={() => setChanging(!changing)} aria-expanded={changing}>{t("change")}</Button>
      </Actions>
      <Hint>{t("keyHint")}</Hint>
      {changing && (
        <Ask title={t("change")} text={t("changeText")} close={{ name: t("closeQuestion"), run: () => setChanging(false) }}>
          <NewKey t={t} first={false} keep={(work) => keep(work.then(() => { setShown(null); setChanging(false); }))} />
        </Ask>
      )}
    </section>
  );
}
