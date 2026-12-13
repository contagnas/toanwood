import {
  Background, BaseEdge, Controls, EdgeToolbar, Handle, Position, ReactFlow, ReactFlowProvider, getBezierPath,
  useEdgesState, useNodesInitialized, useNodesState, useReactFlow,
  type Connection, type Edge, type EdgeProps, type Node, type NodeProps, type XYPosition,
} from "@xyflow/react";
import "@xyflow/react/style.css";
import { createContext, useContext, useEffect, useMemo, useRef, useState, type DragEvent, type ReactNode } from "react";
import { CatalogAccount, findToneModel, VariantSelect, type CatalogTone, type useToneLibrary } from "./catalog.tsx";
import { canConnect, definition, edgeId, effects, INPUT, makeEffect, moveEffect, NAM_SLOT, OUTPUT, ports, removeEffects, signalPath, splitCable, touchesNode, wire, type PortDirection } from "./effect-graph.ts";
import { CaptureLibrary, CAPTURE_DRAG_TYPE, findStarterTone, StarterVariantSelect, useStarterCatalog, type CaptureChoice } from "./starter-tones.tsx";
import { captureSlot } from "./tone3000.ts";
import type { ControlHandler, EffectEdge, EffectGraph, EffectNode, Engine, EngineState, Model, Perform, Tone } from "./types.ts";
import { Workspace } from "./workspace.tsx";

const effectMime = "application/x-toanwood-effect";
const captureTypes = ["nam", "nam", "cab_ir", "reverb_ir"] as const;
const paletteGroups = [...new Set(effects.filter(effect => effect.slot === undefined).map(effect => effect.group))];
type FlowNode = Node<{ effect: EffectNode }, "effect">;
type Selection = { node: string } | { edge: string } | null;
type DropPoint = { position: XYPosition; edge: string | null };
type CableDrag = { node: string | null };
type Provisional = { id: string; split?: EffectEdge | undefined };
type LoadedCapture = Pick<CaptureChoice, "title" | "slot" | "starterVariant"> &
  ({ file: File } | { tone: Tone; model: Model });

interface GraphActions {
  engine: Engine;
  state: EngineState;
  perform: Perform;
  update(node: EffectNode): void;
  setSlider(id: string, key: string, value: number): void;
  sliderValues: ReadonlyMap<string, EffectNode["params"]>;
  slidersDisabled: boolean;
  removeNode(id: string): void;
  removeEdge(id: string): void;
  interact(id: string): void;
  dropEdge: string | null;
  insertionTargets: ReadonlySet<string> | null;
  movingEffect: boolean;
  starterCatalog: ReturnType<typeof useStarterCatalog>["catalog"];
  signalNodes: ReadonlySet<string>;
}

const Actions = createContext<GraphActions | null>(null);
const nodeGap = 64;
const fitPadding = "24px";

function endpoint(id: string) {
  return id === INPUT || id === OUTPUT;
}

function nodeWidth(node: EffectNode) {
  if (endpoint(node.id)) return 156;
  return definition(node)?.slot === undefined ? 216 : 272;
}

function selectedAbPort(node: EffectNode, direction: PortDirection) {
  return (node.params[direction] ?? 0) > 0.5 ? 1 : 0;
}

function PortHandles({ node, direction }: { node: EffectNode; direction: PortDirection }) {
  const input = direction === "input";
  const name = input ? "Input" : "Output";
  const active = definition(node)?.switchPort === direction ? (node.enabled ? selectedAbPort(node, direction) : 0) : undefined;
  const labels = ports(node, direction);
  return labels.map((label, port) => <Handle key={port} className={label ? "named-port" : undefined}
    type={input ? "target" : "source"} position={input ? Position.Left : Position.Right} id={String(port)}
    aria-label={label && label !== name ? `${name} ${label}` : `${name} port${labels.length > 1 ? ` ${port + 1}` : ""}`}
    data-active={active === undefined ? undefined : port === active} style={{ top: `${(port + 1) * 100 / (labels.length + 1)}%` }}>
    {label && <span aria-hidden="true">{label}</span>}
  </Handle>);
}

