import { useEffect, useRef, useState } from "react";
import { z } from "zod/mini";
import { captureSlot, httpsUrl, matchesTrendingGear } from "./tone3000.ts";
import {
  errorMessage, parseStored, toneSchema, trendingGears, type Architecture, type CaptureSource, type CatalogService,
  type CaptureDestination, type CatalogUser, type Engine, type Model, type Perform, type Slot, type Tone,
} from "./types.ts";

export function VariantSelect({ engine, source, architecture, slot, target, disabled, perform }: {
  engine: Engine; source: CaptureSource & { modelId: number }; architecture: Architecture;
  slot: Slot; target: CaptureDestination; disabled: boolean; perform: Perform;
}) {
  const service = engine.catalog;
  const [initial] = useState(source.modelId);
  const [loaded, setLoaded] = useState<{ tone: Tone; models: Model[] } | null>(null);
  const [failure, setFailure] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [applying, setApplying] = useState(false);
  const [requested, setRequested] = useState(false);

  useEffect(() => {
    if (!requested) return;
    const request = new AbortController();
    setFailure("");
    async function read(tone: Tone, version: Architecture) {
      const models = new Map<number, Model>();
      let page = 0;
      let more = true;
      while (more && !request.signal.aborted) {
        const response = await service.models(tone, version, ++page, request.signal);
        for (const model of response.data) models.set(model.id, model);
        more = page < (response.total_pages ?? 1);
      }
      return [...models.values()];
    }
    void (async () => {
      try {
        const tone = await service.tone(source.toneId, request.signal);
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
  }, [service, source.toneId, architecture, initial, attempt, requested]);

  const selection = useRef<AbortController | null>(null);
  useEffect(() => () => selection.current?.abort(), []);
  const current = source.modelId;
  const models = loaded?.models ?? [];
  return <>
    <label>Variant
      <select value={current} disabled={disabled || applying || Boolean(loaded && !models.some(model => model.id !== current))}
        onFocus={() => setRequested(true)} onPointerDown={() => setRequested(true)}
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
    {requested && !loaded && !failure && <span className="stage-note" role="status">Loading variants…</span>}
    {failure && <div className="stage-note" role="status">{failure}{" "}
      <button type="button" disabled={disabled} onClick={() => setAttempt(previous => previous + 1)}>Retry variants</button>
    </div>}
  </>;
}

function Picture({ url, className }: { url?: string | null | undefined; className: string }) {
  const src = httpsUrl(url);
  return <span className={className}>{src && <img src={src} alt="" loading="lazy" referrerPolicy="no-referrer" />}</span>;
}

const importedKey = "toanwood.imported-tones";
const importedSchema = z.array(z.object({ tone: toneSchema, modelId: z.number() }));
export type CatalogTone = { tone: Tone; modelId?: number };

function savedTones() {
  try { return parseStored(importedKey, importedSchema) ?? []; }
  catch { return []; }
}

export function useToneLibrary(service: CatalogService) {
  const [imported, setImported] = useState(savedTones);
  const [catalog, setCatalog] = useState<{ user: CatalogUser | null; tones: Tone[]; error?: string }>({ user: null, tones: [] });
  const [attempt, setAttempt] = useState(0);
  const refresh = () => setAttempt(value => value + 1);

  useEffect(() => {
    const request = new AbortController();
    const { signal } = request;
    void (async () => {
      try {
        const user = await service.session(signal);
        if (signal.aborted) return;
        setCatalog(previous => ({ user, tones: user?.username === previous.user?.username ? previous.tones : [] }));
        if (!user) return;
        const results = await Promise.allSettled(trendingGears.map(async gear => {
          const entries = await service.trending(gear, signal);
          const byId = new Map(entries.filter(tone => matchesTrendingGear(tone, gear) && captureSlot(tone) !== undefined)
            .map(tone => [tone.id, tone]));
          return [...byId.values()].slice(0, 10);
        }));
        if (signal.aborted) return;
        const tones = results.flatMap(result => result.status === "fulfilled" ? result.value : []);
        const failure = results.find(result => result.status === "rejected");
        setCatalog({ user, tones, ...(failure ? { error: errorMessage(failure.reason) } : {}) });
      } catch (error) {
        if (!signal.aborted) setCatalog(previous => ({ ...previous, error: errorMessage(error) }));
      }
    })();
    return () => request.abort();
  }, [service, attempt]);

  function remember(tone: Tone, model: Model) {
    const entries = new Map([...imported, ...savedTones()].map(entry => [entry.tone.id, entry]));
    entries.delete(tone.id);
    const next = [{ tone, modelId: model.id }, ...entries.values()];
    setImported(next);
    try { localStorage.setItem(importedKey, JSON.stringify(next)); }
    catch { /* Keep the current list if browser storage is unavailable. */ }
  }

  const saved = new Map<number, CatalogTone>(imported.map(entry => [entry.tone.id, entry]));
  const ranked = new Map<number, CatalogTone>();
  for (const tone of catalog.tones) {
    if (ranked.has(tone.id)) continue;
    ranked.set(tone.id, saved.get(tone.id) ?? { tone });
    saved.delete(tone.id);
  }
  return { ...catalog, entries: [...saved.values(), ...ranked.values()], refresh, remember };
}

export async function findToneModel(service: CatalogService, { tone, modelId }: CatalogTone, signal: AbortSignal) {
  const versions: Architecture[] = tone.format === "nam" ? ["2", "1"] : ["2"];
  for (const version of versions) {
    let page = 1;
    while (true) {
      const result = await service.models(tone, version, page, signal);
      const model = modelId === undefined ? result.data[0] : result.data.find(item => item.id === modelId);
      if (model) return model;
      if (page >= (result.total_pages ?? 1)) break;
      page++;
    }
  }
  throw new Error(modelId === undefined ? "This tone has no compatible models." : "This imported TONE3000 variant is no longer available.");
}

export function CatalogToneRow({ entry, group, busy, add }: {
  entry: CatalogTone; group: string; busy: boolean; add(entry: CatalogTone): void;
}) {
  const { tone } = entry;
  return <li className="nam-tone">
    <button type="button" className="nam-tone-button catalog-tone-button" disabled={busy} aria-label={`Add ${tone.title}`}
      onClick={() => add(entry)}>
      <Picture url={tone.images?.[0]} className="catalog-tone-cover" />
      <span>{tone.title}</span>
      <img className="catalog-tone-logo" src="./tone3000-logo.png" alt="TONE3000" />
    </button>
    <span className="nam-credit catalog-tone-meta">
      <Picture url={tone.user.avatar_url} className="catalog-avatar" />@{tone.user.username} · {group} · {tone.format.toUpperCase()}
    </span>
  </li>;
}

export function CatalogAccount({ user, busy, signout }: { user: CatalogUser; busy: boolean; signout(): void }) {
  return <div className="catalog-account">
    <Picture url={user.avatar_url} className="catalog-avatar" />
    <span>@{user.username}</span>
    <button type="button" aria-label="Sign out of TONE3000" disabled={busy} onClick={signout}>Sign out</button>
  </div>;
}
