import { useEffect, useRef, useState, type ReactNode } from "react";
import { GEAR_LABELS, SLOTS, httpsUrl } from "./tone3000.ts";

import {
  architectureSchema, errorMessage, feedSchema, type Architecture, type CaptureSource, type CatalogUser,
  type Engine, type Feed, type Model, type Perform, type Slot, type Target, type Task, type Tone,
} from "./types.ts";

type ChooseModel = (tone: Tone, model: () => Model | undefined | Promise<Model | undefined>, close: boolean) => void;
interface Variants {
  data: Model[];
  page: number;
  more: boolean;
  pending?: Promise<void> | undefined;
}

const feeds: [Feed, string][] = [["trending", "Trending"], ["latest", "Latest"], ["favorited", "Favorites"], ["created", "Created"], ["downloaded", "Downloaded"]];
const wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));

export function VariantSelect({ engine, source, architecture, slot, target, disabled, perform }: {
  engine: Engine; source: CaptureSource & { modelId: number }; architecture: Architecture;
  slot: Slot; target: Target; disabled: boolean; perform: Perform;
}) {
  const service = engine.catalog;
  const [initial] = useState(source.modelId);
  const [loaded, setLoaded] = useState<{ tone: Tone; models: Model[] } | null>(null);
  const [failure, setFailure] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [applying, setApplying] = useState(false);

  useEffect(() => {
    const request = new AbortController();
    setFailure("");
    async function read(tone: Tone, version: Architecture) {
      const models = new Map<number, Model>();
      let page = 0;
      let more = true;
      while (more && !request.signal.aborted) {
        const response = await service.models(tone, version, ++page);
        for (const model of response.data) models.set(model.id, model);
        more = page < (response.total_pages ?? 1);
      }
      return [...models.values()];
    }
    void (async () => {
      try {
        const tone = await service.tone(source.toneId);
        let models = await read(tone, architecture);
        if (tone.format === "nam" && !models.some(model => model.id === initial)) {
          const alternate = await read(tone, architecture === "2" ? "1" : "2");
          if (alternate.some(model => model.id === initial)) models = alternate;
        }
        if (!request.signal.aborted) setLoaded({ tone, models });
      } catch (error) {
        if (!request.signal.aborted) setFailure(errorMessage(error));
      }
    })();
    return () => request.abort();
  }, [service, source.toneId, architecture, initial, attempt]);

  const selection = useRef<AbortController | null>(null);
  useEffect(() => () => selection.current?.abort(), []);
  const current = source.modelId;
  const models = loaded?.models ?? [];
  return <>
    <label>Variant
      <select value={current} disabled={disabled || applying || !models.some(model => model.id !== current)}
        onChange={event => {
          const next = models.find(model => model.id === Number(event.target.value));
          if (!loaded || !next || next.id === current) return;
          selection.current?.abort();
          const request = new AbortController();
          selection.current = request;
          setApplying(true);
          void perform(async () => {
            try {
              await engine.applyTone(slot, loaded.tone, next, target, request.signal, current);
            } catch (error) {
              if (!request.signal.aborted) throw error;
            }
          }).finally(() => {
            if (!request.signal.aborted) setApplying(false);
          });
        }}>
        {!models.some(model => model.id === current) && <option value={current}>{source.model ?? "Current variant"}</option>}
        {models.map(model => <option key={model.id} value={model.id}>{model.name}</option>)}
      </select>
    </label>
    {!loaded && !failure && <span className="stage-note" role="status">Loading variants…</span>}
    {failure && <div className="stage-note" role="status">{failure}{" "}
      <button type="button" disabled={disabled} onClick={() => setAttempt(previous => previous + 1)}>Retry variants</button>
    </div>}
  </>;
}

function Picture({ url, className }: { url?: string | null | undefined; className: string }) {
  const src = httpsUrl(url);
  return <span className={className}>{src && <img src={src} alt="" loading="lazy" referrerPolicy="no-referrer" />}</span>;
}

function ToneInfo({ tone, children }: { tone: Tone; children: ReactNode }) {
  return <div className="catalog-tone-info">
    {children}
    <span className="catalog-meta">{GEAR_LABELS.get(tone.gear) ?? tone.gear} · {tone.format.toUpperCase()}</span>
    <span className="catalog-creator"><Picture url={tone.user.avatar_url} className="catalog-avatar" />@{tone.user.username}</span>
  </div>;
}

function Choose({ label, busy, action }: { label: string; busy: boolean; action(close: boolean): void }) {
  return <div className="catalog-actions">
    <button type="button" disabled={busy} aria-label={`Demo ${label}`} onClick={() => action(false)}>Demo</button>
    <button type="button" disabled={busy} aria-label={`Select ${label}`} onClick={() => action(true)}>Select</button>
  </div>;
}