function GraphNode({ id, data, selected }: NodeProps<FlowNode>) {
  const node = data.effect;
  const actions = useContext(Actions);
  const effect = definition(node);
  const io = endpoint(id);
  const capture = actions?.state.graph_captures[id];
  const captureName = capture?.name.replace(/\.(nam|wav)$/i, "");
  const starter = actions && effect?.slot !== undefined ? findStarterTone(actions.starterCatalog, effect.slot, node.starterVariant) : undefined;
  const label = io ? id === INPUT ? "Guitar input" : "Audio output"
    : starter?.title || capture?.source?.title || captureName || effect?.label || node.label || node.type;
  return <article className="flow-effect" aria-label={label} data-group={io ? "Audio I/O" : effect?.group ?? "Effect"}
    data-bypassed={!node.enabled} data-selected={selected}
    onPointerDownCapture={() => actions?.interact(id)} onFocusCapture={() => actions?.interact(id)}>
    <PortHandles node={node} direction="input" />
    <header className="flow-effect-header">
      <div className="flow-effect-title"><strong>{label}</strong>
        {!io && (actions && !actions.signalNodes.has(id) ? <span className="flow-bypassed">Off signal path</span>
          : !node.enabled && <span className="flow-bypassed">Bypassed</span>)}</div>
      {effect?.slot !== undefined && !capture && <p className="flow-effect-detail">No file loaded</p>}
    </header>
    {!io && actions && <EffectSettings node={node} label={label} starter={starter} actions={actions} />}
    <PortHandles node={node} direction="output" />
  </article>;
}

function GraphCable({ id, selected, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, style }: EdgeProps) {
  const actions = useContext(Actions);
  const [path, x, y] = getBezierPath({ sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition });
  const hovered = actions?.dropEdge === id;
  return <>
    <BaseEdge id={id} path={path} style={style} className={hovered ? "cable-drop-target" : ""} />
    {actions?.insertionTargets?.has(id) && <EdgeToolbar edgeId={id} x={x} y={y} isVisible style={{ zIndex: 1001 }}>
      <span className="cable-insert" data-cable={id} data-hovered={hovered} aria-hidden="true">{actions.movingEffect ? "⇄" : "+"}</span>
    </EdgeToolbar>}
    {selected && actions && !actions.insertionTargets && <EdgeToolbar edgeId={id} x={x} y={y} isVisible className="nodrag nopan">
      <button type="button" className="cable-remove" disabled={actions.state.busy} onClick={() => actions.removeEdge(id)}>Remove cable</button>
    </EdgeToolbar>}
  </>;
}

const nodeTypes = { effect: GraphNode };
const edgeTypes = { signal: GraphCable };

function withoutProvisional(graph: EffectGraph, draft?: Provisional | null) {
  if (!draft || !graph.nodes.some(node => node.id === draft.id)) return graph;
  const nodes = graph.nodes.filter(node => node.id !== draft.id);
  const edges = graph.edges.filter(edge => edge.from !== draft.id && edge.to !== draft.id);
  const split = draft.split;
  if (split && nodes.some(node => node.id === split.from) && nodes.some(node => node.id === split.to) &&
      !edges.some(edge => edgeId(edge) === edgeId(split)) &&
      graph.edges.some(edge => edge.from === split.from && edge.to === draft.id && edge.fromPort === split.fromPort) &&
      graph.edges.some(edge => edge.from === draft.id && edge.to === split.to && edge.toPort === split.toPort)) {
    edges.push(split);
  }
  return { nodes, edges };
}

function cableAt(point: { clientX: number; clientY: number }, allowed?: ReadonlySet<string>) {
  const { clientX, clientY } = point;
  function hitCable(element: Element | null) {
    return element?.closest("[data-cable]")?.getAttribute("data-cable") ??
      element?.closest(".react-flow__edge")?.getAttribute("data-id");
  }
  return (allowed ? document.elementsFromPoint(clientX, clientY).map(hitCable).find(id => id && allowed.has(id))
    : hitCable(document.elementFromPoint(clientX, clientY))) ?? null;
}

function makeCableSpace(node: EffectNode, allNodes: EffectNode[], cable: EffectEdge, y?: number) {
  const source = allNodes.find(other => other.id === cable.from);
  const from = source?.position;
  const to = allNodes.find(other => other.id === cable.to)?.position;
  if (!source || !from || !to || to.x <= from.x) return;
  const x = from.x + nodeWidth(source) + nodeGap;
  const shift = Math.max(0, x + nodeWidth(node) + nodeGap - to.x);
  for (const other of allNodes) {
    if (other !== node && other.position && other.position.x >= to.x) {
      other.position = { x: other.position.x + shift, y: other.position.y };
    }
  }
  node.position = { x, y: y ?? from.y };
}

