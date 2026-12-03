import type { MachineConfig } from "@devbench/contracts";
import { describe, expect, it } from "@effect/vitest";

import { workOnNote } from "./workOnNote.ts";

const machine: MachineConfig = {
  id: "server",
  label: "Server",
  ssh: { target: "admin@192.0.2.10" },
  vms: [
    { id: "win", label: "Windows", domain: "win11", guest: { os: "windows" } },
    { id: "bare", label: "Bare", domain: "bare" },
  ],
  agentAccess: { see: true, exec: true, power: true, control: true },
};

describe("workOnNote", () => {
  it("says nothing for a thread that never left this computer, and sends it back when chosen", () => {
    expect(workOnNote(undefined, [machine])).toBeNull();
    expect(workOnNote(null, [machine])).toContain("this computer again");
  });

  it("names the machine or VM by the ids the tools take", () => {
    expect(workOnNote({ machineId: "server" }, [machine])).toContain("machineId server)");
    const note = workOnNote({ machineId: "server", vmId: "win" }, [machine]);
    expect(note).toContain("machineId server, vmId win");
    expect(note).toContain("vm_action");
  });

  it("tells the agent to stop when the choice cannot be used", () => {
    const stopped = [
      workOnNote({ machineId: "gone" }, [machine]),
      workOnNote({ machineId: "server", vmId: "gone" }, [machine]),
      workOnNote({ machineId: "server", vmId: "bare" }, [machine]),
      workOnNote({ machineId: "server" }, [
        { ...machine, agentAccess: { ...machine.agentAccess, exec: false } },
      ]),
    ];
    for (const note of stopped) expect(note).toContain("Tell them and stop");
  });
});