function ToneRow({ tone, busy, open, selectModel, variants }: {
  tone: Tone; busy: boolean; open(tone: Tone): void; selectModel: ChooseModel; variants(tone: Tone, next?: boolean): Promise<Variants>;
}) {
  const picker = useRef<HTMLSelectElement>(null);
  const [list, setList] = useState<Model[]>([]);
  const [more, setMore] = useState(false);
  const [selected, setSelected] = useState("");
  async function load(next = false) {
    const result = await variants(tone, next);
    setList(result.data);
    setMore(result.more);
    return result.data;
  }
  useEffect(() => {
    const select = picker.current;
    if (!select) return;
    const observer = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) {
        observer.disconnect();
        load().catch(() => {});
      }
    }, { root: select.closest("dialog"), rootMargin: "80px" });
    observer.observe(select);
    return () => observer.disconnect();
  }, [tone.id, variants]);

  return <li className="catalog-item">
    <Picture url={tone.images?.[0]} className="catalog-cover" />
    <ToneInfo tone={tone}><button type="button" className="catalog-tone-title" disabled={busy} onClick={() => open(tone)}>{tone.title}</button></ToneInfo>
    <div className="catalog-variant-controls">
      <select className="catalog-variant-picker" ref={picker} aria-label={`Variant of ${tone.title}`}
        value={selected || String(list[0]?.id ?? "")} disabled={busy}
        onFocus={() => load().catch(() => {})}
        onChange={event => {
          if (event.target.value === "more") load(true).catch(() => {});
          else setSelected(event.target.value);
        }}>
        {!list.length && <option value="">First variant</option>}
        {list.map(model => <option key={model.id} value={model.id}>{model.name}</option>)}
        {more && <option value="more">Load more variants…</option>}
      </select>
      <Choose busy={busy} label={`the chosen variant of ${tone.title}`} action={close =>
        selectModel(tone, async () => {
          const models = await load();
          return models.find(model => String(model.id) === selected) ?? models[0];
        }, close)} />
    </div>
  </li>;
}

