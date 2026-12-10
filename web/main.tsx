import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { Catalog } from "./catalog.tsx";
import { createBrowserEngine } from "./browser.ts";
import { loadRig, saveMergedRig } from "./storage.ts";
import { connectFromPopup, createNativeEngine, findLocalServer, LocalAudioUnavailable, waitForLocalServer, type PairedConnection } from "./local-server.ts";
import { GraphEditor, type CatalogTarget } from "./graph-editor.tsx";

import {
  errorMessage, type AnalysisState, type AudioConfig,
  type ControlHandler, type Engine, type EngineState, type EngineTelemetry, type InputDevice, type Levels, type RigHistory, type Task, type Tone,
} from "./types.ts";

type LocalSetup = "starting" | "ready" | "unavailable" | null;
type Route = (patch: Partial<AudioConfig>) => Promise<void>;
interface AudioControls {
  state: EngineState;
  control: ControlHandler;
}

const pitchNames = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];
const revisionTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "medium" });

function TopBar({ children }: { children?: ReactNode }) {
  return <header className="topbar"><div className="topbar-inner">
    <div className="brand"><span className="brand-mark" aria-hidden="true"><i /><i /><i /></span>ToanWood</div>
    <div className="engine-controls">{children}</div>
  </div></header>;
}

function RigPicker({ state, control }: AudioControls) {
  const [rename, setRename] = useState<string | null>(null);
  const current = state.rigs?.[state.preset];
  return <div className="rig-controls">
    <label className="rig-picker">Rig
      <select id="preset" value={state.preset ?? ""} disabled={state.busy} onChange={event => control({ action: "rig", preset: +event.target.value, scene: 0 })}>
        {state.rigs?.map((rig, i) => <option value={i} key={i}>{rig.name}</option>)}
      </select>
    </label>
    {current && current.scenes.length > 1 && <label className="rig-picker">Scene
      <select value={state.scene} disabled={state.busy} onChange={event => control({ action: "rig", preset: state.preset, scene: +event.target.value })}>
        {current.scenes.map((scene, i) => <option value={i} key={i}>{scene}</option>)}
      </select>
    </label>}
    {current && <>
      <button type="button" disabled={state.busy} onClick={() => control({ action: "copy", preset: state.preset })}>New rig</button>
      <button type="button" disabled={state.busy} onClick={() => setRename(current.name)}>Rename</button>
      {state.history && <RigRevisions key={`${state.preset}/${state.scene}`} state={state} control={control} history={state.history} />}
      {rename !== null && <form className="rig-rename" onSubmit={event => {
        event.preventDefault();
        void control({ action: "rename", preset: state.preset, name: rename });
        setRename(null);
      }}>
        <input aria-label="Rig name" required value={rename} autoFocus onChange={event => setRename(event.target.value)} />
        <button type="submit">Save</button>
        <button type="button" onClick={() => setRename(null)}>Cancel</button>
      </form>}
    </>}
  </div>;
}

