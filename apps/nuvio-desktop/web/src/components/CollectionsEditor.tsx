// Settings → Coleções (the original's collection editor): create, rename, reorder and remove
// collections and their folders, and pick the addon catalogs (and genre) each folder shows. Saved
// in the profile and sent to the Nuvio account; TMDB/Trakt sources made elsewhere are kept.
//
// Every change is saved by itself (a moment after the last one, and when the page is left), so
// there is no "save" button. One collection is open at a time; its folders show as small covers,
// and only the folder picked is open for editing, so a long collection never becomes a long page.
// The cover format (pôster, paisagem, quadrado) is chosen once per collection, in its header, and
// written to every folder (the account keeps it per folder, as the original does).

import { useEffect, useRef, useState } from "react";
import { api, errorText } from "../api";
import type { CollectionCatalogOption, EditCollection, EditFolder } from "../types";
import { Toggle } from "./SettingControls";
import { t } from "../i18n";

const newId = (prefix: string) => `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`;
const SAVE_DELAY = 700;
const SHAPES: [string, string][] = [["poster", "Pôster"], ["landscape", "Paisagem"], ["square", "Quadrado"]];

/** The collection's cover format: the folders' one, or "" when they differ. */
function shapeOf(c: EditCollection): string {
  const shapes = new Set(c.folders.map((f) => f.tileShape));
  return shapes.size === 1 ? [...shapes][0] : shapes.size === 0 ? "poster" : "";
}

function move<T>(list: T[], index: number, dir: -1 | 1): T[] {
  const next = [...list];
  const target = index + dir;
  if (target < 0 || target >= next.length) return list;
  [next[index], next[target]] = [next[target], next[index]];
  return next;
}

