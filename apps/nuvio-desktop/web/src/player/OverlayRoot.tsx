// Root of the dedicated Linux controls window: it runs the real player UI (`FullPlayer`) with a
// `PlayerProvider` whose session is mirrored from the main window (`player-overlay-session`).
// Rendering it in its own window keeps WebKit painting; the video shows through the window's
// XShape hole (cut mode) or is composited by mpv (alpha mode).

import { useEffect, useState } from "react";
import { api } from "../api";
import { usePlayer } from "./PlayerContext";
import { FullPlayer } from "./FullPlayer";

export function OverlayRoot() {
  const { session } = usePlayer();
  const [technique, setTechnique] = useState<"cut" | "alpha" | null>(null);

  useEffect(() => {
    void api.playerOverlayTechnique().then((value) => {
      const tech = value === "alpha" ? "alpha" : "cut";
      setTechnique(tech);
      // Tell `FullPlayer` whether the page is composited (alpha) or shown with a shaped hole (cut).
      (window as { __NUVIO_ALPHA__?: boolean }).__NUVIO_ALPHA__ = tech === "alpha";
      if (tech === "alpha") document.documentElement.classList.add("composite");
    }, () => setTechnique("cut"));
  }, []);

  useEffect(() => {
    document.documentElement.classList.add("native-video");
    document.body.classList.add("playing");
    return () => {
      document.documentElement.classList.remove("composite", "native-video");
      document.body.classList.remove("playing");
    };
  }, []);

  // Cut mode: the controls window is shaped so the video shows through between the top bar and
  // the control bar. Measure the real chrome (rAF can be throttled here, so use a timer) and keep
  // `player_video_rect` in sync; `FullPlayer` must not send its own rect in this mode.
  useEffect(() => {
    if (technique !== "cut") return;
    (window as { __NUVIO_OVERLAY_CUT__?: boolean }).__NUVIO_OVERLAY_CUT__ = true;
    const apply = () => {
      const top = document.querySelector<HTMLElement>(".full-player-top")?.getBoundingClientRect();
      const controls = document.querySelector<HTMLElement>(".full-player .controls")?.getBoundingClientRect();
      const y = top ? top.bottom : 0;
      const bottom = controls ? controls.top : window.innerHeight;
      const height = Math.max(60, bottom - y);
      void api.playerRect({ x: 0, y, width: window.innerWidth, height }, []);
    };
    apply();
    const id = window.setInterval(apply, 300);
    window.addEventListener("resize", apply);
    return () => {
      window.clearInterval(id);
      window.removeEventListener("resize", apply);
      delete (window as { __NUVIO_OVERLAY_CUT__?: boolean }).__NUVIO_OVERLAY_CUT__;
    };
  }, [technique]);

  if (!session || technique === null) return null;
  return <FullPlayer />;
}