function RigRevisions({ history, state, control }: AudioControls & { history: RigHistory }) {
  const [open, setOpen] = useState(false);
  const [chooseBranch, setChooseBranch] = useState(false);
  const { current, revisions } = history;
  const children = new Map<string | null, (typeof revisions)>();
  const order = new Map<string, number>();
  revisions.forEach((entry, index) => {
    order.set(entry.id, index + 1);
    const siblings = children.get(entry.parent) ?? [];
    siblings.push(entry);
    children.set(entry.parent, siblings);
  });
  const previous = revisions.find(entry => entry.id === current)?.parent;
  const branches = children.get(current) ?? [];
  const checkout = (revision: string) => {
    setChooseBranch(false);
    void control({ action: "checkout", preset: state.preset, scene: state.scene, revision,
      expected_revision: state.kind === "native" ? state.workspace_revision : undefined });
  };
  // Flatten iteratively so a long editing session can still display its history.
  const rows: { entry: (typeof revisions)[number]; depth: number }[] = [];
  const stack = (children.get(null) ?? []).map(entry => ({ entry, depth: 0 })).reverse();
  const visited = new Set<string>();
  while (stack.length) {
    const row = stack.pop();
    if (!row || visited.has(row.entry.id)) continue;
    visited.add(row.entry.id);
    rows.push(row);
    const next = children.get(row.entry.id) ?? [];
    for (const entry of next.toReversed()) stack.push({ entry, depth: row.depth + 1 });
  }
  return <div className="rig-history">
    <button type="button" disabled={state.busy || !previous} onClick={() => { if (previous) checkout(previous); }}>Undo</button>
    <button type="button" disabled={state.busy || branches.length === 0} onClick={() => {
      if (branches.length === 1 && branches[0]) checkout(branches[0].id);
      else { setOpen(true); setChooseBranch(true); }
    }}>Redo</button>
    <button type="button" aria-expanded={open} onClick={() => { setOpen(!open); setChooseBranch(false); }}>History</button>
    {open && <section className="rig-history-panel" aria-label="Rig revision history" onKeyDown={event => {
      if (event.key === "Escape") { setOpen(false); setChooseBranch(false); }
    }}>
      {chooseBranch && <p>Choose a redo branch.</p>}
      <ol>{rows.map(({ entry, depth }) => <li key={entry.id} data-root={depth === 0 ? "" : undefined}
        style={{ marginInlineStart: `${Math.min(depth, 18) * 0.7}rem` }}>
        <button type="button" disabled={state.busy || entry.id === current || (chooseBranch && entry.parent !== current)}
          aria-current={entry.id === current ? "step" : undefined} onClick={() => checkout(entry.id)}>
          {entry.label} <span>· {order.get(entry.id)}</span>
          <time dateTime={new Date(entry.created_at).toISOString()}>{revisionTime.format(entry.created_at)}</time>
        </button>
      </li>)}</ol>
    </section>}
  </div>;
}

function GuitarInputs({ inputs, config, disabled, native, route }: {
  inputs: InputDevice[]; config: AudioConfig; disabled: boolean; native: boolean; route: Route;
}) {
  return <fieldset className="guitar-inputs" disabled={disabled}>
    <legend>Guitar input</legend>
    <div className="input-list">{inputs.map(device => <div className="input-device" key={device.id}>
      <h3>{device.label}</h3>
      <div className="input-channels">{Array.from({ length: device.count }, (_, channel) =>
        <div className="input-channel" key={channel}>
          <label><input type="radio" name="guitar-input" value={channel} data-device-id={device.id}
            checked={config.input === device.id && config.channel === channel}
            aria-label={`${device.label}, channel ${channel + 1}`}
            onChange={() => {
              const change: Partial<AudioConfig> = { input: device.id, channel };
              if (native && device.id !== config.input) {
                change.input_channels = device.counts?.find(count => count >= channel + 1) ?? device.count;
              }
              void route(change);
            }} />Channel {channel + 1}</label>
          <meter min="0" max="1" value={device.levels[channel] ?? 0} aria-label={`${device.label}, channel ${channel + 1} signal`} />
        </div>)}</div>
      {device.unavailable && <span className="input-device-note">Meter unavailable</span>}
    </div>)}</div>
  </fieldset>;
}

