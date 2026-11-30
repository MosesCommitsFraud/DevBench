// Typed wrappers around the Rust commands (src-tauri/src/lib.rs).
import { invoke, type Channel } from "@tauri-apps/api/core";

export type VncMode = "guest" | "host" | "none";

export interface Vm {
  id: string;
  name: string;
  /** Tile colour, e.g. "teal"; empty = from the name. */
  color: string;
  libvirt_name: string;
  libvirt_uri: string;
  guest_address: string;
  guest_ssh_user: string;
  guest_ssh_port: number;
  guest_ssh_key: string;
  vnc_mode: VncMode;
  vnc_host: string;
  vnc_port: number;
  vnc_password: string;
  agent_access: boolean;
  agent_exec: boolean;
}

export interface Machine {
  id: string;
  name: string;
  color: string;
  ssh_host: string;
  ssh_port: number;
  ssh_user: string;
  ssh_key: string;
  jump_host: string;
  mac: string;
  wol_broadcast: string;
  wol_port: number;
  desktop_vnc_port: number;
  desktop_vnc_host: string;
  agent_access: boolean;
  agent_exec: boolean;
  agent_power: boolean;
  vms: Vm[];
}

export interface Config {
  machines: Machine[];
}

export interface VmStatus {
  id: string;
  state: string;
  running: boolean;
  error: string | null;
  vcpus: number;
  memory: number;
  cpu_percent: number | null;
  ip: string;
  /** libvirt starts the VM when the host boots. */
  autostart: boolean;
}

/** Packages being installed right now. */
export interface Updating {
  /** DevBench's update service; false = apt/dpkg on their own (e.g. unattended-upgrades). */
  devbench: boolean;
  process: string;
  /** Latest line of the update log. */
  line: string;
}

export interface MachineStatus {
  online: boolean;
  hostname: string;
  kernel: string;
  uptime_secs: number;
  load: [number, number, number];
  cpus: number;
  cpu_percent: number;
  mem_total: number;
  mem_available: number;
  disk_total: number;
  disk_used: number;
  os: string;
  cpu_model: string;
  iface: string;
  ip: string;
  net_rx_rate: number;
  net_tx_rate: number;
  vms: VmStatus[];
  updating: Updating | null;
}

export interface ForwardInfo {
  id: string;
  machine: string;
  vm: string | null;
  remote_host: string;
  remote_port: number;
  local_port: number;
  connections: number;
  error: string | null;
}

export interface ListenPort {
  port: number;
  host: string;
  process: string;
}

export interface Gpu {
  name: string;
  util: number;
  mem_used: number;
  mem_total: number;
  temp: number | null;
}

export interface GuestStats {
  windows: boolean;
  os: string;
  uptime_secs: number;
  mem_total: number;
  mem_available: number;
  disk_name: string;
  disk_total: number;
  disk_free: number;
  gpu: Gpu | null;
}

export interface ServerPart {
  id: "libvirt" | "power" | "desktop";
  ok: boolean;
  detail: string;
}

export interface ServerCheck {
  parts: ServerPart[];
  updates: number;
  security_updates: number;
  snap_updates: number;
  reboot_required: boolean;
  apt: boolean;
  packages: string[];
  updating: boolean;
  last_update: LastUpdate | null;
}

export interface LastUpdate {
  /** Unix seconds. finished is null while it runs or when it was cut off. */
  started: number | null;
  finished: number | null;
  code: number | null;
  upgraded: number;
  phased: boolean;
  kept_back: boolean;
}

export type SetupStep = "updates" | "update-log" | "libvirt" | "power" | "desktop";

export interface SshHostEntry {
  alias: string;
  host_name: string;
  user: string;
  port: number;
  proxy_jump: string;
}

export interface ActivityEntry {
  time: string;
  tool: string;
  machine: string;
  vm: string;
  summary: string;
  ok: boolean;
  error: string;
}

export interface RunningAgent {
  pid: number;
  client: string;
  started: string;
  seen: number;
  last_tool: string;
  last_target: string;
  calls: number;
}

