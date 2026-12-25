/** The card beside the tray: where the mouse is, and which PCs are connected. */
import { Card, Switch } from "@noah/ui";
import { Monitor } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api, onChanged, type Overview } from "./api";
import { translator } from "./i18n";
import { hasMouse, nameOf, state, summary } from "./words";

export function TrayCard() {
  const [overview, setOverview] = useState<Overview | null>(null);
  const load = useCallback(() => { void api.overview().then(setOverview); }, []);
  useEffect(() => {
    load();
    const stop = onChanged(load);
    window.addEventListener("focus", load);
    return () => { window.removeEventListener("focus", load); void stop.then((off) => off()); };
  }, [load]);
  if (!overview) return null;
  const { language } = overview.settings;
  document.documentElement.lang = language;
  const t = translator(language);
  const { title, text } = summary(overview, t);
  return (
    <Card of="multidesk" title={title} text={text} onFit={api.fitCard} onClose={api.closeCard}>
      {overview.pcs.length > 1 && (
        <ul className="ui-rows">
          {overview.pcs.map((pc) => (
            <li key={pc.id} data-mouse={hasMouse(pc, overview.pcs) ? "" : undefined}>
              <Monitor size={20} strokeWidth={1.7} aria-hidden="true" />
              <span>{nameOf(pc, t)}<small>{t(`state.${state(pc)}`)}</small></span>
            </li>
          ))}
        </ul>
      )}
      {overview.hasKey && <Switch label={t("share")} on={overview.on} onChange={(on) => void api.setOn(on).finally(load)} />}
    </Card>
  );
}