function GainControls({ snapshot, native, control, output = false }: {
  snapshot: Levels; native: boolean; control: ControlHandler; output?: boolean;
}) {
  const [levels, setLevels] = useState(snapshot);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [applyingLevels, setApplyingLevels] = useState(false);
  const revision = useRef(0);
  const latest = useRef(levels);
  const unsent = useRef<Partial<Levels>>({});
  useEffect(() => {
    if (!applyingLevels) {
      latest.current = snapshot;
      setLevels(snapshot);
    }
  }, [snapshot, applyingLevels]);
  useEffect(() => () => clearTimeout(timer.current), []);
  function change(patch: Partial<Levels>) {
    latest.current = { ...latest.current, ...patch };
    unsent.current = { ...unsent.current, ...patch };
    setLevels(latest.current);
    clearTimeout(timer.current);
    setApplyingLevels(true);
    const request = ++revision.current;
    const apply = () => {
      const changes = unsent.current;
      unsent.current = {};
      void control({ action: "levels", ...changes }).finally(() => {
        if (request === revision.current) setApplyingLevels(false);
      });
    };
    if (native && !("muted" in patch)) timer.current = setTimeout(apply, 75);
    else apply();
  }
  if (!output) return <>
    <div className="level-label"><label htmlFor="input-trim">Input trim</label><output>{levels.input_db} dB</output></div>
    <input id="input-trim" type="range" min="-36" max="24" value={levels.input_db} onChange={event => change({ input_db: +event.target.value })} />
  </>;
  return <div className="status-volume">
    <label htmlFor="output-level">Volume</label>
    <input id="output-level" type="range" min="-60" max="6" value={levels.output_db} onChange={event => change({ output_db: +event.target.value })} />
    <output htmlFor="output-level">{levels.output_db} dB</output>
    <label className="mute"><input type="checkbox" checked={levels.muted} onChange={event => change({ muted: event.target.checked })} />Mute output</label>
  </div>;
}

function Analysis({ data, control }: { data: AnalysisState | null; control: ControlHandler }) {
  if (!data) return null;
  const pitch = data.pitch;
  return <details className="input-analysis" open={data.enabled || undefined}>
    <summary>Input analysis</summary>
    <label className="mute"><input type="checkbox" checked={data.enabled} onChange={event =>
      control({ action: "analysis", enabled: event.target.checked, reference: data.reference })} />Enable tuner and chord detection</label>
    {data.enabled && <>
      <label>Tuning reference <select value={data.reference} onChange={event =>
        control({ action: "analysis", enabled: true, reference: +event.target.value })}>
        {Array.from({ length: 81 }, (_, i) => <option value={400 + i} key={i}>{400 + i} Hz</option>)}
      </select></label>
      <p>{pitch ? `${pitchNames[(pitch.midi % 12 + 12) % 12]}${Math.floor(pitch.midi / 12) - 1} · ${pitch.hz.toFixed(1)} Hz · ${Math.round(pitch.cents)}¢` : "Play a note to tune."}</p>
      {data.chord && <p>Chord {data.chord}</p>}
    </>}
  </details>;
}

function Diagnostics({ state, telemetry }: { state: EngineState; telemetry: EngineTelemetry }) {
  const fmt = (value?: number) => value !== undefined && Number.isFinite(value) ? `${(value * 1000).toFixed(1)} ms` : "Unavailable";
  const browser = telemetry.kind === "browser" ? telemetry.diagnostics : null;
  const native = telemetry.kind === "native" ? telemetry.meters : null;
  const frames = (state.kind === "native" ? state.active_config : null)?.buffer_frames ?? state.config.buffer_frames;
  return <>
    {browser?.warning && <p className="buffer-warning" role="status">{browser.warning}</p>}
    {native && frames && Math.max(native.input_buffer, native.output_buffer) > frames &&
      <p className="buffer-warning" role="status">Requested {frames} frames. The device reports {native.input_buffer} input and {native.output_buffer} output frames.</p>}
    {browser && <>
      <div className="setup-foot">48 kHz · {browser.quantum}-frame browser blocks</div>
      <dl className="latency">
        <div><dt>Capture estimate</dt><dd>{fmt(browser.capture)}</dd></div>
        <div><dt>Browser output estimate</dt><dd>{fmt(browser.playback)}</dd></div>
        <div><dt>Output device estimate</dt><dd>{fmt(browser.device)}</dd></div>
      </dl>
    </>}
    {native && <>
      <div className="setup-foot">48 kHz · Native audio</div>
      <details className="dsp-details">
        <summary>DSP diagnostics</summary>
        <dl className="latency">
          <div><dt>Device buffers</dt><dd>{native.input_buffer} / {native.output_buffer} frames</dd></div>
          <div><dt>Dropouts</dt><dd>{native.xruns}</dd></div>
          {native.processing_peak_us !== undefined &&
            <div><dt>Peak DSP block</dt><dd>{fmt(native.processing_peak_us / 1_000_000)}</dd></div>}
          {native.input_wait_peak_us !== undefined &&
            <div><dt>Peak input queue wait</dt><dd>{fmt(native.input_wait_peak_us / 1_000_000)}</dd></div>}
          {native.worker_policy && <div><dt>DSP scheduling</dt><dd>
            {native.worker_policy === "round_robin" ? "Real-time" : native.worker_policy === "realtime_denied" ? "Default (real-time denied)" : "Default"}
          </dd></div>}
          {native.callback_peak_us !== undefined &&
            <div><dt>Peak callback</dt><dd>{fmt(native.callback_peak_us / 1_000_000)}</dd></div>}
          {native.capture_queued !== undefined && native.playback_queued !== undefined &&
            <div><dt>Queued frames</dt><dd>{native.capture_queued} input / {native.playback_queued} output</dd></div>}
          {native.capture_drops !== undefined &&
            <div><dt>Capture drops · Output drops · Underruns · Backend xruns</dt>
              <dd>{native.capture_drops} · {native.playback_drops} · {native.underruns} · {native.backend_xruns}</dd></div>}
        </dl>
      </details>
      {Boolean(native.realtime_denied) && <p className="buffer-warning" role="status">The device backend could not obtain real-time audio scheduling.</p>}
    </>}
  </>;
}

