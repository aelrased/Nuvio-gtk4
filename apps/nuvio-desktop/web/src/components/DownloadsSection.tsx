// Settings → Downloads: the folder the files go to (chosen with the system's folder picker) and
// the space left on that disk. The files themselves are listed in Biblioteca → Downloads.

import { useEffect, useState } from "react";
import { api, errorText } from "../api";
import type { DownloadsFolder } from "../types";
import { Row } from "./SettingControls";
import { megabytes } from "./TorrentStart";
import { t } from "../i18n";

export function DownloadsSection() {
  const [folder, setFolder] = useState<DownloadsFolder | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    api.downloadsFolder().then(setFolder, (e) => setError(errorText(e)));
  }, []);

  const choose = async () => {
    setBusy(true);
    setError(null);
    try {
      setFolder(await api.downloadsChooseFolder());
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  const open = async () => {
    try {
      await api.downloadsOpenFolder();
    } catch (e) {
      setError(errorText(e));
    }
  };

  return (
    <div className="settings-group" data-testid="downloads-settings">
      <Row
        title={t("Pasta dos downloads")}
        description={folder?.freeBytes != null ? t("{size} livres neste disco.", { size: megabytes(folder.freeBytes) }) : undefined}
      >
        <span className="account-actions" style={{ marginTop: 0 }}>
          <code className="path" data-testid="downloads-folder">{folder?.folder ?? "…"}</code>
          <button className="ghost" disabled={busy} onClick={() => void choose()} data-testid="downloads-choose">
            {busy ? t("Escolhendo…") : t("Escolher pasta")}
          </button>
          <button className="ghost" onClick={() => void open()} data-testid="downloads-open">{t("Abrir pasta")}</button>
        </span>
      </Row>
      <p className="muted small pad-top">
        {t("Para baixar, clique com o botão direito numa fonte ou use o botão de baixar no player. Os downloads ficam em Biblioteca → Downloads.")}
      </p>
      {error && <div className="row-error" role="alert">{error}</div>}
    </div>
  );
}
