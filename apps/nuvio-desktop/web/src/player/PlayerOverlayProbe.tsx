// Phase-1 probe for the dedicated Linux controls window (`overlay.rs`). It only proves that the
// second transparent WebView window exists, sits over the app and can talk to Rust. The real
// player chrome (session, subtitles, menus) is wired in the next phase.

import { useEffect } from "react";
import { invoke } from "../tauri";

export function PlayerOverlayProbe() {
  // The dedicated window exists only to be composited by mpv: its page background must be fully
  // transparent (the opaque `body` background is for the main app window).
  useEffect(() => {
    const html = document.documentElement;
    const body = document.body;
    const prev = { html: html.style.background, body: body.style.background };
    html.style.background = "transparent";
    body.style.background = "transparent";
    return () => {
      html.style.background = prev.html;
      body.style.background = prev.body;
    };
  }, []);

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        // Transparent everywhere except the probe card: this is what mpv will compose later.
        background: "transparent",
        display: "grid",
        placeItems: "center",
        font: "600 18px/1.4 system-ui, sans-serif",
        color: "#fff",
      }}
    >
      <div
        style={{
          padding: "18px 24px",
          borderRadius: 14,
          background: "rgba(20, 22, 28, 0.82)",
          border: "1px solid rgba(255,255,255,0.18)",
          boxShadow: "0 12px 40px rgba(0,0,0,0.5)",
          display: "grid",
          gap: 10,
          justifyItems: "center",
        }}
      >
        <div>Player overlay window (probe)</div>
        <div style={{ width: 220, height: 8, borderRadius: 999, background: "linear-gradient(90deg,#3d7bfd,#61d0a0)" }} />
        <button
          type="button"
          onClick={() => void invoke("player_overlay_close").catch(() => {})}
          style={{
            font: "600 13px system-ui, sans-serif",
            color: "#fff",
            background: "#3d7bfd",
            border: 0,
            borderRadius: 8,
            padding: "8px 14px",
            cursor: "pointer",
          }}
        >
          Close probe
        </button>
      </div>
    </div>
  );
}