function AudioSetup({ state, control, engine, close }: AudioControls & { engine: Engine; close(): void }) {
  const telemetry = useSyncExternalStore<EngineTelemetry>(engine.telemetry.subscribe, engine.telemetry.get);
  const config = state.config;
  const native = state.kind === "native";
  const route: Route = patch => control({ action: "route", config: { ...config, ...patch } });
  const defaultId = native ? "default" : "";
  const buffers = native ? [32, 64, 128, 256, 512, 1024, 2048] : [128, 256, 0];
  if (config.buffer_frames > 0 && !buffers.includes(config.buffer_frames)) buffers.push(config.buffer_frames);
  return <aside className="setup audio-panel" id="audio-settings" aria-labelledby="setup-title">
    <div className="audio-panel-header"><h2 id="setup-title">Audio settings</h2>
      <button type="button" onClick={close} aria-label="Collapse audio settings">×</button></div>
    {native && <label>Audio backend <select value={config.backend ?? "default"} disabled={state.busy} onChange={event =>
      route({ backend: event.target.value, input: defaultId, output: defaultId, channel: 0 })}>
      <option value="default">System default</option>
      {state.backends?.map(backend => <option key={backend}>{backend}</option>)}
    </select></label>}
    <GuitarInputs inputs={telemetry.inputs} config={config} disabled={state.busy} native={native} route={route} />
    {native && <>
      <button type="button" disabled={state.busy} onClick={() => control({ action: state.scan?.running ? "cancel_scan" : "scan" })}>
        {state.scan?.running ? "Cancel input scan" : "Find native inputs"}
      </button>
      {state.scan?.status && <p className="stage-note" role="status">{state.scan.status}</p>}
    </>}
    <label>Output device <select id="output-device" value={config.output} disabled={state.busy || !state.outputSupported}
      onChange={event => route({ output: event.target.value })}>
      <option value={defaultId}>System default</option>
      {state.outputs.map(device => <option key={device.id} value={device.id}>{device.name}</option>)}
      {config.output && config.output !== defaultId && !state.outputs.some(device => device.id === config.output) &&
        <option value={config.output}>Saved output</option>}
    </select></label>
    <label>Buffer request <select id="buffer" value={config.buffer_frames ?? 128} disabled={state.busy}
      onChange={event => route({ buffer_frames: +event.target.value })}>
      {buffers.map(frames => <option value={frames} key={frames}>{frames ? `${frames} frames` : "Browser default"}</option>)}
    </select></label>
    {native && <details className="advanced-audio">
      <summary>Advanced</summary>
      {(["input_channels", "output_channels"] as const).map(name =>
        <label key={name}>{name === "input_channels" ? "Input channels" : "Output channels"}
          <select value={config[name] ?? 2} disabled={state.busy} onChange={event => {
            const count = +event.target.value;
            void route({ [name]: count, ...(name === "input_channels" && { channel: Math.min(config.channel, count - 1) }) });
          }}>{Array.from({ length: 32 }, (_, i) => <option key={i}>{i + 1}</option>)}</select></label>)}
      <label>Extra output latency <select value={config.latency_us ?? 0} disabled={state.busy} onChange={event => route({ latency_us: +event.target.value })}>
        {[...new Set([0, 1000, 2000, 5000, 10000, 20000, 40000, 100000, config.latency_us ?? 0])]
          .sort((a, b) => a - b).map(delay => <option key={delay} value={delay}>{delay / 1000} ms</option>)}
      </select></label>
    </details>}
    <hr />
    {state.levels && <GainControls snapshot={state.levels} native={native} control={control} />}
    {telemetry.kind === "native" && <Analysis data={telemetry.analysis} control={control} />}
    {state.storage_error && <>
      <p className="hint" data-error="true" role="status">{state.storage_error}</p>
      {state.kind === "browser" &&
        <button type="button" disabled={state.busy} onClick={() => control({ action: "retry_storage" })}>Save current settings and rig</button>}
    </>}
    <Diagnostics state={state} telemetry={telemetry} />
  </aside>;
}