export function Catalog({ engine, slot, source, onClose }: {
  engine: Engine; slot: Slot; source?: CaptureSource | undefined; onClose(): void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const abort = useRef(new AbortController());
  const cached = useRef(new Map<string, Variants>());
  const lastApplied = useRef<number | undefined>(undefined);
  const target = useRef(engine.store.get());
  const service = engine.catalog;
  const [user, setUser] = useState<CatalogUser | null>(null);
  const [feed, setFeed] = useState<Feed>("trending");
  const [architecture, setArchitecture] = useState<Architecture>("2");
  const [view, setView] = useState<
    { kind: "feed"; entries: Tone[]; page: number; more: boolean } |
    { kind: "tone"; tone: Tone; models: Model[]; more: boolean }
  >({ kind: "feed", entries: [], page: 0, more: false });
  const opened = view.kind === "tone" ? view.tone : null;
  const [busy, setBusy] = useState(true);
  const [status, setStatus] = useState("Loading…");

  function variantReader(version: Architecture) {
    return async (tone: Tone, next = false) => {
      const key = `${tone.id}:${version}`;
      const list: Variants = cached.current.get(key) ?? { data: [], page: 0, more: true };
      cached.current.set(key, list);
      if ((!list.page || next) && list.more) {
        list.pending ??= service.models(tone, version, list.page + 1).then(result => {
          list.data = [...list.data, ...result.data];
          list.page++;
          list.more = list.page < (result.total_pages || 1);
        }).finally(() => { list.pending = undefined; });
        await list.pending;
      }
      return list;
    };
  }
  const readVariants = useRef({ version: architecture, read: variantReader(architecture) });
  if (readVariants.current.version !== architecture) readVariants.current = { version: architecture, read: variantReader(architecture) };

  async function loadFeed(name: Feed, reset = true) {
    const current = !reset && view.kind === "feed" ? view : null;
    let number = current?.page ?? 0;
    const data = [...(current?.entries ?? [])];
    let result;
    do {
      result = await service.feed(slot, name, ++number);
      if (abort.current.signal.aborted) return;
      const seen = new Set(data.map(tone => tone.id));
      for (const tone of result.data) {
        if (seen.has(tone.id)) continue;
        seen.add(tone.id);
        data.push(tone);
      }
    } while (!data.length && result.more);
    setView({ kind: "feed", entries: data, page: number, more: result.more });
    setStatus(data.length ? "" : "No matching tones in this list. Search on TONE3000 for more.");
  }

  async function loadTone(tone: Tone, version = architecture, next = false) {
    const result = await variantReader(version)(tone, next);
    if (abort.current.signal.aborted) return;
    setView({ kind: "tone", tone, models: result.data, more: result.more });
    setStatus(result.data.length ? "" : "No matching variants in this tone.");
  }

  async function run(task: Task, message = "Loading…") {
    setBusy(true);
    setStatus(message);
    try { await task(); }
    catch (error) { if (!abort.current.signal.aborted) setStatus(errorMessage(error)); }
    finally { if (!abort.current.signal.aborted) setBusy(false); }
  }

  async function showAccount(toneId: number | null = null) {
    let account = await service.session();
    while (account.busy && !abort.current.signal.aborted) {
      await wait(250);
      account = await service.session();
    }
    if (abort.current.signal.aborted) return;
    setUser(account.user ?? null);
    if (!account.user) return setStatus(account.error ?? "");
    if (toneId) await loadTone(await service.tone(toneId));
    else await loadFeed(feed);
  }

  useEffect(() => {
    dialog.current?.showModal();
    void run(() => showAccount(source?.toneId ?? null));
    return () => abort.current.abort();
  }, []);

  function connect(search: boolean) {
    void run(async () => {
      const selection = search ? { slot, architecture } : undefined;
      const id = await service.authorize(abort.current.signal, selection);
      await showAccount(id);
    }, "Finish in the TONE3000 window.");
  }

  const useModel: ChooseModel = (tone, getModel, close) => {
    void run(async () => {
      const model = await getModel();
      if (!model) throw new Error("This tone has no matching variants.");
      if (lastApplied.current !== model.id && !abort.current.signal.aborted) {
        await engine.applyTone(slot, tone, model, target.current, abort.current.signal);
        lastApplied.current = model.id;
      }
      if (abort.current.signal.aborted) return;
      setStatus(`${model.name} loaded into ${SLOTS[slot].label}.`);
      if (close) onClose();
    });
  }

  return <dialog ref={dialog} className="catalog" aria-labelledby="catalog-title"
    onCancel={event => { event.preventDefault(); onClose(); }}>
    <header className="catalog-head">
      <div><img className="catalog-logo" src="./tone3000-logo.png" alt="TONE3000" />
        <h2 id="catalog-title">{SLOTS[slot].label} · TONE3000</h2></div>
      <button type="button" autoFocus onClick={onClose}>Close</button>
    </header>
    {!user ? <div className="catalog-splash">
      <p>Browse community NAM captures and impulse responses from TONE3000 and load them into your rig.</p>
      <button type="button" className="primary" disabled={busy} onClick={() => connect(false)}>Connect to TONE3000</button>
    </div> : <>
      <div className="catalog-toolbar">
        <div className="catalog-account">
          <span className="catalog-profile"><Picture url={user.avatar_url} className="catalog-avatar" />@{user.username}</span>
          <button type="button" disabled={busy} onClick={() => run(async () => {
            await service.signout();
            setUser(null);
            setView({ kind: "feed", entries: [], page: 0, more: false });
            setStatus("");
            cached.current.clear();
          })}>Sign out</button>
        </div>
        <button type="button" className="primary" disabled={busy} onClick={() => connect(true)}>Search on TONE3000</button>
      </div>
      <div className="catalog-filters">
        {opened ? <button type="button" disabled={busy} onClick={() => run(() => loadFeed(feed))}>Back to tones</button> :
          <label>Feed <select value={feed} disabled={busy} onChange={event => {
            const name = feedSchema.parse(event.target.value);
            setFeed(name); void run(() => loadFeed(name));
          }}>{feeds.map(([name, label]) => <option key={name} value={name}>{label}</option>)}</select></label>}
        {SLOTS[slot].format === "nam" && <label>NAM architecture <select value={architecture} disabled={busy} onChange={event => {
          const version = architectureSchema.parse(event.target.value);
          setArchitecture(version);
          if (opened) void run(() => loadTone(opened, version));
        }}><option value="2">A2</option><option value="1">A1</option></select></label>}
      </div>
      {view.kind === "tone" ? <>
        <div className="catalog-detail">
          <Picture url={view.tone.images?.[0]} className="catalog-cover" />
          <ToneInfo tone={view.tone}><h3>{view.tone.title}</h3>
            {httpsUrl(view.tone.url) && <a href={httpsUrl(view.tone.url)} target="_blank" rel="noreferrer">View on TONE3000</a>}
          </ToneInfo>
        </div>
        {view.tone.description && <p className="catalog-description">{view.tone.description}</p>}
        <ul className="catalog-list">{view.models.map(model =>
          <li key={model.id} className="catalog-variant"><span>{model.name}</span>
            <Choose label={model.name} busy={busy} action={close => useModel(view.tone, () => model, close)} />
          </li>)}</ul>
      </> : <ul className="catalog-list">{view.entries.map(tone =>
        <ToneRow key={`${tone.id}:${architecture}`} tone={tone} busy={busy} variants={readVariants.current.read}
          open={tone => run(() => loadTone(tone))} selectModel={useModel} />)}</ul>}
      {view.more && <button type="button" disabled={busy} onClick={() =>
        run(() => opened ? loadTone(opened, architecture, true) : loadFeed(feed, false))}>Load more</button>}
    </>}
    <p id="catalog-status" role="status">{status}</p>
    <footer><a href="https://www.tone3000.com" target="_blank" rel="noreferrer">Powered by TONE3000</a></footer>
  </dialog>;
}
