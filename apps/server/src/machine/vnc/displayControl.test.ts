import { describe, expect, it } from "@effect/vitest";

import { AGENT_ACTIVITY_MS, DisplayControl, USER_CONTROL_LEASE_MS } from "./displayControl.ts";

describe("DisplayControl", () => {
  it("gives control to one viewer until it hands it back or stops asking", () => {
    const control = new DisplayControl();
    expect(control.controller("vm", 0)).toEqual({ kind: "none" });
    control.take("vm", "a", 0);
    expect(control.controller("vm", 1)).toEqual({ kind: "user", viewerId: "a" });
    expect(control.agentMayAct("vm", 1)).toBe(false);
    expect(control.renew("vm", "b", 1)).toBe(false);
    expect(control.renew("vm", "a", USER_CONTROL_LEASE_MS - 1)).toBe(true);
    expect(control.agentMayAct("vm", USER_CONTROL_LEASE_MS + 10)).toBe(false);
    // A closed tab stops renewing, and its lease runs out.
    expect(control.agentMayAct("vm", 2 * USER_CONTROL_LEASE_MS)).toBe(true);
    control.take("vm", "b", 0);
    control.release("vm", "a");
    expect(control.controller("vm", 1)).toEqual({ kind: "user", viewerId: "b" });
    control.release("vm", "b");
    expect(control.controller("vm", 1)).toEqual({ kind: "none" });
  });

  it("shows an agent as driving for a while after it acted, below a viewer's control", () => {
    const control = new DisplayControl();
    control.agentActed("vm", "thread-1", 0);
    expect(control.controller("vm", 1)).toEqual({ kind: "agent", threadId: "thread-1" });
    control.take("vm", "a", 1);
    expect(control.controller("vm", 2)).toEqual({ kind: "user", viewerId: "a" });
    control.release("vm", "a");
    expect(control.controller("vm", AGENT_ACTIVITY_MS + 1)).toEqual({ kind: "none" });
  });
});