function StatusBar({ state, engine, control, children }: AudioControls & { engine: Engine; children?: ReactNode }) {
  const telemetry = useSyncExternalStore<EngineTelemetry>(engine.telemetry.subscribe, engine.telemetry.get);
  const native = telemetry.kind === "native" ? telemetry.meters : null;
  const browser = telemetry.kind === "browser" ? telemetry.diagnostics : null;
  const audioState = state.playing ? "running" : state.busy ? "starting" : "stopped";
  return <footer className="audio-status">
    <div className="status-controls">
      {state.levels && <GainControls snapshot={state.levels} native={state.kind === "native"} control={control} output />}
    </div>
    <div className="status-metrics">
      <div id="audio-state" data-state={audioState}>{state.playing ? "Audio live" : state.busy ? "Opening audio" : "Audio idle"}</div>
      <div>{native ? <>DSP <strong>{native.cpu_percent.toFixed(1)}%</strong></>
        : browser && <>Block <strong>{browser.quantum}</strong> frames</>}</div>
      <div>{native ? <>Buffer <strong>{native.input_buffer}/{native.output_buffer}</strong> frames</>
        : browser && <>Playback <strong>{(browser.playback * 1000).toFixed(1)} ms</strong></>}</div>
      <div>{native ? <>Dropouts <strong>{native.xruns}</strong></>
        : browser?.warning && <span className="status-warning" title={browser.warning}>Buffer above request</span>}</div>
    </div>
    <div className="status-notices">{children}</div>
  </footer>;
}