export type AppError =
  | { kind: "error"; message: string }
  | { kind: "host_key_unknown"; message: string; host: string; port: number; fingerprint: string; key: string }
  | { kind: "host_key_changed"; message: string; host: string; port: number; fingerprint: string };

export function asAppError(e: unknown): AppError {
  if (e && typeof e === "object" && "kind" in e) return e as AppError;
  return { kind: "error", message: String(e) };
}

export const api = {
  getConfig: () => invoke<Config>("get_config"),
  startupError: () => invoke<string | null>("startup_error"),
  saveConfig: (config: Config) => invoke<Config>("save_config", { config }),
  reloadConfig: () => invoke<Config>("reload_config"),
  configPath: () => invoke<string>("config_path"),
  sshConfigHosts: () => invoke<SshHostEntry[]>("ssh_config_hosts"),
  machineStatus: (machineId: string) => invoke<MachineStatus>("machine_status", { machineId }),
  wake: (machineId: string) => invoke<void>("wake", { machineId }),
  power: (machineId: string, action: "poweroff" | "reboot") => invoke<void>("power", { machineId, action }),
  vmAction: (machineId: string, vmId: string, action: "start" | "shutdown" | "reboot" | "destroy") =>
    invoke<void>("vm_action", { machineId, vmId, action }),
  vmAutostart: (machineId: string, vmId: string, enabled: boolean) => invoke<void>("vm_autostart", { machineId, vmId, enabled }),
  listDomains: (machineId: string, uri: string) => invoke<string[]>("list_domains", { machineId, uri }),
  trustHostKey: (host: string, port: number, key: string) => invoke<void>("trust_host_key", { host, port, key }),
  /** A VM's screen, or the machine's own desktop when vmId is null. */
  vncOpen: (machineId: string, vmId: string | null) => invoke<{ url: string; title: string }>("vnc_open", { machineId, vmId }),
  /** A shell, or with `step` the script of a setup step / the updates (machines only). */
  termOpen: (machineId: string, vmId: string | null, cols: number, rows: number, step: SetupStep | null = null) =>
    invoke<{ url: string; title: string }>("term_open", { machineId, vmId, cols, rows, step }),
  serverCheck: (machineId: string) => invoke<ServerCheck>("server_check", { machineId }),
  setupScript: (step: SetupStep) => invoke<string | null>("setup_script", { step }),
  localPlaces: () => invoke<[string, string][]>("local_places"),
  portForwards: () => invoke<ForwardInfo[]>("port_forwards"),
  /** Forwards a port of a machine (or guest) to 127.0.0.1 here; localPort null = same number if free. */
  portForwardOpen: (machineId: string, vmId: string | null, port: number, host: string | null, localPort: number | null) =>
    invoke<ForwardInfo>("port_forward_open", { machineId, vmId, port, host, localPort }),
  portForwardClose: (id: string) => invoke<void>("port_forward_close", { id }),
  listeningPorts: (machineId: string, vmId: string | null) => invoke<ListenPort[]>("listening_ports", { machineId, vmId }),
  guestStats: (machineId: string, vmId: string) => invoke<GuestStats>("guest_stats", { machineId, vmId }),
  /** PNG data URL of a VM's screen, or of the machine's desktop when vmId is null. */
  screenPreview: (machineId: string, vmId: string | null) => invoke<string>("screen_preview", { machineId, vmId }),
  screenPreviewStop: () => invoke<void>("screen_preview_stop"),
  activity: (limit: number) => invoke<ActivityEntry[]>("activity", { limit }),
  runningAgents: () => invoke<RunningAgent[]>("running_agents"),
};

