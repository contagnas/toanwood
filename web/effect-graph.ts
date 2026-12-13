import type { EffectEdge, EffectGraph, EffectNode, Slot } from "./types.ts";

export const INPUT = "__input__";
export const OUTPUT = "__output__";
export const NAM_SLOT = 1;

type Parameter = { key: string; label: string; min: number; max: number; step: number; value: number; unit?: string };
export type PortDirection = "input" | "output";
type PortLabels = readonly (string | null)[];
type Effect = {
  type: string; label: string; group: string; slot?: Slot; controls?: Parameter[];
  ports?: Partial<Record<PortDirection, PortLabels>>;
  switchPort?: PortDirection;
};

const singlePort = [null] as const;
const abPorts = ["A", "B"] as const;

const feedback: Parameter = { key: "feedback", label: "Feedback", min: 0, max: .9, step: .01, value: .3 };
const modRate: Parameter = { key: "rate", label: "Rate", min: .01, max: 10, step: .01, value: .5, unit: "Hz" };
const mix: Parameter = { key: "mix", label: "Wet mix", min: 0, max: 1, step: .01, value: .3 };

export const effects: Effect[] = [
  { type: "cab_ir", label: "Cabinet IR", group: "Captures", slot: 2 },
  { type: "reverb_ir", label: "Reverb IR", group: "Captures", slot: 3,
    controls: [{ key: "mix", label: "Wet mix", min: 0, max: 1, step: .01, value: .22 }] },
  { type: "gain", label: "Gain", group: "Dynamics",
    controls: [{ key: "gainDb", label: "Gain", min: -36, max: 24, step: .5, value: 0, unit: "dB" }] },
  { type: "soft_clip", label: "Overdrive", group: "Dynamics",
    controls: [{ key: "driveDb", label: "Drive", min: 0, max: 24, step: .5, value: 12, unit: "dB" },
      { key: "gainDb", label: "Output gain", min: -36, max: 12, step: .5, value: -8, unit: "dB" }] },
  { type: "compressor_vca", label: "Compressor", group: "Dynamics",
    controls: [{ key: "threshold", label: "Threshold", min: -60, max: 0, step: .5, value: -20, unit: "dB" },
      { key: "ratio", label: "Ratio", min: 1, max: 20, step: .1, value: 3 }] },
  { type: "dynamics_gate", label: "Noise Gate", group: "Dynamics",
    controls: [{ key: "thresholdDb", label: "Threshold", min: -90, max: 0, step: .5, value: -60, unit: "dB" }] },
  { type: "filter_cut", label: "Cut Filter", group: "Tone",
    controls: [{ key: "hz", label: "Cutoff", min: 20, max: 18000, step: 5, value: 5000, unit: "Hz" }] },
  { type: "eq_parametric", label: "EQ", group: "Tone",
    controls: [
      { key: "lowGain", label: "Low", min: -24, max: 24, step: .5, value: 0, unit: "dB" },
      { key: "lowMidGain", label: "Low mid", min: -24, max: 24, step: .5, value: 0, unit: "dB" },
      { key: "highMidGain", label: "High mid", min: -24, max: 24, step: .5, value: 0, unit: "dB" },
      { key: "highGain", label: "High", min: -24, max: 24, step: .5, value: 0, unit: "dB" },
    ] },
  { type: "delay_digital", label: "Delay", group: "Time", controls: [
    { key: "timeMs", label: "Time", min: 1, max: 3900, step: 1, value: 300, unit: "ms" }, feedback, mix,
  ] },
  { type: "chorus", label: "Chorus", group: "Time", controls: [modRate, mix] },
  { type: "phaser", label: "Phaser", group: "Time", controls: [modRate, feedback, { ...mix, value: .5 }] },
  { type: "pitch_shift", label: "Pitch Shifter", group: "Time", controls: [
    { key: "semitones", label: "Semitones", min: -12, max: 12, step: 1, value: 0 },
    { key: "octaves", label: "Octaves", min: -2, max: 2, step: 1, value: 0 },
    { ...mix, value: 1 },
  ] },
  { type: "reverb_room", label: "Room Reverb", group: "Time",
    controls: [{ key: "decay", label: "Decay", min: 0, max: 1, step: .01, value: .5 }, { ...mix, value: .22 }] },
  { type: "splitter", label: "Split", group: "Routing" },
  { type: "ab_select", label: "A/B Pedal", group: "Routing", ports: { input: abPorts, output: ["Output"] }, switchPort: "input" },
  { type: "mixer", label: "Mixer", group: "Routing", ports: { input: [null, null, null, null] },
    controls: [{ key: "masterLevel", label: "Level", min: -36, max: 12, step: .5, value: 0, unit: "dB" }] },
];
const nam: Effect = { type: "nam", label: "NAM capture", group: "NAM tones", slot: NAM_SLOT };
const abOutputSwitch: Effect = {
  type: "ab_switch", label: "A/B Output Switch", group: "Routing", ports: { output: abPorts }, switchPort: "output",
};

