// Subtitle sync by ear: started only from its button in the subtitle menu. It keeps going (and its
// progress stays visible) when the menu closes, so its state lives here, outside the menu.

import { useEffect, useState } from "react";
import { api, type AutoSyncResult } from "../api";
import { listen } from "../tauri";

export interface EarSync {
  session: number;
  running: boolean;
  /** 0..1 */
  progress: number;
  result: AutoSyncResult | null;
  error: string | null;
}

let current: EarSync | null = null;
const listeners = new Set<() => void>();
const set = (next: EarSync | null) => {
  current = next;
  listeners.forEach((l) => l());
};

export function startEarSync(session: number) {
  if (current?.session === session && current.running) return;
  set({ session, running: true, progress: 0, result: null, error: null });
  const stop = listen<{ session: number; progress: number }>("subtitle-sync-progress", (e) => {
    if (current?.session === e.session && current.running) set({ ...current, progress: Math.max(current.progress, e.progress) });
  });
  api.playerSubtitleSyncAudio(session).then(
    (result) => {
      if (current?.session === session) set({ ...current, running: false, progress: 1, result });
    },
    (e) => {
      if (current?.session === session) set({ ...current, running: false, error: String(e) });
    },
  ).finally(stop);
}

export function cancelEarSync(session: number) {
  void api.playerSubtitleSyncCancel(session);
}

/** Forgets the last result (the message under the buttons). */
export function clearEarSync(session: number) {
  if (current?.session === session && !current.running) set(null);
}

export function useEarSync(session: number): EarSync | null {
  const [, render] = useState(0);
  useEffect(() => {
    const listener = () => render((n) => n + 1);
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }, []);
  return current?.session === session ? current : null;
}