function EngineView({ engine, connect, connecting, connectionError, localSetup }: {
  engine: Engine; connect(): Promise<void>; connecting: boolean; connectionError: string; localSetup: LocalSetup;
}) {
  const state = useSyncExternalStore<EngineState>(engine.store.subscribe, engine.store.get);
  const [catalog, setCatalog] = useState<CatalogTarget | null>(null);
  const [trending, setTrending] = useState<{ tones: Tone[]; error?: string }>({ tones: [] });
  const [catalogRevision, setCatalogRevision] = useState(0);
  const [audioOpen, setAudioOpen] = useState(() => window.matchMedia("(min-width: 1000px)").matches);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    const request = new AbortController();
    void engine.catalog.trending(request.signal).then(tones => {
      if (!request.signal.aborted) setTrending({ tones });
    }).catch(error => {
      if (!request.signal.aborted) setTrending({ tones: [], error: errorMessage(error) });
    });
    return () => request.abort();
  }, [engine, catalogRevision]);
  function refreshTrending() {
    setTrending({ tones: [] });
    setCatalogRevision(revision => revision + 1);
  }
  const perform = useCallback(async (task: Task) => {
    setError("");
    try { await task(); } catch (error) { setError(errorMessage(error)); }
  }, []);
  const control: ControlHandler = action => perform(async () => {
    switch (action.action) {
      case "analysis": case "scan": case "cancel_scan":
        if (engine.kind === "native") await engine.nativeControl(action);
        break;
      case "retry_storage":
        if (engine.kind === "browser") await engine.retryStorage();
        break;
      case "levels": case "route": case "rig": case "graph": case "copy": case "rename": case "checkout":
        await engine.control(action);
        break;
    }
  });
  const active = state.kind === "native" ? state.active_rig : null;
  const rigChanging = state.kind === "native" && active && (
    active.preset !== state.preset || active.scene !== state.scene ||
    state.rig_revision !== undefined && active.revision !== state.rig_revision
  );
  const problem = error || connectionError || state.error || state.deviceError;
  const progress = rigChanging && (state.busy || state.error)
    ? state.busy ? "Preparing the selected rig…" : "The previous rig is still playing."
    : !state.playing && !state.error ? state.status : null;
  return <>
    <TopBar>
      <RigPicker state={state} control={control} />
      <span className="engine-name" title={state.kind === "native" ? "Rigs and settings are shared by tabs connected to this server." : "Rigs and settings are stored in this browser."}>
        {state.kind === "native" ? "Local audio" : "Browser audio"}
      </span>
      {state.kind === "browser" && <button type="button" disabled={connecting} onClick={connect}>
        {localSetup === "starting" ? "Starting ToanWood Local…" : connecting ? "Connecting…" : localSetup === "ready" ? "Pair local audio" : "Connect local audio"}
      </button>}
      <div className="panel-toggles">
        <button type="button" className="effects-toggle" aria-expanded={paletteOpen} aria-controls="effects-panel"
          onClick={() => { if (!paletteOpen) setAudioOpen(false); setPaletteOpen(!paletteOpen); }}>Effects</button>
        <button type="button" className="audio-toggle" aria-expanded={audioOpen} aria-controls="audio-settings"
          onClick={() => { if (!audioOpen) setPaletteOpen(false); setAudioOpen(!audioOpen); }}>Audio settings</button>
      </div>
    </TopBar>
    <GraphEditor key={`${state.preset}:${state.scene}`} engine={engine} state={state} control={control} perform={perform}
      openCatalog={setCatalog} paletteOpen={paletteOpen} closePalette={() => setPaletteOpen(false)}
      trendingTones={trending.tones} trendingStatus={trending.error && <p className="stage-note" role="status">
        Could not load TONE3000 trending tones.{" "}
        <button type="button" onClick={refreshTrending}>Retry</button>
      </p>}
      settings={audioOpen && <AudioSetup state={state} control={control} engine={engine} close={() => setAudioOpen(false)} />} />
    <StatusBar state={state} engine={engine} control={control}>
      {(problem || progress) && <div className={problem ? "status-warning" : undefined}
        role="status" title={problem || progress || undefined}>{problem || progress}</div>}
      {state.kind === "browser" && localSetup === "ready" && <a href="http://127.0.0.1:44100/">Open local UI</a>}
      {state.kind === "browser" && localSetup === "unavailable" &&
        <a href="https://toanwood.com/downloads/" target="_blank" rel="noreferrer">Download ToanWood Local</a>}
    </StatusBar>
    {catalog && <Catalog {...catalog} engine={engine} onClose={() => setCatalog(null)} onAccountChange={refreshTrending} />}
  </>;
}

