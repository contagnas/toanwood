import { useCallback, useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { Catalog } from "./catalog.tsx";
import { createBrowserEngine } from "./browser.ts";
import { connectFromPopup, createNativeEngine, findLocalServer, LocalAudioUnavailable, waitForLocalServer, type PairedConnection } from "./local-server.ts";
import { SLOTS, httpsUrl } from "./tone3000.ts";

import {
  ampKindSchema, errorMessage, type AnalysisState, type AudioConfig, type CaptureSource,
  type ControlHandler, type Engine, type EngineState, type InputDevice, type Levels, type Perform, type Slot, type Task,
} from "./types.ts";

type LocalSetup = "starting" | "ready" | "unavailable" | null;
type CatalogTarget = { slot: Slot; source?: CaptureSource | undefined };
type Route = (patch: Partial<AudioConfig>) => Promise<void>;
interface AudioControls {
  state: EngineState;
  control: ControlHandler;
}

const pitchNames = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"];

function TopBar({ children }: { children?: ReactNode }) {
  return <header className="topbar"><div className="topbar-inner">
    <div className="brand"><span className="brand-mark" aria-hidden="true"><i /><i /><i /></span>ToanWood</div>
    <div className="engine-controls">{children}</div>
  </div></header>;
}

function Stage({ slot, state, engine, control, openCatalog, perform }: AudioControls & {
  slot: Slot; engine: Engine; openCatalog(slot: Slot, source?: CaptureSource): void; perform: Perform;
}) {
  const { label, format } = SLOTS[slot];
  const file = useRef<HTMLInputElement>(null);
  const capture = state.captures?.[slot];
  const source = capture?.source;
  const fallback = ["Empty", state.stock_amp ?? "No amp loaded", "No cabinet loaded", state.stock_room ? "Built-in room" : "No reverb loaded"][slot];
  const disabled = state.busy || !state.standard_chain;
  const target = { preset: state.preset, scene: state.scene, slot };
  const isNam = format === "nam";
  const extension = isNam ? "NAM" : "WAV";
  return <li className="stage" data-slot={slot}>
    <div className="stage-title"><h2>{label}</h2><span>{isNam ? "NAM" : "WAV IR"}</span></div>
    <div className="stage-details">
      <strong data-filename title={capture?.name ?? fallback}>{capture?.name ?? fallback}</strong>
      {slot === 2 && state.amp_kind === "amp_and_cab" && <span className="stage-note">Bypassed by Amp + Cab</span>}
      {source && <button className="capture-source" disabled={disabled} onClick={() => openCatalog(slot, source)}>
        {httpsUrl(source.image) && <img src={httpsUrl(source.image)} alt="" referrerPolicy="no-referrer" />}
        <span><img className="source-logo" src="./tone3000-logo.png" alt="TONE3000" /><span data-attribution>{source.title} · @{source.creator}</span></span>
      </button>}
      {slot === 1 && capture && <label>Capture type
        <select value={state.amp_kind ?? "unknown"} disabled={disabled}
          onChange={event => {
            const kind = ampKindSchema.parse(event.target.value);
            void control({ ...target, action: "amp_kind", kind });
          }}>
          <option value="unknown" disabled={state.kind === "native"}>Automatic</option>
          <option value="head">Amp head</option><option value="amp_and_cab">Amp + cab</option>
        </select>
      </label>}
      {slot === 3 && capture && <RigMix disabled={disabled} value={state.reverb_mix ?? .22}
        change={mix => control({ ...target, action: "reverb_mix", mix })} />}
    </div>
    <div className="stage-actions">
      <input type="file" id={["pedal-file", "amp-file", "cab-file", "room-file"][slot]} ref={file} accept={isNam ? ".nam" : ".wav"} hidden onChange={event => {
        const selected = event.target.files?.[0];
        event.target.value = "";
        if (selected) void perform(() => engine.importFile(slot, selected));
      }} />
      <button type="button" disabled={disabled} onClick={() => file.current?.click()} aria-label={`Load ${label.toLowerCase()} ${extension}`}>Load {extension}</button>
      {capture && <button type="button" disabled={disabled} onClick={() => control({ ...target, action: "clear" })} aria-label={`Clear ${label.toLowerCase()}`}>Clear</button>}
      <button type="button" disabled={disabled} onClick={() => openCatalog(slot)} aria-label={`Browse TONE3000 for ${label.toLowerCase()}`}>TONE3000</button>
    </div>
  </li>;
}

function RigMix({ value, change, disabled }: { value: number; change(mix: number): Promise<void>; disabled: boolean }) {
  const [draft, setDraft] = useState(Math.round(value * 100));
  useEffect(() => { setDraft(Math.round(value * 100)); }, [value]);
  function submit() {
    if (draft !== Math.round(value * 100)) void change(draft / 100);
  }
  return <label>Mix
    <input type="range" min="0" max="100" disabled={disabled} value={draft}
      onChange={event => setDraft(Number(event.target.value))} onPointerUp={submit} onKeyUp={submit} onBlur={submit} />
    <output>{draft}%</output>
  </label>;
}

function RigPicker({ state, control }: AudioControls) {
  const [rename, setRename] = useState<string | null>(null);
  const current = state.rigs?.[state.preset];
  const browser = state.kind === "browser";
  return <div className="rig-controls">
    <label className="rig-picker">{browser ? "Starter rig" : "Rig"}
      <select id="preset" value={state.preset ?? ""} disabled={state.busy} onChange={event => control({ action: "rig", preset: +event.target.value, scene: 0 })}>
        {state.rigs?.map((rig, i) => <option value={i} key={i}>{rig.name}</option>)}
      </select>
    </label>
    {current && current.scenes.length > 1 && <label className="rig-picker">Scene
      <select value={state.scene} disabled={state.busy} onChange={event => control({ action: "rig", preset: state.preset, scene: +event.target.value })}>
        {current.scenes.map((scene, i) => <option value={i} key={i}>{scene}</option>)}
      </select>
    </label>}
    {!browser && current && <>
      <button type="button" disabled={state.busy} onClick={() => control({ action: "copy", preset: state.preset })}>New rig</button>
      <button type="button" disabled={state.busy} onClick={() => setRename(current.name)}>Rename</button>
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

function GainControls({ state, control }: AudioControls) {
  const [levels, setLevels] = useState({ input_db: state.input_db ?? 0, output_db: state.output_db ?? -12, muted: state.muted ?? false });
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const [applyingLevels, setApplyingLevels] = useState(false);
  const revision = useRef(0);
  const latest = useRef(levels);
  useEffect(() => {
    if (!applyingLevels) {
      const next = { input_db: state.input_db ?? 0, output_db: state.output_db ?? -12, muted: state.muted ?? false };
      latest.current = next;
      setLevels(next);
    }
  }, [state.input_db, state.output_db, state.muted, applyingLevels]);
  useEffect(() => () => clearTimeout(timer.current), []);
  function change(patch: Partial<Levels>) {
    latest.current = { ...latest.current, ...patch };
    setLevels(latest.current);
    clearTimeout(timer.current);
    setApplyingLevels(true);
    const request = ++revision.current;
    const action = { ...latest.current, action: "levels" as const };
    const apply = () => {
      void control(action).finally(() => {
        if (request === revision.current) setApplyingLevels(false);
      });
    };
    if (state.kind === "native" && !("muted" in patch)) timer.current = setTimeout(apply, 75);
    else apply();
  }
  return <>
    <div className="level-label"><label htmlFor="input-trim">Input trim</label><output>{levels.input_db} dB</output></div>
    <input id="input-trim" type="range" min="-36" max="24" value={levels.input_db} onChange={event => change({ input_db: +event.target.value })} />
    <div className="level-label"><label htmlFor="output-level">Output level</label><output>{levels.output_db} dB</output></div>
    <input id="output-level" type="range" min="-60" max="6" value={levels.output_db} onChange={event => change({ output_db: +event.target.value })} />
    <label className="mute"><input type="checkbox" checked={levels.muted} onChange={event => change({ muted: event.target.checked })} />Mute output</label>
    {applyingLevels && <span role="status">Applying levels…</span>}
  </>;
}

function Analysis({ data, control }: { data: AnalysisState | undefined; control: ControlHandler }) {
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

function Diagnostics({ state }: { state: EngineState }) {
  const fmt = (value?: number) => value !== undefined && Number.isFinite(value) ? `${(value * 1000).toFixed(1)} ms` : "Unavailable";
  const browser = state.diagnostics;
  const native = state.meters;
  return <>
    {browser?.warning && <p className="buffer-warning" role="status">{browser.warning}</p>}
    {native && state.config.buffer_frames && Math.max(native.input_buffer, native.output_buffer) > state.config.buffer_frames &&
      <p className="buffer-warning" role="status">Requested {state.config.buffer_frames} frames. The device reports {native.input_buffer} input and {native.output_buffer} output frames.</p>}
    {browser && <>
      <div className="setup-foot">48 kHz · {browser.quantum}-frame browser blocks</div>
      <dl className="latency">
        <div><dt>Capture estimate</dt><dd>{fmt(browser.capture)}</dd></div>
        <div><dt>Browser output estimate</dt><dd>{fmt(browser.playback)}</dd></div>
        <div><dt>Output device estimate</dt><dd>{fmt(browser.device)}</dd></div>
        <div><dt>DSP worker buffer</dt><dd>{fmt(browser.dspFrames / 48000)}</dd></div>
        <div><dt>DSP underruns</dt><dd>{browser.underruns}</dd></div>
      </dl>
    </>}
    {native && <>
      <div className="setup-foot">48 kHz · Native audio</div>
      <dl className="latency">
        <div><dt>DSP load</dt><dd>{native.cpu_percent.toFixed(1)}%</dd></div>
        <div><dt>Device buffers</dt><dd>{native.input_buffer} / {native.output_buffer} frames</dd></div>
        <div><dt>Dropouts</dt><dd>{native.xruns}</dd></div>
      </dl>
    </>}
  </>;
}

function AudioSetup({ state, control }: AudioControls) {
  const config = state.config;
  const native = state.kind === "native";
  const route: Route = patch => control({ action: "route", config: { ...config, ...patch } });
  const defaultId = native ? "default" : "";
  const buffers = native ? [32, 64, 128, 256, 512, 1024, 2048] : [128, 256, 0];
  if (config.buffer_frames > 0 && !buffers.includes(config.buffer_frames)) buffers.push(config.buffer_frames);
  return <aside className="setup" aria-labelledby="setup-title">
    <h2 id="setup-title">Audio setup</h2>
    {native && <label>Audio backend <select value={config.backend ?? "default"} disabled={state.busy} onChange={event =>
      route({ backend: event.target.value, input: defaultId, output: defaultId, channel: 0 })}>
      <option value="default">System default</option>
      {state.backends?.map(backend => <option key={backend}>{backend}</option>)}
    </select></label>}
    <GuitarInputs inputs={state.inputs} config={config} disabled={state.busy} native={native} route={route} />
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
    <GainControls state={state} control={control} />
    <Analysis data={state.analysis} control={control} />
    {(state.status || state.error || state.deviceError) &&
      <p className="hint" id="status" data-error={Boolean(state.error || state.deviceError)} role="status">
        {state.error || state.deviceError || state.status}
      </p>}
    {state.storage_error && <>
      <p className="hint" data-error="true" role="status">{state.storage_error}</p>
      {state.kind === "browser" &&
        <button type="button" disabled={state.busy} onClick={() => control({ action: "retry_storage" })}>Save current settings and rig</button>}
    </>}
    <Diagnostics state={state} />
  </aside>;
}

function EngineView({ engine, connect, connecting, connectionError, localSetup }: {
  engine: Engine; connect(): Promise<void>; connecting: boolean; connectionError: string; localSetup: LocalSetup;
}) {
  const state = useSyncExternalStore(engine.store.subscribe, engine.store.get);
  const [catalog, setCatalog] = useState<CatalogTarget | null>(null);
  const [error, setError] = useState("");
  const perform = useCallback(async (task: Task) => {
    setError("");
    try { await task(); } catch (error) { setError(errorMessage(error)); }
  }, []);
  const control: ControlHandler = action => perform(() => engine.control(action));
  const audioState = state.playing ? "running" : state.busy ? "starting" : "stopped";
  return <>
    <TopBar>
      <span id="audio-state" data-state={audioState}>{state.playing ? "Playing" : state.busy ? "Opening audio" : "Audio idle"}</span>
      <span className="engine-name">{state.kind === "native" ? "Local audio" : "Browser audio"}</span>
      {state.kind === "browser" && <button type="button" disabled={connecting} onClick={connect}>
        {localSetup === "starting" ? "Starting ToanWood Local…" : connecting ? "Connecting…" : localSetup === "ready" ? "Pair local audio" : "Connect local audio"}
      </button>}
    </TopBar>
    <main>
      <section aria-labelledby="rig-title" className="rig">
        <div className="section-head"><h1 id="rig-title">Signal chain</h1><RigPicker state={state} control={control} /></div>
        {(error || connectionError) && <p className="hint notice" data-error="true" role="status">{error || connectionError}</p>}
        {state.kind === "browser" && localSetup && <div className="local-setup">
          {localSetup === "ready"
            ? <><p role="status">ToanWood Local is running. Pair it to use local audio here.</p><a href="http://127.0.0.1:44100/">Open local UI</a></>
            : <div className="catalog-actions">
              <a href="https://toanwood.com/downloads/" target="_blank" rel="noreferrer">Download ToanWood Local</a>
            </div>}
        </div>}
        <div className="endpoint"><span aria-hidden="true" />Guitar input</div>
        {state.rigs?.length > 0 && !state.standard_chain && <p className="hint">This rig has a custom signal chain.</p>}
        <ol className="stages">{SLOTS.map(({ slot, label }) => <Stage slot={slot} key={label} state={state} engine={engine} control={control}
          openCatalog={(slot, source) => setCatalog({ slot, source })} perform={perform} />)}</ol>
        <div className="endpoint"><span aria-hidden="true" />Audio output</div>
      </section>
      <AudioSetup state={state} control={control} />
    </main>
    {catalog && <Catalog {...catalog} engine={engine} onClose={() => setCatalog(null)} />}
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
      }) : browser();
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
