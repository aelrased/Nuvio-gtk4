// What the app shows right after it opens: "Quem está assistindo?" in full screen, with every
// profile of this computer and the Manage profiles shortcut (ported from the desktop app). The
// tint of the backdrop follows the profile under the pointer.

import { useState, type CSSProperties } from "react";
import type { ProfilesView } from "../types";
import { Avatar } from "./ProfileMenu";
import { useAvatars } from "../account";
import { t } from "../i18n";

const CHOOSER_KEY = "nuvio.profileChooserOnLaunch";

/** "Quem está assistindo?" on every launch (Settings → Perfil e dados can turn it off). */
export function chooserOnLaunch(): boolean {
  try {
    return localStorage.getItem(CHOOSER_KEY) !== "off";
  } catch {
    return true;
  }
}

export function setChooserOnLaunch(on: boolean) {
  try {
    localStorage.setItem(CHOOSER_KEY, on ? "on" : "off");
  } catch {
    /* this session only */
  }
}

export function WhoIsWatching({ view, onPick, onManage }: { view: ProfilesView; onPick(index: number): void; onManage(): void }) {
  const avatars = useAvatars();
  const [hover, setHover] = useState<number | null>(null);
  // The profile's own color: its avatar's background, else its color.
  const colorOf = (index: number | null) => {
    const p = view.profiles.find((x) => x.index === index) ?? view.profiles.find((x) => x.index === view.active) ?? view.profiles[0];
    const image = p?.avatarId ? avatars.find((a) => a.id === p.avatarId) : undefined;
    return image?.bgColor || p?.avatarColorHex || "#3d2a7a";
  };
  return (
    <div className="who-watching" data-testid="who-watching" style={{ "--who-tint": colorOf(hover) } as CSSProperties}>
      <img className="who-logo" src="./nuvio-astra-128.png" alt="Nuvio Astra" draggable={false} />
      <h1>{t("Quem está assistindo?")}</h1>
      <div className="who-profiles">
        {view.profiles.map((p) => (
          <button
            key={p.index}
            className={`who-profile ${p.index === view.active ? "current" : ""}`}
            style={{ "--who-color": colorOf(p.index) } as CSSProperties}
            onClick={() => onPick(p.index)}
            onMouseEnter={() => setHover(p.index)}
            onFocus={() => setHover(p.index)}
            data-profile={p.index}
          >
            <span className="who-ring"><Avatar profile={p} size={124} /></span>
            <span>{p.name}</span>
            {p.pinEnabled && <span className="who-lock" title={t("Com PIN")} aria-label={t("Com PIN")}>🔒</span>}
          </button>
        ))}
      </div>
      <button className="ghost who-manage" onClick={onManage}>{t("Gerenciar perfis")}</button>
    </div>
  );
}