function App() {
  const ref = useRef<Engine | null>(null);
  const switching = useRef(false);
  const pairing = useRef(false);
  const alive = useRef(true);
  const [engine, setEngine] = useState<Engine | null>(null);
  const [connectionError, setConnectionError] = useState("");
  const [connecting, setConnecting] = useState(false);
  const [available, setAvailable] = useState(false);
  const [localSetup, setLocalSetup] = useState<LocalSetup>(null);

  const switchTo = useCallback(async (connection: PairedConnection | null): Promise<void> => {
    if (!alive.current || switching.current) return;
    if (connection && ref.current?.store.get().kind === "native") return;
    switching.current = true;
    try {
      await ref.current?.close();
      if (!alive.current) return;
      const browser = () => createBrowserEngine();
      const next: Engine = connection ? createNativeEngine(connection, () => {
        if (alive.current && ref.current === next) {
          setConnectionError("The local audio server disconnected. Using browser audio.");
          void switchTo(null);
        }
      }, { read: loadRig, save: saveMergedRig }) : browser();
      ref.current = next;
      setEngine(next);
      setAvailable(false);
      if (connection) {
        setLocalSetup(null);
        setConnectionError("");
      }
      next.start().catch(async error => {
        if (alive.current && ref.current === next && connection) {
          setConnectionError(errorMessage(error));
          await switchTo(null);
        }
      });
    } finally {
      switching.current = false;
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    async function detect() {
      if (pairing.current || ref.current?.store.get().kind === "native") return;
      const connection = await findLocalServer().catch(() => null);
      if (!pairing.current && alive.current) {
        if (connection?.token) void switchTo({ origin: connection.origin, token: connection.token });
        else if (!ref.current && connection) setAvailable(true);
        else if (!ref.current) {
          setAvailable(false);
          void switchTo(null);
        } else {
          setLocalSetup(previous => connection ? "ready" : previous === "ready" ? null : previous);
        }
      }
    }
    void detect();
    const timer = setInterval(detect, 6000);
    const hide = () => {
      alive.current = false;
      void ref.current?.close();
      ref.current = null;
    };
    const show = (event: PageTransitionEvent) => {
      if (event.persisted) {
        alive.current = true;
        void detect();
      }
    };
    window.addEventListener("pagehide", hide);
    window.addEventListener("pageshow", show);
    return () => {
      clearInterval(timer);
      window.removeEventListener("pagehide", hide);
      window.removeEventListener("pageshow", show);
      hide();
    };
  }, [switchTo]);

  async function connect() {
    if (pairing.current) return;
    const needsLaunch = !available && localSetup !== "ready";
    pairing.current = true;
    setConnecting(true);
    setConnectionError("");
    try {
      let connection;
      if (needsLaunch) {
        setLocalSetup("starting");
        window.location.href = "toanwood://start";
        connection = await waitForLocalServer();
      } else {
        connection = await connectFromPopup();
      }
      if (!alive.current) return;
      if (connection.token) await switchTo({ origin: connection.origin, token: connection.token });
      else setLocalSetup("ready");
    } catch (error) {
      if (!alive.current) return;
      if (error instanceof LocalAudioUnavailable) {
        setAvailable(false);
        setLocalSetup("unavailable");
        if (!ref.current) await switchTo(null);
      }
      setConnectionError(errorMessage(error));
    } finally {
      pairing.current = false;
      setConnecting(false);
    }
  }

  return engine ? <EngineView key={engine.store.get().kind} engine={engine} connect={connect} connecting={connecting}
    connectionError={connectionError} localSetup={localSetup} />
    : <><TopBar /><main className="pair-page">
      {available ? <section className="setup">
        <h1>Local audio available</h1>
        <div className="catalog-actions">
          <button className="primary" disabled={connecting} onClick={connect}>Connect local audio</button>
          <button disabled={connecting} onClick={() => { setLocalSetup("ready"); void switchTo(null); }}>Use browser audio</button>
        </div>
        {connectionError && <p className="hint" data-error="true" role="status">{connectionError}</p>}
      </section> : <p role="status">Opening audio…</p>}
    </main></>;
}

const root = document.getElementById("root");
if (!root) throw new Error("ToanWood root element is missing.");
createRoot(root).render(<App />);