export function newId(): string {
  const b = new Uint8Array(6);
  crypto.getRandomValues(b);
  return Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

export function emptyMachine(): Machine {
  return {
    id: newId(),
    name: "",
    color: "",
    ssh_host: "",
    ssh_port: 0,
    ssh_user: "",
    ssh_key: "",
    jump_host: "",
    mac: "",
    wol_broadcast: "255.255.255.255",
    wol_port: 9,
    desktop_vnc_port: 0,
    desktop_vnc_host: "",
    agent_access: false,
    agent_exec: false,
    agent_power: false,
    vms: [],
  };
}

export function emptyVm(libvirtName = ""): Vm {
  return {
    id: newId(),
    name: libvirtName,
    color: "",
    libvirt_name: libvirtName,
    libvirt_uri: "qemu:///system",
    guest_address: "",
    guest_ssh_user: "",
    guest_ssh_port: 22,
    guest_ssh_key: "",
    vnc_mode: "guest",
    vnc_host: "127.0.0.1",
    vnc_port: 5900,
    vnc_password: "",
    agent_access: false,
    agent_exec: false,
  };
}

export type Location = { kind: "local" } | { kind: "remote"; machine: string; vm: string | null };

export interface FileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified: number;
}

export interface Listing {
  path: string;
  parent: string | null;
  entries: FileEntry[];
  places: string[];
}

export interface Drive {
  path: string;
  label: string;
  total: number;
  free: number;
}

export interface Progress {
  id: string;
  current: string;
  files_done: number;
  bytes_done: number;
  bytes_total: number;
  state: "running" | "done" | "failed" | "cancelled";
  error: string | null;
}

export const files = {
  list: (loc: Location, path: string | null) => invoke<Listing>("fs_list", { loc, path }),
  drives: (loc: Location) => invoke<Drive[]>("fs_drives", { loc }),
  mkdir: (loc: Location, dir: string, name: string) => invoke<void>("fs_mkdir", { loc, dir, name }),
  rename: (loc: Location, dir: string, path: string, name: string) => invoke<void>("fs_rename", { loc, dir, path, name }),
  remove: (loc: Location, paths: string[]) => invoke<void>("fs_delete", { loc, paths }),
  copy: (id: string, from: Location, sources: string[], to: Location, dest: string, moveFiles: boolean) =>
    invoke<void>("fs_copy", { id, from, sources, to, dest, moveFiles }),
  cancel: (id: string) => invoke<void>("fs_cancel", { id }),
};

// Sessions in devbenchd (experimental), see crates/devbench-proto.

export type SessionId = number;
export type Runner = "direct" | "claude_sandbox";
export type SessionStatus =
  | { state: "starting" | "running" | "working" | "waiting" | "done" | "resumable" }
  | { state: "exited"; code: number | null };
export type SessionKind = { kind: "shell"; argv: string[] } | { kind: "claude"; claude_session: string };

export interface SessionInfo {
  id: SessionId;
  title: string;
  cwd: string;
  kind: SessionKind;
  runner: Runner;
  status: SessionStatus;
  cols: number;
  rows: number;
  created: number;
}

export interface CreateSession {
  cwd: string;
  kind: { kind: "shell"; argv?: string[] } | { kind: "claude"; prompt?: string | null };
  runner: Runner;
  title: string | null;
  cols: number;
  rows: number;
  confirmed_direct: boolean;
}

export type SessionEvent =
  | { event: "session.created" | "session.updated"; params: SessionInfo }
  | { event: "session.removed"; params: { session: SessionId } };

export const sessionsApi = {
  connect: () => invoke<string>("sessions_connect"),
  list: () => invoke<SessionInfo[]>("sessions_list"),
  create: (request: CreateSession) => invoke<SessionInfo>("session_create", { request }),
  resume: (id: SessionId) => invoke<SessionInfo>("session_resume", { id }),
  kill: (id: SessionId) => invoke<void>("session_kill", { id }),
  remove: (id: SessionId) => invoke<void>("session_remove", { id }),
  attach: (id: SessionId, cols: number, rows: number, channel: Channel<ArrayBuffer>) =>
    invoke<SessionInfo>("session_attach", { id, cols, rows, channel }),
  detach: (id: SessionId) => invoke<void>("session_detach", { id }),
  input: (id: SessionId, data: number[]) => invoke<void>("session_input", { id, data }),
  resize: (id: SessionId, cols: number, rows: number) => invoke<void>("session_resize", { id, cols, rows }),
  autostart: () => invoke<boolean>("autostart_get"),
  setAutostart: (on: boolean) => invoke<boolean>("autostart_set", { on }),
};