export function definition(node: EffectNode) {
  if (node.type === abOutputSwitch.type) return abOutputSwitch;
  return node.type === nam.type ? nam : effects.find(effect => effect.type === node.type);
}

export function ports(node: EffectNode, direction: PortDirection): PortLabels {
  if ((direction === "input" && node.id === INPUT) || (direction === "output" && node.id === OUTPUT)) return [];
  return definition(node)?.ports?.[direction] ?? singlePort;
}

export function makeEffect(type: string, id: string, x: number, y: number): EffectNode | undefined {
  const effect = type === nam.type ? nam : effects.find(effect => effect.type === type);
  if (!effect) return undefined;
  return {
    id, type, label: effect.label, enabled: true, position: { x, y },
    params: Object.fromEntries((effect.controls ?? []).map(control => [control.key, control.value])),
  };
}

export function wire(from: string, to: string, toPort = 0, fromPort = 0): EffectEdge {
  return { from, to, fromPort, toPort, gain: 1 };
}

export function edgeId({ from, to, fromPort, toPort }: EffectEdge) {
  return JSON.stringify([from, to, fromPort, toPort]);
}

export function touchesNode(edge: EffectEdge, id: string) {
  return edge.from === id || edge.to === id;
}

function bypassNode(edges: EffectEdge[], id: string) {
  const incoming = edges.filter(edge => edge.to === id);
  const outgoing = edges.filter(edge => edge.from === id);
  const remaining = edges.filter(edge => !touchesNode(edge, id));
  for (const input of incoming) {
    for (const output of outgoing) {
      const edge = { ...output, from: input.from, fromPort: input.fromPort,
        gain: Math.max(-16, Math.min(16, input.gain * output.gain)) };
      if (!remaining.some(other => edgeId(other) === edgeId(edge))) remaining.push(edge);
    }
  }
  return remaining;
}

export function splitCable(edges: EffectEdge[], insertion: EffectEdge, id: string) {
  return edges.flatMap(edge => edge !== insertion ? [edge] : [
    wire(edge.from, id, 0, edge.fromPort),
    { ...wire(id, edge.to, edge.toPort), gain: edge.gain },
  ]);
}

export function moveEffect(edges: EffectEdge[], insertion: EffectEdge, id: string) {
  if (id === INPUT || id === OUTPUT || touchesNode(insertion, id) || !edges.includes(insertion)) return edges;
  return splitCable(bypassNode(edges, id), insertion, id);
}

export function removeEffects(graph: EffectGraph, ids: ReadonlySet<string>, cables: ReadonlySet<string>): EffectGraph {
  const idsToRemove = new Set(graph.nodes.filter(node => node.id !== INPUT && node.id !== OUTPUT && ids.has(node.id)).map(node => node.id));
  // React Flow includes the removed nodes' cables in the delete event.
  let edges = graph.edges.filter(edge => idsToRemove.has(edge.from) || idsToRemove.has(edge.to) || !cables.has(edgeId(edge)));
  for (const id of idsToRemove) edges = bypassNode(edges, id);
  return { nodes: graph.nodes.filter(node => !idsToRemove.has(node.id)), edges };
}

export function signalPath(graph: EffectGraph) {
  function reachable(start: string, from: "from" | "to", to: "from" | "to") {
    const visited = new Set([start]);
    for (const id of visited) {
      for (const edge of graph.edges) if (edge[from] === id) visited.add(edge[to]);
    }
    return visited;
  }
  const downstream = reachable(OUTPUT, "to", "from");
  return new Set([...reachable(INPUT, "from", "to")].filter(id => downstream.has(id)));
}

export function directGraph(): EffectGraph {
  return {
    nodes: [
      { id: INPUT, type: "input", label: "Guitar input", enabled: true, params: {} },
      { id: OUTPUT, type: "output", label: "Audio output", enabled: true, params: {} },
    ],
    edges: [wire(INPUT, OUTPUT)],
  };
}

export function audioGraphKey(graph: EffectGraph) {
  return JSON.stringify([graph.edges, graph.nodes.map(({ id, type, enabled, params }) => [id, type, enabled, params])]);
}

export function canConnect(graph: EffectGraph, source: string, target: string, toPort: number, fromPort = 0) {
  const from = graph.nodes.find(node => node.id === source);
  const to = graph.nodes.find(node => node.id === target);
  if (!from || !to || source === target ||
    !Number.isInteger(fromPort) || fromPort < 0 || fromPort >= ports(from, "output").length ||
    !Number.isInteger(toPort) || toPort < 0 || toPort >= ports(to, "input").length ||
    graph.edges.some(edge => edge.from === source && edge.to === target && edge.toPort === toPort && edge.fromPort === fromPort)) return false;
  const visited = new Set<string>();
  const next = [target];
  while (next.length) {
    const node = next.pop();
    if (node === source) return false;
    if (node === undefined || visited.has(node)) continue;
    visited.add(node);
    for (const edge of graph.edges) if (edge.from === node) next.push(edge.to);
  }
  return true;
}