function positions(graph: EffectGraph) {
  const columns = new Map<string, number>([[INPUT, 0]]);
  for (let pass = 0; pass < graph.nodes.length; pass++) {
    let changed = false;
    for (const edge of graph.edges) {
      const from = columns.get(edge.from);
      if (from === undefined || (columns.get(edge.to) ?? -1) > from) continue;
      columns.set(edge.to, from + 1);
      changed = true;
    }
    if (!changed) break;
  }
  const widths: number[] = [];
  for (const node of graph.nodes) {
    const column = columns.get(node.id) ?? 1;
    widths[column] = Math.max(widths[column] ?? 0, nodeWidth(node));
  }
  const offsets: number[] = [];
  let offset = 0;
  for (const width of widths) {
    offsets.push(offset);
    offset += (width ?? 0) + nodeGap;
  }
  const rows = new Map<number, number>();
  return Object.fromEntries(graph.nodes.map(node => {
    const column = columns.get(node.id) ?? 1;
    const row = rows.get(column) ?? 0;
    rows.set(column, row + 1);
    return [node.id, node.position ?? { x: offsets[column] ?? 0, y: row * 310 }];
  }));
}

function EffectSettings({ node, label, starter, actions }: {
  node: EffectNode; label: string; starter: ReturnType<typeof findStarterTone>; actions: GraphActions;
}) {
  const { engine, state, perform, update, removeNode } = actions;
  const effect = definition(node);
  const slot = effect?.slot;
  const target = { preset: state.preset, scene: state.scene, node: node.id };
  const capture = state.graph_captures[node.id];
  const source = capture?.source;
  const disabled = state.busy;
  const switchPort = effect?.switchPort;
  const showSettings = switchPort || capture?.size || source?.modelId !== undefined ||
    (starter && starter.variants.length > 1) || Boolean(effect?.controls?.length);
  function setParameter(name: string, value: number) {
    if (node.params[name] === value) return;
    update({ ...node, params: { ...node.params, [name]: value } });
  }
  return <div className="effect-settings nodrag nopan nowheel">
    {showSettings && <div className="effect-settings-body">
      {switchPort && <div className="ab-select" data-side={switchPort} role="group" aria-label={`Active ${switchPort}`}>
        {switchPort === "output" && <span>Output</span>}
        {ports(node, switchPort).map((name, port) => <button type="button" key={port} aria-pressed={selectedAbPort(node, switchPort) === port}
          disabled={disabled} onClick={() => { if (selectedAbPort(node, switchPort) !== port) setParameter(switchPort, port); }}>{name ?? port + 1}</button>)}
        {switchPort === "input" && <span>Input</span>}
      </div>}
      {slot !== undefined && <>
        {starter && node.starterVariant && <StarterVariantSelect engine={engine} target={target} tone={starter}
          slot={slot} sha256={node.starterVariant} disabled={disabled} perform={perform} />}
        {source?.modelId !== undefined && <VariantSelect
          key={`${state.preset}:${state.scene}:${node.id}:${source.toneId}:${capture?.size ? "2" : "1"}`}
          engine={engine} source={{ ...source, modelId: source.modelId }} architecture={capture?.size ? "2" : "1"}
          slot={slot} target={target} disabled={disabled} perform={perform} />}
        {capture?.size && <label>NAM size <select value={capture.size} disabled={disabled}
          onChange={event => setParameter("namSize", event.target.value === "lite" ? 0 : 1)}>
          <option value="full">Full</option><option value="lite">Lite</option>
        </select></label>}
      </>}
      {effect?.controls?.map(({ key, label, min, max, step, value, unit }) => {
        const current = actions.sliderValues.get(node.id)?.[key] ?? node.params[key] ?? value;
        const display = `${+current.toFixed(3)}${unit ? ` ${unit}` : ""}`;
        return <label className="effect-slider" key={key}>
          <span>{label}</span><span className="effect-value" aria-hidden="true">{display}</span>
          <input type="range" min={min} max={max} step={step} aria-label={label} aria-valuetext={display}
            value={current} disabled={actions.slidersDisabled}
            onChange={event => actions.setSlider(node.id, key, event.currentTarget.valueAsNumber)} />
        </label>;
      })}
      {node.type === "filter_cut" && <label>Mode <select value={node.params.highPass ? "high" : "low"}
        onChange={event => setParameter("highPass", event.target.value === "high" ? 1 : 0)} disabled={disabled}>
        <option value="low">Low-pass</option><option value="high">High-pass</option>
      </select></label>}
    </div>}
    <div className="effect-settings-footer">
      <label><input type="checkbox" checked={node.enabled} disabled={disabled}
        onChange={event => update({ ...node, enabled: event.target.checked })} />Enabled</label>
      <button type="button" disabled={disabled} onClick={() => removeNode(node.id)} aria-label={`Remove ${label}`}>Remove</button>
    </div>
  </div>;
}

