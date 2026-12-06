import { useEffect, useRef, useState } from "react";
import { z } from "zod/mini";
import { SLOTS, httpsUrl } from "./tone3000.ts";
import { errorMessage, slotSchema, type Engine, type Slot } from "./types.ts";

const base = new URL("https://toanwood.com/starter-tones/");
const maxCaptureBytes = 32 * 1024 * 1024;
const catalogSchema = z.object({
  tones: z.array(z.object({
    title: z.string(),
    slot: slotSchema,
    creator: z.string(),
    license: z.string(),
    source: z.optional(z.string()),
    variants: z.array(z.object({
      name: z.string(),
      sha256: z.string().check(z.regex(/^[0-9a-f]{64}$/)),
    })).check(z.minLength(1)),
  })),
});
type StarterTone = z.infer<typeof catalogSchema>["tones"][number];
type CatalogState = { kind: "loading" } | { kind: "ready"; tones: StarterTone[] } | { kind: "error"; message: string };

async function getCatalog(signal: AbortSignal) {
  const response = await fetch(new URL("catalog.json", base), { credentials: "omit", signal });
  if (!response.ok) throw new Error("Starter tones are unavailable right now.");
  const body: unknown = await response.json();
  const catalog = catalogSchema.safeParse(body);
  if (!catalog.success) throw new Error("The starter tone list is invalid.");
  return catalog.data.tones;
}

async function getFile(tone: StarterTone, variant: StarterTone["variants"][number], signal: AbortSignal) {
  const extension = SLOTS[tone.slot].format === "nam" ? "nam" : "wav";
  const response = await fetch(new URL(`files/${variant.sha256}.${extension}`, base), { credentials: "omit", signal });
  if (!response.ok) throw new Error("Could not download this starter tone.");
  if (Number(response.headers.get("content-length")) > maxCaptureBytes) throw new Error("This starter tone is too large.");
  const contents = await response.arrayBuffer();
  if (!contents.byteLength || contents.byteLength > maxCaptureBytes) throw new Error("Invalid starter tone file size.");
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", contents));
  const hash = Array.from(digest, byte => byte.toString(16).padStart(2, "0")).join("");
  if (hash !== variant.sha256) throw new Error("The starter tone download failed its integrity check.");
  return new File([contents], `${variant.name}.${extension}`, { type: "application/octet-stream" });
}

function StarterRow({ tone, busy, choose }: {
  tone: StarterTone; busy: boolean; choose(tone: StarterTone, variant: StarterTone["variants"][number]): void;
}) {
  const [selected, setSelected] = useState(0);
  const source = httpsUrl(tone.source);
  const variant = tone.variants[selected];
  return <li className="catalog-variant">
    <div className="catalog-tone-info">
      <strong>{tone.title}</strong>
      {(tone.creator || tone.license) && <span className="catalog-meta">
        {source ? <a href={source} target="_blank" rel="noreferrer">{tone.creator}</a> : tone.creator}
        {tone.creator && tone.license && " · "}{tone.license}
      </span>}
    </div>
    <div className="catalog-actions">
      {tone.variants.length > 1 && <select className="catalog-variant-picker" aria-label={`Variant of ${tone.title}`}
        value={selected} disabled={busy} onChange={event => setSelected(Number(event.target.value))}>
        {tone.variants.map((model, index) => <option key={model.sha256} value={index}>{model.name}</option>)}
      </select>}
      <button type="button" disabled={busy || !variant} aria-label={`Select ${tone.title}`}
        onClick={() => { if (variant) choose(tone, variant); }}>Select</button>
    </div>
  </li>;
}

export function StarterTones({ engine, slot, onClose }: { engine: Engine; slot: Slot; onClose(): void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const active = useRef<AbortController | null>(null);
  const target = useRef(engine.store.get());
  const [catalog, setCatalog] = useState<CatalogState>({ kind: "loading" });
  const [filter, setFilter] = useState("");
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState("");
  const [attempt, setAttempt] = useState(0);

  useEffect(() => { dialog.current?.showModal(); }, []);
  useEffect(() => {
    const request = new AbortController();
    active.current = request;
    setCatalog({ kind: "loading" });
    void getCatalog(request.signal).then(loaded => {
      if (request.signal.aborted) return;
      setCatalog({ kind: "ready", tones: loaded.filter(tone => tone.slot === slot) });
    }).catch((error: unknown) => {
      if (!request.signal.aborted) setCatalog({ kind: "error", message: errorMessage(error) });
    });
    return () => active.current?.abort();
  }, [slot, attempt]);

  async function choose(tone: StarterTone, variant: StarterTone["variants"][number]) {
    if (busy) return;
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    setStatus(`Loading ${variant.name}…`);
    try {
      const file = await getFile(tone, variant, request.signal);
      await engine.importFile(slot, file, target.current, request.signal);
      if (!request.signal.aborted) onClose();
    } catch (error) {
      if (!request.signal.aborted) setStatus(errorMessage(error));
    } finally {
      if (!request.signal.aborted) setBusy(false);
    }
  }

  const query = filter.trim().toLowerCase();
  const tones = catalog.kind === "ready" ? catalog.tones : [];
  const visible = tones.filter(tone => !query || [tone.title, ...tone.variants.map(variant => variant.name)]
    .some(value => value.toLowerCase().includes(query)));
  const message = catalog.kind === "loading" ? "Loading starter tones…"
    : catalog.kind === "error" ? catalog.message
    : status || (!tones.length ? "No starter tones for this slot yet." : !visible.length ? "No matching tones." : "");
  return <dialog ref={dialog} className="catalog" aria-labelledby="starter-title" onCancel={event => {
    event.preventDefault(); onClose();
  }}>
    <header className="catalog-head">
      <h2 id="starter-title">{SLOTS[slot].label} · Starter tones</h2>
      <button type="button" autoFocus onClick={onClose}>Close</button>
    </header>
    {tones.length > 0 && <>
      <div className="catalog-filters">
        <label>Search starter tones <input type="search" value={filter} onChange={event => setFilter(event.target.value)} /></label>
      </div>
      <ul className="catalog-list">{visible.map(tone => <StarterRow key={`${tone.title}:${tone.creator}`}
        tone={tone} busy={busy} choose={(entry, variant) => { void choose(entry, variant); }} />)}</ul>
    </>}
    <p id="catalog-status" role="status">{message}</p>
    {catalog.kind === "error" && <button type="button" onClick={() => setAttempt(value => value + 1)}>Retry</button>}
  </dialog>;
}
