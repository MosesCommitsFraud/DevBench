import type { MachineStatus } from "@devbench/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  foundVmDrafts,
  machineDraft,
  machineFromDraft,
  machineState,
  newLocalModelDraft,
  newMachineDraft,
  newVmDraft,
  uniqueId,
  upsertMachine,
} from "./machinesSettings.logic";

describe("machine drafts", () => {
  it("builds a machine with readable ids and leaves empty optional fields out", () => {
    const result = machineFromDraft(
      {
        ...newMachineDraft(),
        label: "Home server",
        target: "admin@192.0.2.10",
        port: " 2222 ",
        mac: "00:00:5E:00:53:01",
        vms: [
          {
            ...newVmDraft("a"),
            label: "Windows 11",
            domain: "win11",
            guestOs: "windows",
            address: "192.0.2.20",
          },
          { ...newVmDraft("b"), label: "Windows 11", domain: "win11-copy" },
        ],
        agentAccess: { see: true, exec: false, power: false, control: false },
      },
      ["home-server"],
    );
    expect(result).toEqual({
      ok: true,
      machine: {
        id: "home-server-2",
        label: "Home server",
        ssh: { target: "admin@192.0.2.10", port: 2222 },
        wakeOnLan: { mac: "00:00:5E:00:53:01" },
        vms: [
          {
            id: "windows-11",
            label: "Windows 11",
            domain: "win11",
            guest: { os: "windows", address: "192.0.2.20" },
          },
          { id: "windows-11-2", label: "Windows 11", domain: "win11-copy" },
        ],
        agentAccess: { see: true, exec: false, power: false, control: false },
      },
    });
  });

  it("offers the VMs a check found that are not listed yet", () => {
    const status: MachineStatus = {
      machineId: "lab",
      checkedAt: 0,
      reachability: "online",
      vms: [
        { domain: "win11", state: "running" },
        { domain: "debian", state: "shut-off" },
      ],
    };
    const draft = { ...newMachineDraft(), vms: [{ ...newVmDraft("a"), domain: "win11" }] };
    expect(foundVmDrafts(draft, status).map((vm) => vm.domain)).toEqual(["debian"]);
  });

  it("keeps a saved VNC password unless a new one is typed or it is cleared", () => {
    const saved = machineFromDraft(
      {
        ...newMachineDraft(),
        label: "Lab",
        target: "lab",
        vms: [
          {
            ...newVmDraft("a"),
            domain: "win11",
            displayMode: "guest",
            displayHost: " 192.0.2.20 ",
            displayPort: "5901",
            displayPassword: { kind: "new", value: "secret" },
          },
        ],
      },
      [],
    );
    if (!saved.ok) throw new Error(saved.message);
    expect(saved.machine.vms[0]?.display).toEqual({
      mode: "guest",
      host: "192.0.2.20",
      port: 5901,
      password: "secret",
    });
    // The server sends a saved password redacted; Save sends that marker back to keep it.
    const redacted = {
      ...saved.machine,
      vms: [
        { ...saved.machine.vms[0]!, display: { mode: "libvirt" as const, password: "••••••" } },
      ],
    };
    const draft = machineDraft(redacted);
    expect(draft.vms[0]?.displayPassword).toEqual({ kind: "saved" });
    const kept = machineFromDraft(draft, []);
    expect(kept.ok && kept.machine.vms[0]?.display).toEqual({
      mode: "libvirt",
      password: "••••••",
    });
    const cleared = machineFromDraft(
      { ...draft, vms: [{ ...draft.vms[0]!, displayPassword: { kind: "none" } }] },
      [],
    );
    expect(cleared.ok && cleared.machine.vms[0]?.display?.password).toBe("");
    const removed = machineFromDraft(
      { ...draft, vms: [{ ...draft.vms[0]!, displayMode: "" }] },
      [],
    );
    expect(removed.ok && removed.machine.vms[0]?.display).toBeUndefined();
    const badHost = machineFromDraft(
      { ...draft, vms: [{ ...draft.vms[0]!, displayHost: "-oProxyCommand=x" }] },
      [],
    );
    expect(badHost.ok).toBe(false);
  });

  it("round-trips a saved machine and keeps its ids when renamed", () => {
    const saved = machineFromDraft(
      {
        ...newMachineDraft(),
        label: "Lab",
        target: "lab",
        vms: [{ ...newVmDraft("a"), domain: "vm1" }],
      },
      [],
    );
    if (!saved.ok) throw new Error(saved.message);
    const renamed = machineFromDraft({ ...machineDraft(saved.machine), label: "Lab 2" }, []);
    expect(renamed.ok && renamed.machine).toEqual({ ...saved.machine, label: "Lab 2" });
    expect(
      upsertMachine([saved.machine], renamed.ok ? renamed.machine : saved.machine),
    ).toHaveLength(1);
  });

  it("builds local models with ids from their names and round-trips them", () => {
    const model = {
      ...newLocalModelDraft("a"),
      label: "Example Model",
      startCommand: "ai start example-model --json",
      stopCommand: "ai stop --json",
    };
    const saved = machineFromDraft(
      {
        ...newMachineDraft(),
        label: "Lab",
        target: "lab",
        localModels: [model, { ...model, key: "b", port: " 9000 ", healthPath: "/health" }],
      },
      [],
    );
    if (!saved.ok) throw new Error(saved.message);
    expect(saved.machine.localModels).toEqual([
      {
        id: "example-model",
        label: "Example Model",
        startCommand: "ai start example-model --json",
        stopCommand: "ai stop --json",
      },
      {
        id: "example-model-2",
        label: "Example Model",
        startCommand: "ai start example-model --json",
        stopCommand: "ai stop --json",
        port: 9000,
        healthPath: "/health",
      },
    ]);
    const again = machineFromDraft(machineDraft(saved.machine), []);
    expect(again.ok && again.machine).toEqual(saved.machine);
    const missing = machineFromDraft(
      { ...newMachineDraft(), target: "lab", localModels: [{ ...model, stopCommand: "" }] },
      [],
    );
    expect(missing.ok).toBe(false);
  });

  it("refuses a draft the settings would reject, and says why", () => {
    const result = machineFromDraft(
      { ...newMachineDraft(), label: "Lab", target: "lab", mac: "00:00:5E" },
      [],
    );
    expect(result.ok).toBe(false);
    expect(!result.ok && result.message).toContain("MAC address");
    expect(machineFromDraft({ ...newMachineDraft(), target: "lab", port: "ssh" }, []).ok).toBe(
      false,
    );
  });

  it("makes ids from names", () => {
    expect(uniqueId("Büro Server!", [], "machine")).toBe("buro-server");
    expect(uniqueId("", [], "machine")).toBe("machine");
    expect(uniqueId("lab", ["lab", "lab-2"], "machine")).toBe("lab-3");
  });
});

describe("machineState", () => {
  const status = (reachability: MachineStatus["reachability"]): MachineStatus => ({
    machineId: "lab",
    checkedAt: 0,
    reachability,
    vms: [],
  });
  it("calls an unanswered machine asleep only when it can be woken", () => {
    expect(machineState(null, true)).toBe("unknown");
    expect(machineState(status("online"), true)).toBe("online");
    expect(machineState(status("offline"), true)).toBe("asleep");
    expect(machineState(status("offline"), false)).toBe("offline");
    expect(machineState(status("error"), true)).toBe("error");
  });
});
