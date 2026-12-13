import { useEffect, useRef, useState } from "react";
import type { DragEvent } from "react";
import { z } from "zod/mini";
import { CatalogToneRow, type CatalogTone } from "./catalog.tsx";
import { captureSlot } from "./tone3000.ts";
import { errorMessage, slotSchema, type CaptureDestination, type Engine, type Perform, type Slot } from "./types.ts";

const base = new URL("https://toanwood.com/starter-tones/");
const maxCaptureBytes = 32 * 1024 * 1024;
const catalogSchema = z.object({
  tones: z.array(z.object({
    title: z.string(),
    slot: slotSchema,
    gear: z.optional(z.string()),
    license: z.string(),
    variants: z.array(z.object({
      name: z.string(),
      sha256: z.string().check(z.regex(/^[0-9a-f]{64}$/)),
    })).check(z.minLength(1)),
  })),
});
type StarterTone = z.infer<typeof catalogSchema>["tones"][number];
type CatalogState = { kind: "loading" } | { kind: "ready"; tones: StarterTone[] } | { kind: "error"; message: string };
export type CaptureChoice = { title: string; slot: 1 | 2 | 3; starterVariant?: string; load(signal: AbortSignal): Promise<File> };
export const CAPTURE_DRAG_TYPE = "application/x-toanwood-capture";
export const starterNamName = "Starter Overdrive";

export async function loadStarterNam(signal?: AbortSignal) {
  const response = await fetch("./starter-overdrive.nam", { signal: signal ?? null });
  if (!response.ok) throw new Error("The starter NAM could not load.");
  return new File([await response.blob()], `${starterNamName}.nam`);
}

async function getCatalog(signal: AbortSignal) {
  const remote = new URL("catalog.json", base);
  const local = new URL("./starter-tones/catalog.json", import.meta.url);
  const options = { credentials: "omit" as const, signal };
  let response = await fetch(local, options);
  if (response.status === 404 && local.href !== remote.href) response = await fetch(remote, options);
  if (!response.ok) throw new Error("Starter tones are unavailable right now.");
  const body: unknown = await response.json();
  const catalog = catalogSchema.safeParse(body);
  if (!catalog.success) throw new Error("The starter tone list is invalid.");
  return catalog.data.tones;
}

async function getFile(tone: StarterTone, variant: StarterTone["variants"][number], signal: AbortSignal) {
  const extension = tone.slot < 2 ? "nam" : "wav";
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

export function useStarterCatalog() {
  const [catalog, setCatalog] = useState<CatalogState>({ kind: "loading" });
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const request = new AbortController();
    setCatalog({ kind: "loading" });
    void getCatalog(request.signal).then(tones => {
      if (!request.signal.aborted) setCatalog({ kind: "ready", tones });
    }).catch((error: unknown) => {
      if (!request.signal.aborted) setCatalog({ kind: "error", message: errorMessage(error) });
    });
    return () => request.abort();
  }, [attempt]);
  return { catalog, retry: () => setAttempt(value => value + 1) };
}

function matches(tone: StarterTone, query: string) {
  return !query || [tone.title, ...tone.variants.map(variant => variant.name)].some(value => value.toLowerCase().includes(query));
}

function variantLabel(title: string, name: string) {
  if (!name.startsWith(title)) return name;
  const suffix = name.slice(title.length).match(/^\s+[-–—]\s+(.+)$/)?.[1];
  return suffix ?? name;
}

type UseCapture = { busy: boolean; add(choice: CaptureChoice): void; drag(choice: CaptureChoice, event: DragEvent<HTMLButtonElement>): void; endDrag(): void };

function CaptureButton({ choice, busy, add, drag, endDrag }: UseCapture & { choice: CaptureChoice }) {
  return <button type="button" disabled={busy} draggable={!busy} className="nam-tone-button"
    onClick={() => add(choice)} onDragStart={event => drag(choice, event)} onDragEnd={endDrag}
    aria-label={`Add ${choice.title}`}><span>{choice.title}</span><span aria-hidden="true">+</span></button>;
}

