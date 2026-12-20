// Settings → "Controles e buffer": hold-to-speed, content warnings, the buffer ahead/behind and
// the disk cache, and the player's keyboard/mouse shortcuts.

import { Row, Toggle } from "./SettingControls";
import type { PlayerSettings } from "../types";
import { t } from "../i18n";

const AHEAD = [50, 100, 150, 300, 500, 1000, 2000];
const BEHIND = [25, 50, 100, 200, 500];

const SHORTCUTS: [string, string][] = [
  ["Espaço / K / clique", "Reproduzir ou pausar"],
  ["← / → / J / L", "Recuar ou avançar 10 s"],
  ["Shift + ← / →", "Recuar ou avançar 30 s"],
  ["0 – 9", "Ir para 10%–90% do vídeo"],
  ["Home", "Voltar ao início"],
  ["F / F11", "Ecrã inteiro"],
  ["M", "Silenciar"],
  ["N", "Próximo episódio"],
  ["S", "Legendas"],
  ["C", "Capítulos"],
  ["E", "Fontes"],
  ["P", "Picture-in-picture"],
  ["Esc", "Fechar o painel e depois o player"],
];

export function ControlsSettings({ value: p, onChange }: { value: PlayerSettings; onChange(change: (p: PlayerSettings) => PlayerSettings): void }) {
  const patch = (change: Partial<PlayerSettings>) => onChange((x) => ({ ...x, ...change }));
  return (
    <>
      <h3 className="settings-subhead">{t("Controles")}</h3>
      <Row title={t("Segurar para acelerar")} description={t("Segurar o clique no vídeo, o botão +10 s ou a tecla L toca mais rápido enquanto segura.")}>
        <Toggle label={t("Segurar para acelerar")} checked={p.holdToSpeedEnabled} onChange={(v) => patch({ holdToSpeedEnabled: v })} />
      </Row>
      {p.holdToSpeedEnabled && (
        <Row title={t("Velocidade ao segurar")}>
          <select aria-label={t("Velocidade ao segurar")} value={p.holdToSpeedValue} onChange={(e) => patch({ holdToSpeedValue: Number(e.target.value) })}>
            {[1, 1.5, 2, 2.5, 3, 3.5, 4].map((speed) => <option key={speed} value={speed}>{speed}x</option>)}
          </select>
        </Row>
      )}
      <Row title={t("Avisos de conteúdo")} description={t("Ao começar um filme ou episódio, mostra por alguns segundos os avisos do guia para pais do IMDb (violência, linguagem…). Só o código IMDb do título é enviado.")}>
        <Toggle label={t("Avisos de conteúdo")} checked={p.showParentalGuide} onChange={(v) => patch({ showParentalGuide: v })} />
      </Row>

      <h3 className="settings-subhead">{t("Buffer e cache")}</h3>
      <Row title={t("Buffer à frente")} description={t("Quanto do vídeo fica guardado adiante. Mais ajuda em internet instável e usa mais memória.")}>
        <select aria-label={t("Buffer à frente")} value={p.targetBufferSizeMb} onChange={(e) => patch({ targetBufferSizeMb: Number(e.target.value) })}>
          {AHEAD.map((v) => <option key={v} value={v}>{v >= 1000 ? `${v / 1000} GB` : `${v} MB`}{v === 150 ? ` (${t("padrão")})` : ""}</option>)}
        </select>
      </Row>
      <Row title={t("Buffer para voltar")} description={t("Quanto do que já passou fica guardado para voltar sem baixar de novo.")}>
        <select aria-label={t("Buffer para voltar")} value={p.backBufferSizeMb} onChange={(e) => patch({ backBufferSizeMb: Number(e.target.value) })}>
          {BEHIND.map((v) => <option key={v} value={v}>{`${v} MB`}{v === 50 ? ` (${t("padrão")})` : ""}</option>)}
        </select>
      </Row>
      <Row title={t("Cache em disco")} description={t("Guarda o buffer no disco em vez da memória (útil com buffers grandes). Fica na pasta de dados do app.")}>
        <Toggle label={t("Cache em disco")} checked={p.vodCacheEnabled} onChange={(v) => patch({ vodCacheEnabled: v })} />
      </Row>

      <h3 className="settings-subhead">{t("Atalhos do player")}</h3>
      <dl className="shortcut-list">
        {SHORTCUTS.map(([keys, action]) => (
          <div key={keys} className="shortcut"><dt>{t(keys)}</dt><dd>{t(action)}</dd></div>
        ))}
      </dl>
    </>
  );
}
