import type { MachineDisplayController } from "@devbench/contracts";

/** A viewer keeps control while it keeps asking for frames; a closed tab lets go on its own. */
export const USER_CONTROL_LEASE_MS = 15_000;
/** An agent shows as driving for this long after its last action. */
export const AGENT_ACTIVITY_MS = 10_000;

/**
 * Who drives each display. One viewer at a time holds control after Take control; while it
 * does, agents' input is refused, and the viewers see when an agent last acted.
 */
export class DisplayControl {
  readonly #users = new Map<string, { viewerId: string; until: number }>();
  readonly #agents = new Map<string, { threadId: string; until: number }>();

  controller(key: string, now: number): MachineDisplayController {
    const user = this.#users.get(key);
    if (user !== undefined && user.until > now) return { kind: "user", viewerId: user.viewerId };
    const agent = this.#agents.get(key);
    if (agent !== undefined && agent.until > now)
      return { kind: "agent", threadId: agent.threadId };
    return { kind: "none" };
  }

  take(key: string, viewerId: string, now: number): void {
    this.#users.set(key, { viewerId, until: now + USER_CONTROL_LEASE_MS });
  }

  /** Hands control back; only the viewer holding it can. */
  release(key: string, viewerId: string): void {
    if (this.#users.get(key)?.viewerId === viewerId) this.#users.delete(key);
  }

  /** Extends the lease of the viewer holding control; true when `viewerId` holds it. */
  renew(key: string, viewerId: string, now: number): boolean {
    const user = this.#users.get(key);
    if (user === undefined || user.viewerId !== viewerId || user.until <= now) return false;
    user.until = now + USER_CONTROL_LEASE_MS;
    return true;
  }

  /** Whether an agent may act now: not while a viewer holds control. */
  agentMayAct(key: string, now: number): boolean {
    return this.controller(key, now).kind !== "user";
  }

  agentActed(key: string, threadId: string, now: number): void {
    this.#agents.set(key, { threadId, until: now + AGENT_ACTIVITY_MS });
  }
}