/** The file behind a GitHub/Dropbox page link (same rule as Rust's `collections::image_url`). */
export function directImage(url: string | null | undefined): string | null {
  const value = url?.trim();
  if (!value) return null;
  const gh = /^https?:\/\/(?:www\.)?github\.com\/([^/]+)\/([^/]+)\/(?:blob|raw)\/([^?#]+)/i.exec(value);
  if (gh) return `https://raw.githubusercontent.com/${gh[1]}/${gh[2]}/${gh[3]}`;
  if (/^https:\/\/(?:www\.)?dropbox\.com\//i.test(value)) {
    const [base, query = ""] = value.split("?");
    const kept = query.split("&").filter((p) => p && !p.startsWith("dl=") && !p.startsWith("raw="));
    return [`${base}?raw=1`, ...kept].join("&");
  }
  return value;
}

function FolderTile({ folder, selected, onSelect }: { folder: EditFolder; selected: boolean; onSelect(): void }) {
  const cover = directImage(folder.coverImage);
  const [failed, setFailed] = useState(false);
  useEffect(() => setFailed(false), [cover]);
  const count = folder.sources.length + folder.otherSources;
  return (
    <button className={`ce-tile ${selected ? "selected" : ""}`} onClick={onSelect} aria-pressed={selected} data-testid="ce-folder-tile">
      <span className={`ce-tile-art ${folder.tileShape}`}>
        {cover && !failed ? <img src={cover} alt="" loading="lazy" draggable={false} onError={() => setFailed(true)} /> : <span className="ce-tile-emoji">{folder.coverEmoji || "📁"}</span>}
      </span>
      <span className="ce-tile-name">{folder.title || t("Sem nome")}</span>
      <span className="muted small">{t("{n} catálogo(s)", { n: count })}</span>
    </button>
  );
}

function FolderEditor({ folder, catalogs, onChange, onRemove, onMove }: {
  folder: EditFolder;
  catalogs: CollectionCatalogOption[];
  onChange(f: EditFolder): void;
  onRemove(): void;
  onMove(dir: -1 | 1): void;
}) {
  const [pick, setPick] = useState("");
  const [genre, setGenre] = useState("");
  const chosen = catalogs.find((c) => `${c.addonId}|${c.contentType}|${c.catalogId}` === pick);
  const add = () => {
    if (!chosen) return;
    onChange({
      ...folder,
      sources: [...folder.sources, { addonId: chosen.addonId, contentType: chosen.contentType, catalogId: chosen.catalogId, genre: genre || null, label: `${chosen.label} (${chosen.addonName})${genre ? ` · ${genre}` : ""}` }],
    });
    setPick("");
    setGenre("");
  };
  return (
    <div className="ce-folder" data-testid="ce-folder">
      <div className="ce-folder-head">
        <input className="ce-title" value={folder.title} placeholder={t("Nome da pasta")} aria-label={t("Nome da pasta")} onChange={(e) => onChange({ ...folder, title: e.target.value })} data-testid="ce-folder-title" />
        <button className="icon-btn" aria-label={t("Subir")} title={t("Subir")} onClick={() => onMove(-1)}>←</button>
        <button className="icon-btn" aria-label={t("Descer")} title={t("Descer")} onClick={() => onMove(1)}>→</button>
        <button className="icon-btn danger" aria-label={t("Remover pasta")} title={t("Remover pasta")} onClick={onRemove} data-testid="ce-folder-remove">✕</button>
      </div>
      <div className="ce-folder-fields">
        <label className="ce-emoji-field">
          <span>{t("Emoji")}</span>
          <input value={folder.coverEmoji ?? ""} maxLength={4} onChange={(e) => onChange({ ...folder, coverEmoji: e.target.value || null })} />
        </label>
        <label className="ce-wide">
          <span>{t("Imagem da capa (endereço)")}</span>
          <input value={folder.coverImage ?? ""} placeholder="https://…" spellCheck={false} onChange={(e) => onChange({ ...folder, coverImage: e.target.value || null })} data-testid="ce-folder-cover" />
        </label>
        <label className="ce-check">
          <input type="checkbox" checked={folder.hideTitle} onChange={(e) => onChange({ ...folder, hideTitle: e.target.checked })} />
          {t("Ocultar nome")}
        </label>
      </div>
      <div className="ce-sources-title">{t("Catálogos")}</div>
      <div className="ce-sources">
        {folder.sources.map((s, i) => (
          <div key={`${s.addonId}-${s.catalogId}-${s.genre}-${i}`} className="ce-source" data-testid="ce-source">
            <span>{s.label}</span>
            <button className="icon-btn" aria-label={t("Subir")} disabled={i === 0} onClick={() => onChange({ ...folder, sources: move(folder.sources, i, -1) })}>↑</button>
            <button className="icon-btn danger" aria-label={t("Remover catálogo")} onClick={() => onChange({ ...folder, sources: folder.sources.filter((_, j) => j !== i) })}>✕</button>
          </div>
        ))}
        {folder.otherSources > 0 && <div className="muted small">{t("+ {n} catálogo(s) do TMDB/Trakt mantidos como estão.", { n: folder.otherSources })}</div>}
        <div className="ce-add-source">
          <select value={pick} onChange={(e) => { setPick(e.target.value); setGenre(""); }} aria-label={t("Catálogo")} data-testid="ce-catalog">
            <option value="">{t("Adicionar catálogo…")}</option>
            {catalogs.map((c) => (
              <option key={`${c.addonId}|${c.contentType}|${c.catalogId}`} value={`${c.addonId}|${c.contentType}|${c.catalogId}`}>{`${c.label} — ${c.addonName}`}</option>
            ))}
          </select>
          {chosen && chosen.genres.length > 0 && (
            <select value={genre} onChange={(e) => setGenre(e.target.value)} aria-label={t("Gênero")}>
              <option value="">{t("Todos os gêneros")}</option>
              {chosen.genres.map((g) => <option key={g} value={g}>{g}</option>)}
            </select>
          )}
          <button className="ghost" disabled={!chosen} onClick={add} data-testid="ce-add-source">{t("Adicionar")}</button>
        </div>
      </div>
    </div>
  );
}

type SaveState = { kind: "idle" | "pending" | "saving" | "saved" } | { kind: "error"; text: string };

export function CollectionsEditor() {
  const [list, setList] = useState<EditCollection[] | null>(null);
  const [catalogs, setCatalogs] = useState<CollectionCatalogOption[]>([]);
  const [open, setOpen] = useState<string | null>(null);
  const [folderOpen, setFolderOpen] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveState, setSaveState] = useState<SaveState>({ kind: "idle" });
  const latest = useRef<EditCollection[] | null>(null);
  const timer = useRef<number | null>(null);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const mounted = useRef(true);

  useEffect(() => {
    api.collectionsEdit().then((v) => {
      setList(v.collections);
      setCatalogs(v.catalogs);
    }, (e) => setLoadError(errorText(e)));
  }, []);

  // Saves run one after another, always with the newest list.
  const flush = () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
    const snapshot = latest.current;
    if (!snapshot) return;
    latest.current = null;
    if (mounted.current) setSaveState({ kind: "saving" });
    queue.current = queue.current.then(async () => {
      try {
        await api.collectionsSave(snapshot);
        if (mounted.current && !latest.current) setSaveState({ kind: "saved" });
      } catch (e) {
        if (mounted.current) setSaveState({ kind: "error", text: errorText(e) });
      }
    });
  };

  // Leaving the page saves what is still waiting.
  useEffect(() => () => {
    mounted.current = false;
    flush();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (!list) return <div className="muted">{loadError ?? t("Carregando coleções…")}</div>;

  const change = (next: EditCollection[]) => {
    setList(next);
    latest.current = next;
    setSaveState({ kind: "pending" });
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(flush, SAVE_DELAY);
  };
  const edit = (id: string, patch: Partial<EditCollection>) => change(list.map((c) => (c.id === id ? { ...c, ...patch } : c)));
  const create = () => {
    const c: EditCollection = { id: newId("astra"), title: t("Nova coleção"), backdrop: null, viewMode: "TABBED_GRID", showAllTab: true, pinToTop: false, folders: [] };
    change([...list, c]);
    setOpen(c.id);
    setFolderOpen(null);
  };
  const toggle = (id: string) => {
    setOpen(open === id ? null : id);
    setFolderOpen(null);
  };

  const status =
    saveState.kind === "error" ? <span className="ce-save error" role="alert">{t("Não foi possível salvar: {error}", { error: saveState.text })}</span>
    : saveState.kind === "pending" || saveState.kind === "saving" ? <span className="ce-save" role="status">{t("Salvando…")}</span>
    : saveState.kind === "saved" ? <span className="ce-save ok" role="status" data-testid="ce-saved">✓ {t("Salvo")}</span>
    : <span className="ce-save muted">{t("As alterações são salvas automaticamente.")}</span>;

  return (
    <div className="settings-group collections-editor" data-testid="collections-editor">
      <div className="ce-intro">
        <p className="muted">{t("Coleções aparecem no Início como uma fileira de pastas. Cada pasta mostra um ou mais catálogos dos seus addons. Com uma conta Nuvio, elas sincronizam com os outros aparelhos.")}</p>
        {status}
      </div>
      {list.length === 0 && <div className="muted">{t("Nenhuma coleção ainda.")}</div>}
      {list.map((c, index) => {
        const isOpen = open === c.id;
        const folder = isOpen ? c.folders.find((f) => f.id === folderOpen) ?? null : null;
        const folderIndex = folder ? c.folders.indexOf(folder) : -1;
        const shape = shapeOf(c);
        return (
          <div key={c.id} className={`ce-collection ${isOpen ? "open" : ""}`} data-testid="ce-collection">
            <div className="ce-collection-head">
              <button className="ce-toggle" onClick={() => toggle(c.id)} aria-expanded={isOpen}>
                <span className="ce-chevron" aria-hidden>{isOpen ? "▾" : "▸"}</span>
                <b>{c.title || t("Sem nome")}</b>
                <span className="muted small">{t("{n} pasta(s)", { n: c.folders.length })}</span>
              </button>
              <label className="ce-shape" title={t("Formato das capas")}>
                <span>{t("Formato das capas")}</span>
                <select
                  value={shape}
                  disabled={c.folders.length === 0}
                  onChange={(e) => e.target.value && edit(c.id, { folders: c.folders.map((f) => ({ ...f, tileShape: e.target.value })) })}
                  aria-label={t("Formato das capas")}
                  data-testid="ce-collection-shape"
                >
                  {shape === "" && <option value="">{t("Misto")}</option>}
                  {SHAPES.map(([value, label]) => <option key={value} value={value}>{t(label)}</option>)}
                </select>
              </label>
              <button className="icon-btn" aria-label={t("Subir")} title={t("Subir")} disabled={index === 0} onClick={() => change(move(list, index, -1))}>↑</button>
              <button className="icon-btn" aria-label={t("Descer")} title={t("Descer")} disabled={index === list.length - 1} onClick={() => change(move(list, index, 1))}>↓</button>
              <button className="icon-btn danger" aria-label={t("Excluir coleção")} title={t("Excluir coleção")} onClick={() => window.confirm(t("Excluir a coleção “{name}”?", { name: c.title })) && change(list.filter((x) => x.id !== c.id))}>✕</button>
            </div>
            {isOpen && (
              <div className="ce-collection-body">
                <div className="ce-settings">
                  <label className="ce-field">
                    <span>{t("Nome")}</span>
                    <input value={c.title} onChange={(e) => edit(c.id, { title: e.target.value })} aria-label={t("Nome da coleção")} data-testid="ce-collection-title" />
                  </label>
                  <label className="ce-field">
                    <span>{t("Exibição da pasta")}</span>
                    <select value={c.viewMode} onChange={(e) => edit(c.id, { viewMode: e.target.value })} title={t("Abas com os catálogos em grade, ou uma fileira por catálogo.")}>
                      <option value="TABBED_GRID">{t("Abas em grade")}</option>
                      <option value="ROWS">{t("Fileiras")}</option>
                    </select>
                  </label>
                  <label className="ce-field ce-span">
                    <span>{t("Imagem de fundo (endereço)")}</span>
                    <input value={c.backdrop ?? ""} placeholder="https://…" spellCheck={false} onChange={(e) => edit(c.id, { backdrop: e.target.value || null })} />
                  </label>
                  <div className="ce-switch" title={t("Junta os catálogos da pasta numa única aba.")}>
                    <span>{t("Aba “Todos”")}</span>
                    <Toggle label={t("Aba “Todos”")} checked={c.showAllTab} onChange={(v) => edit(c.id, { showAllTab: v })} />
                  </div>
                  <div className="ce-switch">
                    <span>{t("Fixar no topo do Início")}</span>
                    <Toggle label={t("Fixar no topo do Início")} checked={c.pinToTop} onChange={(v) => edit(c.id, { pinToTop: v })} />
                  </div>
                </div>

                <h3 className="settings-subhead">{t("Pastas")}</h3>
                <div className="ce-tiles">
                  {c.folders.map((f) => (
                    <FolderTile key={f.id} folder={f} selected={f.id === folderOpen} onSelect={() => setFolderOpen(f.id === folderOpen ? null : f.id)} />
                  ))}
                  <button
                    className="ce-tile ce-tile-add"
                    onClick={() => {
                      const f: EditFolder = { id: newId("folder"), title: t("Nova pasta"), coverImage: null, coverEmoji: "🎬", tileShape: shape || "poster", hideTitle: false, sources: [], otherSources: 0 };
                      edit(c.id, { folders: [...c.folders, f] });
                      setFolderOpen(f.id);
                    }}
                    data-testid="ce-add-folder"
                  >
                    <span className={`ce-tile-art ${shape || "poster"}`}><span className="ce-tile-emoji">＋</span></span>
                    <span className="ce-tile-name">{t("Nova pasta")}</span>
                  </button>
                </div>
                {folder ? (
                  <FolderEditor
                    key={folder.id}
                    folder={folder}
                    catalogs={catalogs}
                    onChange={(nf) => edit(c.id, { folders: c.folders.map((x) => (x.id === folder.id ? nf : x)) })}
                    onRemove={() => {
                      if (!window.confirm(t("Remover a pasta “{name}”?", { name: folder.title }))) return;
                      edit(c.id, { folders: c.folders.filter((x) => x.id !== folder.id) });
                      setFolderOpen(null);
                    }}
                    onMove={(dir) => edit(c.id, { folders: move(c.folders, folderIndex, dir) })}
                  />
                ) : c.folders.length > 0 && <div className="muted small ce-hint">{t("Clique numa pasta para editar.")}</div>}
              </div>
            )}
          </div>
        );
      })}
      <div className="ce-actions">
        <button className="ghost" onClick={create} data-testid="ce-new">{t("+ Nova coleção")}</button>
      </div>
    </div>
  );
}
