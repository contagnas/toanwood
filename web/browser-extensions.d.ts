// Browser APIs that are not in TypeScript's current DOM declarations.
interface AudioContextOptions {
  renderSizeHint?: number;
  sinkId?: string | { type: "none" };
}
interface AudioContext {
  readonly renderQuantumSize?: number;
  readonly sinkId?: string | { type: "none" };
  setSinkId(sinkId: string): Promise<void>;
}
interface MediaTrackSettings {
  latency?: number;
}
interface MediaTrackConstraints {
  latency?: ConstrainDouble;
}
interface AudioParamMap {
  get(name: string): AudioParam | undefined;
}
interface RequestInit {
  targetAddressSpace?: "loopback";
}
interface Permissions {
  query(permissionDesc: { name: "loopback-network" | "microphone" }): Promise<PermissionStatus>;
}
interface Navigator {
  readonly userAgentData?: { platform: string; mobile: boolean };
}
