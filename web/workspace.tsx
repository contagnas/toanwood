import { useEffect, useRef, useState, type ReactNode } from "react";

type Side = "effects" | "audio";
const defaults = { effects: 224, audio: 328 };
const minimums = { effects: 184, audio: 256 };
const maximums = { effects: 480, audio: 620 };
const canvasMinimum = 320;

function storedWidth(side: Side) {
  try {
    const value = Number(localStorage.getItem(`toanwood.panel.${side}`));
    if (Number.isFinite(value) && value >= minimums[side]) return value;
  } catch { /* Panel sizing works with storage disabled. */ }
  return defaults[side];
}

function Panel({ side, width, min, max, overlay, resize, children }: {
  side: Side; width: number; min: number; max: number; overlay: boolean;
  resize(width: number, save: boolean): void; children: ReactNode;
}) {
  const drag = useRef<{ id: number; x: number; width: number } | null>(null);
  const sign = side === "effects" ? 1 : -1;
  return <div className="workspace-panel" data-side={side} data-overlay={overlay} style={{ width }}>
    {children}
    <div className="panel-divider" role="separator" tabIndex={0} aria-orientation="vertical"
      aria-label={side === "effects" ? "Resize effects panel" : "Resize audio settings panel"}
      aria-controls={side === "effects" ? "effects-panel" : "audio-settings"}
      aria-valuemin={min} aria-valuemax={max} aria-valuenow={width} aria-valuetext={`${width} pixels`}
      onPointerDown={event => {
        if (event.button !== 0 || drag.current) return;
        event.preventDefault();
        event.currentTarget.focus();
        event.currentTarget.setPointerCapture(event.pointerId);
        drag.current = { id: event.pointerId, x: event.clientX, width };
        event.currentTarget.dataset.dragging = "true";
      }}
      onPointerMove={event => {
        const start = drag.current;
        if (start?.id === event.pointerId) resize(start.width + (event.clientX - start.x) * sign, false);
      }}
      onPointerUp={event => {
        const start = drag.current;
        if (start?.id === event.pointerId) resize(start.width + (event.clientX - start.x) * sign, true);
      }}
      onLostPointerCapture={event => {
        if (drag.current?.id === event.pointerId) drag.current = null;
        delete event.currentTarget.dataset.dragging;
      }}
      onKeyDown={event => {
        const step = event.shiftKey ? 48 : 16;
        let next: number;
        switch (event.key) {
          case "ArrowLeft": next = width - step * sign; break;
          case "ArrowRight": next = width + step * sign; break;
          case "Home": next = min; break;
          case "End": next = max; break;
          default: return;
        }
        event.preventDefault();
        resize(next, true);
      }} />
  </div>;
}

export function Workspace({ palette, paletteOpen, audio, children }: {
  palette: ReactNode; paletteOpen: boolean; audio: ReactNode; children: ReactNode;
}) {
  const workspace = useRef<HTMLElement>(null);
  const [room, setRoom] = useState(() => document.documentElement.clientWidth);
  const [sizes, setSizes] = useState(() => ({ effects: storedWidth("effects"), audio: storedWidth("audio") }));
  const effectsOverlay = room <= 650;
  const audioOverlay = room < 1000;
  const audioDocked = Boolean(audio) && !audioOverlay;

  useEffect(() => {
    const area = workspace.current;
    if (!area) return;
    const observer = new ResizeObserver(() => setRoom(area.clientWidth));
    observer.observe(area);
    return () => observer.disconnect();
  }, []);

  const min = {
    effects: Math.max(0, Math.min(minimums.effects, room - 32)),
    audio: Math.max(0, Math.min(minimums.audio, room - 32)),
  };
  const constrained = (side: Side, space: number) => Math.max(min[side], Math.min(maximums[side], space));
  const clamp = (side: Side, value: number, limit: number) => Math.round(Math.min(limit, Math.max(min[side], value)));
  const effectsSpace = effectsOverlay ? room - 32 : room - canvasMinimum - (audioDocked ? min.audio : 0);
  const effectsWidth = clamp("effects", sizes.effects, constrained("effects", effectsSpace));
  const audioMax = constrained("audio", audioOverlay ? room - 32 : room - effectsWidth - canvasMinimum);
  const audioWidth = clamp("audio", sizes.audio, audioMax);
  const effectsMax = constrained("effects", effectsSpace - (audioDocked ? audioWidth - min.audio : 0));

  function resize(side: Side, value: number, save: boolean) {
    const width = clamp(side, value, side === "effects" ? effectsMax : audioMax);
    setSizes(previous => previous[side] === width ? previous : { ...previous, [side]: width });
    if (save) {
      try { localStorage.setItem(`toanwood.panel.${side}`, String(width)); }
      catch { /* Keep the new width for this session. */ }
    }
  }

  return <main className="app-workspace" ref={workspace}>
    {(!effectsOverlay || paletteOpen) && <Panel side="effects" width={effectsWidth} min={min.effects} max={effectsMax}
      overlay={effectsOverlay} resize={(width, save) => resize("effects", width, save)}>{palette}</Panel>}
    {children}
    {audio && <Panel side="audio" width={audioWidth} min={min.audio} max={audioMax} overlay={audioOverlay}
      resize={(width, save) => resize("audio", width, save)}>{audio}</Panel>}
  </main>;
}
