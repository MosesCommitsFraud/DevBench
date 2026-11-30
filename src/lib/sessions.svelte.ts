// Sessions in devbenchd (experimental): the list as the daemon reports it, kept current by its
// events, and whether the feature is switched on (per PC, like the theme).
import { listen } from "@tauri-apps/api/event";
import { sessionsApi, type SessionEvent, type SessionInfo, type SessionStatus } from "./api";

const KEY = "devbench.experimental.sessions";

function readEnabled(): boolean {
  try {
    return localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
}

export const sessions = $state({
  enabled: readEnabled(),
  list: [] as SessionInfo[],
  /** The daemon's version once connected; "" before. */
  server: "",
  /** Why the daemon could not be reached; "" when it was. */
  problem: "",
  /** The session whose terminal is open, if any. */
  open: null as number | null,
  /** devbenchd starts at login. */
  autostart: false,
});

export function setSessionsEnabled(on: boolean) {
  sessions.enabled = on;
  try {
    localStorage.setItem(KEY, on ? "1" : "0");
  } catch {
    /* private mode: the choice lasts until the app closes */
  }
  if (on) void connectSessions();
}

let listening = false;

/** Connects to devbenchd (starting it if needed) and loads the list. */
export async function connectSessions() {
  if (!listening) {
    listening = true;
    await listen<SessionEvent>("devbench://sessions", (e) => apply(e.payload));
    await listen("devbench://daemon", () => {
      sessions.server = "";
      sessions.problem = "devbenchd stopped.";
    });
  }
  try {
    sessions.server = await sessionsApi.connect();
    sessions.autostart = await sessionsApi.autostart();
    sessions.list = await sessionsApi.list();
    sessions.problem = "";
  } catch (e) {
    sessions.server = "";
    sessions.problem = (e as { message?: string }).message ?? String(e);
  }
}

function apply(e: SessionEvent) {
  if (e.event === "session.removed") {
    sessions.list = sessions.list.filter((s) => s.id !== e.params.session);
    return;
  }
  const i = sessions.list.findIndex((s) => s.id === e.params.id);
  if (i >= 0) sessions.list[i] = e.params;
  else sessions.list = [...sessions.list, e.params];
}

/** Starts devbenchd at login, or stops doing so. */
export async function setAutostart(on: boolean) {
  sessions.autostart = await sessionsApi.setAutostart(on);
}

export function isLive(status: SessionStatus) {
  return status.state !== "exited" && status.state !== "resumable";
}

/** The status dot: busy while starting or working, "wait" while it needs the user, on when idle. */
export function statusDot(status: SessionStatus): "on" | "busy" | "wait" | "" {
  switch (status.state) {
    case "working":
    case "starting":
      return "busy";
    case "waiting":
      return "wait";
    case "running":
    case "done":
      return "on";
    default:
      return "";
  }
}

/** Sessions that need the user right now. */
export const waitingCount = () => sessions.list.filter((s) => s.status.state === "waiting").length;
export const liveCount = () => sessions.list.filter((s) => isLive(s.status)).length;