function Editor({ engine, state, control, perform, paletteOpen, closePalette, settings, toneLibrary }: {
  engine: Engine; state: EngineState; control: ControlHandler; perform: Perform;
  paletteOpen: boolean; closePalette(): void; settings?: ReactNode;
  toneLibrary: ReturnType<typeof useToneLibrary>;
}) {
  const graph = state.graph;
  const [selection, select] = useState<Selection>(null);
  const [nodes, setNodes, changeNodes] = useNodesState<FlowNode>([]);
  const [edges, setEdges, changeEdges] = useEdgesState<Edge>([]);
  const { screenToFlowPosition, fitView } = useReactFlow<FlowNode>();
  const initialized = useNodesInitialized();
  const lastFit = useRef<boolean | undefined>(undefined);
  const fitAfterAdd = useRef<string | null>(null);
  const settingsOpen = Boolean(settings);
  const draggingCapture = useRef<CaptureChoice | null>(null);
  const captureRequest = useRef<AbortController | null>(null);
  const namFile = useRef<HTMLInputElement>(null);
  const irFile = useRef<HTMLInputElement>(null);
  const irSlot = useRef<2 | 3>(2);
  const [chooseIr, setChooseIr] = useState(false);
  const [loadingCapture, setLoadingCapture] = useState(false);
  const [authorizing, setAuthorizing] = useState(false);
  const pendingSliders = useRef(new Map<string, EffectNode["params"]>());
  const [sliderValues, setSliderValues] = useState<ReadonlyMap<string, EffectNode["params"]>>(pendingSliders.current);
  const sendingSliders = useRef(false);
  const [dropEdge, setDropEdge] = useState<string | null>(null);
  const [cableDrag, setCableDrag] = useState<CableDrag | null>(null);
  const { catalog: starterCatalog, retry: retryStarters } = useStarterCatalog();
  const [search, setSearch] = useState("");
  const recent = useRef<Provisional | null>(null);
  const adding = useRef(false);
  const busy = state.busy || loadingCapture;
  const query = search.trim().toLowerCase();
  const canvas = useRef<HTMLDivElement>(null);
  const layout = useMemo(() => positions(graph), [graph]);
  const signalNodes = useMemo(() => signalPath(graph), [graph]);
  const insertionTargets = useMemo(() => {
    if (!cableDrag) return null;
    const { node } = cableDrag;
    return new Set(graph.edges.filter(edge => node === null || !touchesNode(edge, node)).map(edgeId));
  }, [cableDrag, graph.edges]);
  const selectedNode = selection && "node" in selection ? graph.nodes.find(node => node.id === selection.node) : undefined;
  const selectedEdge = selection && "edge" in selection ? graph.edges.find(edge => edgeId(edge) === selection.edge) : undefined;
  const target = { preset: state.preset, scene: state.scene };
  const expectedRevision = state.kind === "native" ? state.workspace_revision : undefined;
  useEffect(() => () => {
    captureRequest.current?.abort();
    pendingSliders.current = new Map();
  }, []);

  useEffect(() => {
    setNodes(graph.nodes.map(node => ({
      id: node.id, type: "effect", position: layout[node.id] ?? { x: 0, y: 0 },
      data: { effect: node }, style: { width: nodeWidth(node) }, dragHandle: ".flow-effect-header",
      deletable: !endpoint(node.id),
    })));
    setEdges(graph.edges.map(edge => ({
      id: edgeId(edge), type: "signal", source: edge.from, target: edge.to, sourceHandle: String(edge.fromPort), targetHandle: String(edge.toPort),
    })));
  }, [graph, layout, setNodes, setEdges]);

  useEffect(() => {
    const added = fitAfterAdd.current !== null && nodes.some(node => node.id === fitAfterAdd.current);
    if (!initialized || state.busy || nodes.length !== graph.nodes.length || (!added && lastFit.current === settingsOpen)) return;
    const frame = requestAnimationFrame(() => {
      if (added) fitAfterAdd.current = null;
      lastFit.current = settingsOpen;
      void fitView({ padding: fitPadding, maxZoom: 1, duration: 0 });
    });
    return () => cancelAnimationFrame(frame);
  }, [fitView, graph.nodes.length, initialized, nodes, settingsOpen, state.busy]);

  function save(next: EffectGraph) {
    return control({ action: "graph", ...target, graph: next, expected_revision: expectedRevision });
  }

  function interact(id: string) {
    if (recent.current?.id === id) recent.current = null;
  }

  async function sendSliders() {
    sendingSliders.current = true;
    try {
      while (pendingSliders.current.size) {
        const pending = pendingSliders.current;
        pendingSliders.current = new Map();
        const current = engine.store.get();
        if (current.preset !== target.preset || current.scene !== target.scene) break;
        const nodes = current.graph.nodes.map(node => {
          const params = pending.get(node.id);
          return params ? { ...node, params: { ...node.params, ...params } } : node;
        });
        await control({ action: "graph", ...target, graph: { ...current.graph, nodes },
          expected_revision: current.kind === "native" ? current.workspace_revision : undefined });
        setSliderValues(pendingSliders.current);
      }
    } finally {
      sendingSliders.current = false;
    }
  }

  function setSlider(id: string, key: string, value: number) {
    interact(id);
    const pending = new Map(pendingSliders.current);
    pendingSliders.current = pending.set(id, { ...pending.get(id), [key]: value });
    setSliderValues(previous => new Map(previous).set(id, { ...previous.get(id), [key]: value }));
    if (!sendingSliders.current) void sendSliders();
  }

  function placement(type: string, drop?: DropPoint) {
    const draft = recent.current;
    const base = withoutProvisional(graph, draft);
    if (base.nodes.length >= 256) return;
    const id = crypto.randomUUID();
    const previous = draft ? graph.nodes.find(node => node.id === draft.id) : undefined;
    const split = draft?.split;
    const restored = previous && split ? base.edges.find(edge => edgeId(edge) === edgeId(split)) : undefined;
    const desiredEdge = drop ? graph.edges.find(edge => edgeId(edge) === drop.edge) : selectedEdge;
    const requestedEdge = desiredEdge && (base.edges.includes(desiredEdge) ? desiredEdge
      : desiredEdge.from === previous?.id || desiredEdge.to === previous?.id ? restored : undefined);
    const outputs = base.edges.filter(edge => edge.to === OUTPUT);
    const insertion = drop ? requestedEdge : requestedEdge || restored ||
      (selectedNode && base.edges.find(edge => edge.from === selectedNode.id)) ||
      (outputs.length === 1 ? outputs[0] : undefined);
    const from = insertion ? layout[insertion.from] : undefined;
    const to = insertion ? layout[insertion.to] : undefined;
    const bounds = canvas.current?.getBoundingClientRect();
    const position = drop?.position ?? (from && to
      ? { x: (from.x + to.x) / 2, y: (from.y + to.y) / 2 }
      : previous ? layout[previous.id]
        : bounds && screenToFlowPosition({ x: bounds.left + bounds.width / 2, y: bounds.top + bounds.height / 2 }));
    if (!position) return;
    const node = makeEffect(type, id, position.x, position.y);
    if (!node) return;
    const allNodes = base.nodes.map(n => ({ ...n, position: n.position ?? layout[n.id] }));
    if (insertion) makeCableSpace(node, allNodes, insertion, drop ? drop.position.y - 38 : undefined);
    if (!insertion && !drop && !previous) {
      const width = nodeWidth(node);
      const x = position.x - width / 2;
      let y = position.y;
      for (const other of nodes.toSorted((a, b) => a.position.y - b.position.y)) {
        const right = other.position.x + nodeWidth(other.data.effect);
        const bottom = other.position.y + (other.measured?.height ?? 120);
        if (x < right + 32 && x + width + 32 > other.position.x && y < bottom + 32 && y + 240 > other.position.y) {
          y = bottom + 32;
        }
      }
      node.position = { x, y };
    }
    const nextEdges = insertion ? splitCable(base.edges, insertion, node.id) : base.edges;
    return { node, next: { nodes: [...allNodes, node], edges: nextEdges }, draft: { id: node.id, split: insertion } };
  }

  function add(type: string, drop?: DropPoint) {
    if (busy || adding.current) return;
    const planned = placement(type, drop);
    if (!planned) return;
    const previous = recent.current;
    recent.current = drop && planned.draft.split ? null : planned.draft;
    adding.current = true;
    if (!drop) fitAfterAdd.current = planned.node.id;
    select({ node: planned.node.id });
    void save(planned.next).finally(() => {
      if (!engine.store.get().graph.nodes.some(node => node.id === planned.node.id)) recent.current = previous;
      adding.current = false;
    });
    if (paletteOpen) closePalette();
  }

  function placeCapture(load: (signal: AbortSignal) => Promise<LoadedCapture | null>, drop?: DropPoint) {
    if (busy || adding.current || captureRequest.current) return;
    const request = new AbortController();
    captureRequest.current = request;
    adding.current = true;
    setLoadingCapture(true);
    void perform(async () => {
      try {
        const choice = await load(request.signal);
        request.signal.throwIfAborted();
        if (!choice) return;
        const current = engine.store.get();
        if (current.preset !== target.preset || current.scene !== target.scene ||
          (current.graph !== graph && JSON.stringify(current.graph) !== JSON.stringify(graph))) {
          throw new Error("The graph changed while loading the capture.");
        }
        const planned = placement(captureTypes[choice.slot], drop);
        if (!planned) throw new Error("Could not place a capture effect in this graph.");
        planned.node.label = choice.title;
        if (choice.starterVariant) planned.node.starterVariant = choice.starterVariant;
        if (!drop) fitAfterAdd.current = planned.node.id;
        const destination = { ...target, node: planned.node.id, graph: planned.next,
          expected_revision: current.kind === "native" ? current.workspace_revision : undefined };
        try {
          if ("tone" in choice) await engine.applyTone(choice.slot, choice.tone, choice.model, destination, request.signal);
          else await engine.importFile(choice.slot, choice.file, destination, request.signal);
        } finally {
          if (!engine.store.get().graph_captures[planned.node.id]) {
            if (fitAfterAdd.current === planned.node.id) fitAfterAdd.current = null;
          } else {
            select({ node: planned.node.id });
            recent.current = "tone" in choice || (drop && planned.draft.split) ? null : planned.draft;
            if ("tone" in choice) toneLibrary.remember(choice.tone, choice.model);
            if (paletteOpen) closePalette();
          }
        }
      } catch (error) {
        if (!request.signal.aborted) throw error;
      } finally {
        captureRequest.current = null;
        adding.current = false;
        setLoadingCapture(false);
      }
    });
  }

  function addCapture(choice: CaptureChoice, drop?: DropPoint) {
    const { load, ...capture } = choice;
    placeCapture(async signal => ({ ...capture, file: await load(signal) }), drop);
  }

  function importCapture(input: HTMLInputElement, slot: CaptureChoice["slot"]) {
    const file = input.files?.[0];
    input.value = "";
    if (file) addCapture({ title: file.name.replace(/\.(nam|wav)$/i, ""), slot, load: () => Promise.resolve(file) });
  }

  function pickIr(slot: 2 | 3) {
    irSlot.current = slot;
    setChooseIr(false);
    irFile.current?.click();
  }

  function addTone(entry?: CatalogTone) {
    placeCapture(async signal => {
      const service = engine.catalog;
      if (!entry || !toneLibrary.user) {
        setAuthorizing(true);
        let id: number | null;
        try { id = await service.authorize(signal); }
        finally { setAuthorizing(false); }
        signal.throwIfAborted();
        if (id === null) {
          toneLibrary.refresh();
          return null;
        }
        entry = { tone: await service.tone(id, signal) };
      }
      const { tone } = entry;
      const slot = captureSlot(tone);
      if (slot === undefined) throw new Error("Choose a NAM capture, cabinet IR, or reverb IR.");
      const model = await findToneModel(service, entry, signal);
      return { slot, title: tone.title, tone, model };
    });
  }

  function drop(event: DragEvent<HTMLElement>) {
    event.preventDefault();
    const position = screenToFlowPosition({ x: event.clientX, y: event.clientY });
    const point = { position, edge: cableAt(event) };
    const capture = draggingCapture.current;
    endDrag();
    if (capture && event.dataTransfer.types.includes(CAPTURE_DRAG_TYPE)) {
      addCapture(capture, point);
    } else add(event.dataTransfer.getData(effectMime), point);
  }

  function isConnectionAllowed({ source, target, sourceHandle, targetHandle }: Connection | Edge) {
    return !busy && canConnect(graph, source, target, Number(targetHandle ?? 0), Number(sourceHandle ?? 0));
  }

  function canInsertNode(node: FlowNode, dragged: FlowNode[]) {
    return !endpoint(node.id) && dragged.length <= 1;
  }

  function cableForNode(event: MouseEvent | TouchEvent, node: FlowNode, dragged: FlowNode[]) {
    if (!canInsertNode(node, dragged) || cableDrag?.node !== node.id || !insertionTargets) return null;
    const pointer = "clientX" in event ? event : event.changedTouches[0];
    return pointer ? cableAt(pointer, insertionTargets) : null;
  }

  function remove(nodeIds: Set<string>, edgeIds: Set<string>) {
    if (busy) return;
    const next = removeEffects(graph, nodeIds, edgeIds);
    if (next.nodes.length === graph.nodes.length && next.edges.length === graph.edges.length) return;
    for (const id of nodeIds) interact(id);
    select(null);
    void save(next);
  }

  const actions: GraphActions = {
    engine, state: loadingCapture ? { ...state, busy: true } : state, perform, interact,
    dropEdge, insertionTargets, movingEffect: Boolean(cableDrag && cableDrag.node !== null), starterCatalog, signalNodes,
    update: node => { interact(node.id); void save({ ...graph, nodes: graph.nodes.map(n => n.id === node.id ? node : n) }); },
    sliderValues, setSlider, slidersDisabled: loadingCapture || (state.kind === "browser" && state.busy && sliderValues.size === 0),
    removeNode: id => remove(new Set([id]), new Set()),
    removeEdge: id => remove(new Set(), new Set([id])),
  };
  function endDrag() {
    draggingCapture.current = null;
    setDropEdge(null);
    setCableDrag(null);
  }
  function effectButton(type: string, label: string, group: string) {
    return <button key={type} type="button" draggable={!busy} disabled={busy}
      onClick={() => add(type)} onDragStart={event => {
        event.dataTransfer.setData(effectMime, type);
        event.dataTransfer.effectAllowed = "copy";
        setCableDrag({ node: null });
      }} onDragEnd={endDrag}><span className="palette-icon" aria-hidden="true">{group === "Routing" ? "↗" : group === "Time" ? "∿" : "◇"}</span>
      <span className="palette-label">{label}</span><span className="palette-add" aria-hidden="true">+</span></button>;
  }
  const palette = <aside className="effects-palette" id="effects-panel" aria-labelledby="effects-title">
      <div className="effects-panel-header"><h2 id="effects-title">Effects</h2>
        <button className="effects-close" type="button" aria-label="Close effects panel" onClick={closePalette}>×</button></div>
      <input className="effects-search" type="search" aria-label="Search effects" placeholder="Search effects" value={search}
        onChange={event => setSearch(event.target.value)} />
      <div className="effects-actions">
        <input type="file" ref={namFile} hidden accept=".nam" onChange={event => importCapture(event.currentTarget, NAM_SLOT)} />
        <input type="file" ref={irFile} hidden accept=".wav" onChange={event => importCapture(event.currentTarget, irSlot.current)} />
        <button type="button" disabled={busy} onClick={() => namFile.current?.click()}>Import NAM</button>
        <button type="button" disabled={busy} aria-expanded={chooseIr} aria-controls="ir-import-options"
          onClick={() => setChooseIr(open => !open)}>Import IR</button>
        <button type="button" disabled={busy} onClick={() => addTone()}>TONE3000</button>
        {authorizing && <button type="button" onClick={() => captureRequest.current?.abort()}>Cancel TONE3000</button>}
      </div>
      <div className="effects-actions" id="ir-import-options" role="group" aria-label="Import IR as" hidden={!chooseIr}>
        <button type="button" disabled={busy} onClick={() => pickIr(2)}>Cabinet IR</button>
        <button type="button" disabled={busy} onClick={() => pickIr(3)}>Reverb IR</button>
      </div>
      <div className="palette-groups">
        {toneLibrary.user && <CatalogAccount user={toneLibrary.user} busy={busy} signout={() => void perform(async () => {
          await engine.catalog.signout();
          toneLibrary.refresh();
        })} />}
        {toneLibrary.error && <p className="stage-note" role="status">{toneLibrary.error}{" "}
          <button type="button" onClick={toneLibrary.refresh}>Retry</button></p>}
        <CaptureLibrary query={query} busy={busy} add={addCapture} catalog={starterCatalog} retry={retryStarters}
          catalogTones={toneLibrary.entries} addTone={addTone}
          drag={(choice, event) => {
            draggingCapture.current = choice;
            event.dataTransfer.setData(CAPTURE_DRAG_TYPE, choice.title);
            event.dataTransfer.effectAllowed = "copy";
            setCableDrag({ node: null });
          }} endDrag={endDrag} />
        {paletteGroups.map(group => {
          const entries = effects.filter(effect => effect.group === group && `${group} ${effect.label}`.toLowerCase().includes(query));
          return entries.length > 0 && <section className="palette-group" key={group} data-group={group}>
            <h3>{group}</h3>
            {entries.map(({ type, label }) => effectButton(type, label, group))}
          </section>;
        })}
      </div>
    </aside>;

  return <Workspace palette={palette} paletteOpen={paletteOpen} audio={settings}>
    <Actions.Provider value={actions}>
      <section aria-label="Signal graph" className="graph-canvas" ref={canvas} onDrop={drop} onDragOver={event => {
        if (!event.dataTransfer.types.some(type => type === effectMime || type === CAPTURE_DRAG_TYPE)) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = "copy";
        setDropEdge(cableAt(event));
      }} onDragLeave={event => {
        if (!(event.relatedTarget instanceof globalThis.Node) || !event.currentTarget.contains(event.relatedTarget)) setDropEdge(null);
      }}>
        <ReactFlow nodes={nodes} edges={edges} nodeTypes={nodeTypes} edgeTypes={edgeTypes}
          proOptions={{ hideAttribution: true }} minZoom={.1} maxZoom={2} nodesDraggable={!busy} nodesConnectable={!busy}
          onNodesChange={changeNodes}
          onEdgesChange={changeEdges}
          onBeforeDelete={() => Promise.resolve(!busy)}
          onNodeClick={(_, node) => { interact(node.id); select({ node: node.id }); }}
          onEdgeClick={(_, edge) => { interact(edge.source); interact(edge.target); select({ edge: edge.id }); }}
          onPaneClick={() => select(null)}
          onNodeDragStart={(_, node, dragged) => setCableDrag(canInsertNode(node, dragged) ? { node: node.id } : null)}
          onNodeDrag={(event, node, dragged) => setDropEdge(cableForNode(event, node, dragged))}
          onNodeDragStop={(event, node, dragged) => {
            for (const n of dragged) interact(n.id);
            interact(node.id);
            const updates = new Map(dragged.map(n => [n.id, n.position]));
            updates.set(node.id, node.position);
            const next = graph.nodes.map(n => ({
              ...n, position: updates.get(n.id) ?? layout[n.id],
            }));
            const cable = cableForNode(event, node, dragged);
            endDrag();
            const insertion = cable ? graph.edges.find(edge => edgeId(edge) === cable) : undefined;
            const moved = next.find(n => n.id === node.id);
            if (insertion && moved) {
              const draft = recent.current;
              if (draft && (touchesNode(insertion, draft.id) ||
                graph.edges.some(edge => touchesNode(edge, moved.id) && touchesNode(edge, draft.id)))) interact(draft.id);
              makeCableSpace(moved, next, insertion, moved.position?.y);
            }
            void save({ nodes: next, edges: insertion ? moveEffect(graph.edges, insertion, node.id) : graph.edges });
          }}
          onDelete={({ nodes, edges }) => remove(new Set(nodes.filter(node => !endpoint(node.id)).map(node => node.id)), new Set(edges.map(edge => edge.id)))}
          deleteKeyCode={["Backspace", "Delete"]}
          onConnect={connection => {
            if (isConnectionAllowed(connection)) {
              interact(connection.source);
              interact(connection.target);
              const edge = wire(connection.source, connection.target, Number(connection.targetHandle ?? 0), Number(connection.sourceHandle ?? 0));
              void save({ ...graph, edges: [...graph.edges, edge] });
            }
          }}
          isValidConnection={isConnectionAllowed}>
          <Background gap={25} size={1.4} color="#33413f" />
          <Controls showInteractive={false} fitViewOptions={{ padding: fitPadding, maxZoom: 1, duration: 180 }} />
        </ReactFlow>
      </section>
    </Actions.Provider>
  </Workspace>;
}

export function GraphEditor(props: Parameters<typeof Editor>[0]) {
  return <ReactFlowProvider><Editor {...props} /></ReactFlowProvider>;
}