function CaptureRow({ tone, ...actions }: UseCapture & { tone: StarterTone }) {
  const [variant] = tone.variants;
  if (!variant) return null;
  const slot = tone.slot === 0 ? 1 : tone.slot;
  return <li className="nam-tone">
    <CaptureButton {...actions} choice={{ title: tone.title, slot, starterVariant: variant.sha256,
      load: signal => getFile(tone, variant, signal) }} />
    {tone.license && <span className="nam-credit">{tone.license}</span>}
  </li>;
}

const namGroups = ["Amp with Cab", "Pedal", "Amp", "Outboard", "Studio", "Other"];
function namGroup(sourceGear: string | undefined, slot: Slot) {
  const gear = sourceGear?.replaceAll("-", "_");
  switch (gear) {
    case "amp": return "Amp";
    case "amp_cab": case "full_rig": return "Amp with Cab";
    case "pedal": return "Pedal";
    case "outboard": return "Outboard";
    case "studio": return "Studio";
    case "cab": return "Cabinet";
    case undefined: return slot === 0 ? "Pedal" : "Amp";
    case "": return "Other";
    default: return gear.charAt(0).toUpperCase() + gear.slice(1);
  }
}

export function CaptureLibrary({ query, catalog, retry, catalogTones, addTone, ...actions }: UseCapture & {
  query: string; catalog: CatalogState; retry(): void; catalogTones: CatalogTone[]; addTone(entry: CatalogTone): void;
}) {
  const tones = catalog.kind === "ready" ? catalog.tones : [];
  const matchGroup = (group: string) => `nam ${group === "Amp" ? "Amps" : group}`.toLowerCase().includes(query);
  const matchCatalogTone = ({ tone }: CatalogTone) => [tone.title, tone.user.username, "tone3000"]
    .some(value => value.toLowerCase().includes(query));
  const showBundled = matchGroup("Amp with Cab") || starterNamName.toLowerCase().includes(query);
  const groups = new Map<string, StarterTone[]>();
  for (const tone of tones) {
    if (tone.slot >= 2) continue;
    const group = namGroup(tone.gear, tone.slot);
    if (!matchGroup(group) && !matches(tone, query)) continue;
    const entries = groups.get(group) ?? [];
    entries.push(tone);
    groups.set(group, entries);
  }
  const catalogGroups = new Map<string, CatalogTone[]>();
  for (const entry of catalogTones) {
    if (captureSlot(entry.tone) !== 1) continue;
    const group = namGroup(entry.tone.gear, 1);
    if (!matchGroup(group) && !matchCatalogTone(entry)) continue;
    const entries = catalogGroups.get(group) ?? [];
    entries.push(entry);
    catalogGroups.set(group, entries);
  }
  const allGroups = new Set([...namGroups, ...groups.keys(), ...catalogGroups.keys()]);
  const visibleNam = showBundled || groups.size > 0 || catalogGroups.size > 0;
  const sorted = (list: StarterTone[]) => list.toSorted((a, b) => a.title.localeCompare(b.title));
  const catalogRows = (entries: CatalogTone[], group: string) => entries.map(entry =>
    <CatalogToneRow key={`tone3000-${entry.tone.id}`} entry={entry} group={group} busy={actions.busy} add={addTone} />);
  const irGroups = ([2, 3] as const).flatMap(slot => {
    const title = slot === 2 ? "Cabinet" : "Reverb";
    const matchingType = `${title} IR`.toLowerCase().includes(query);
    const entries = tones.filter(tone => tone.slot === slot && (matchingType || matches(tone, query)));
    const remote = catalogTones.filter(entry => captureSlot(entry.tone) === slot && (matchingType || matchCatalogTone(entry)));
    return matchingType || entries.length || remote.length ? [{ slot, title, entries, remote }] : [];
  });
  return <>
    {visibleNam && <section className="capture-library" aria-labelledby="nam-library-title">
    <h3 id="nam-library-title">NAM</h3>
    {[...allGroups].map(group => {
      const entries = groups.get(group) ?? [];
      const remote = catalogGroups.get(group) ?? [];
      const bundled = group === "Amp with Cab" && showBundled;
      if (!entries.length && !remote.length && !bundled) return null;
      return <details className="capture-subgroup" key={group} open={query.length > 0 || undefined}>
        <summary>{group === "Amp" ? "Amps" : group}</summary>
        <ul className="nam-tone-list">
          {bundled && <li className="nam-tone"><CaptureButton {...actions}
            choice={{ title: starterNamName, slot: 1, load: loadStarterNam }} /></li>}
          {sorted(entries).map(tone => <CaptureRow key={tone.variants[0]?.sha256} tone={tone} {...actions} />)}
          {catalogRows(remote, group)}
        </ul>
      </details>;
    })}
    </section>}
    {irGroups.length > 0 && <section className="capture-library" aria-labelledby="ir-library-title">
      <h3 id="ir-library-title">IR</h3>
      {irGroups.map(({ slot, title, entries, remote }) => <details className="capture-subgroup" key={slot} open={query.length > 0 || undefined}>
        <summary>{title}</summary>
        {entries.length > 0 || remote.length > 0 ? <ul className="nam-tone-list">
          {sorted(entries).map(tone => <CaptureRow key={tone.variants[0]?.sha256} tone={tone} {...actions} />)}
          {catalogRows(remote, title)}
        </ul> : catalog.kind === "ready" && <p className="stage-note">Add an IR with Import IR or TONE3000.</p>}
      </details>)}
    </section>}
    {catalog.kind === "loading" && <p className="stage-note" role="status">Loading starter captures…</p>}
    {catalog.kind === "error" && <p className="stage-note" role="status">{catalog.message} <button type="button" onClick={retry}>Retry</button></p>}
  </>;
}

export function findStarterTone(catalog: CatalogState, slot: Slot, sha256: string | undefined) {
  if (!sha256 || catalog.kind !== "ready") return undefined;
  return catalog.tones.find(tone => (slot < 2 ? tone.slot < 2 : tone.slot === slot) && tone.variants.some(variant => variant.sha256 === sha256));
}

export function StarterVariantSelect({ engine, target, tone, slot, sha256, disabled, perform }: {
  engine: Engine; target: CaptureDestination; tone: StarterTone; slot: Slot; sha256: string; disabled: boolean; perform: Perform;
}) {
  const [loading, setLoading] = useState(false);
  const active = useRef<AbortController | null>(null);
  useEffect(() => () => active.current?.abort(), []);
  if (tone.variants.length < 2) return null;

  return <label>Variant <select value={sha256} disabled={disabled || loading} onChange={event => {
    const variant = tone.variants.find(model => model.sha256 === event.target.value);
    if (active.current || !variant || variant.sha256 === sha256) return;
    const request = new AbortController();
    active.current = request;
    setLoading(true);
    void perform(async () => {
      try {
        const file = await getFile(tone, variant, request.signal);
        const current = engine.store.get();
        const graph = current.graph;
        const node = graph.nodes.find(node => node.id === target.node);
        if (current.preset !== target.preset || current.scene !== target.scene || node?.starterVariant !== sha256) {
          throw new Error("The selected capture changed while downloading its variant.");
        }
        await engine.importFile(slot, file, { ...target, keep_size: slot < 2,
          graph: { ...graph, nodes: graph.nodes.map(n => n === node ? { ...n, starterVariant: variant.sha256 } : n) },
          expected_revision: current.kind === "native" ? current.workspace_revision : undefined }, request.signal);
      } catch (error) {
        if (!request.signal.aborted) throw error;
      } finally {
        active.current = null;
        if (!request.signal.aborted) setLoading(false);
      }
    });
  }}>
    {tone.variants.map(model => <option key={model.sha256} value={model.sha256}>{variantLabel(tone.title, model.name)}</option>)}
  </select></label>;
}
