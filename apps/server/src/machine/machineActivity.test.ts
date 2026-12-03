import type { MachineConfig, MachineStatus } from "@devbench/contracts";
import { describe, expect, it } from "@effect/vitest";

import { machineActivity, settleMachine, settleVm, vmActivity } from "./machineActivity.ts";

const vm: MachineConfig["vms"][number] = {
  id: "win",
  label: "Windows",
  domain: "win11",
  guest: { os: "windows" },
};

const status = (
  checkedAt: number,
  reachability: MachineStatus["reachability"],
  more: Partial<MachineStatus> = {},
): MachineStatus => ({ machineId: "server", checkedAt, reachability, vms: [], ...more });

const host = (uptimeSecs: number) => ({ host: { hostname: "server", os: "Ubuntu", uptimeSecs } });

const vmStatus = (state: "running" | "shut-off", guestAnswered?: boolean) => ({
  vms: [
    {
      domain: "win11",
      vmId: "win",
      state,
      ...(guestAnswered === undefined ? {} : { guestAnswered }),
    },
  ],
});

describe("settleMachine", () => {
  it("ends starting when it answers and stopping when it no longer does", () => {
    const starting = machineActivity("starting", 1000);
    expect(settleMachine(starting, status(2000, "offline"))).toBe(starting);
    expect(settleMachine(starting, status(2000, "online"))).toBeUndefined();
    const stopping = machineActivity("stopping", 1000);
    expect(settleMachine(stopping, status(2000, "online"))).toBe(stopping);
    expect(settleMachine(stopping, status(500, "offline"))).toBe(stopping);
    expect(settleMachine(stopping, status(2000, "offline"))).toBeUndefined();
  });

  it("ends restarting only once it has booted again", () => {
    const restarting = machineActivity("restarting", 0);
    expect(settleMachine(restarting, status(20_000, "online", host(5000)))).toBe(restarting);
    expect(settleMachine(restarting, status(40_000, "offline"))).toBe(restarting);
    expect(settleMachine(restarting, status(60_000, "online", host(12)))).toBeUndefined();
  });

  it("gives up after a while", () => {
    expect(
      settleMachine(machineActivity("starting", 0), status(600_000, "offline")),
    ).toBeUndefined();
  });
});

describe("settleVm", () => {
  it("counts a VM as started once its guest answers", () => {
    const starting = vmActivity("starting", 0);
    expect(settleVm(starting, status(1, "online", vmStatus("running", false)), vm)).toBe(starting);
    expect(settleVm(starting, status(1, "online", vmStatus("running", true)), vm)).toBeUndefined();
    const { guest: _, ...noGuest } = vm;
    expect(settleVm(starting, status(1, "online", vmStatus("running")), noGuest)).toBeUndefined();
  });

  it("ends stopping when it is off or its machine is", () => {
    const stopping = vmActivity("stopping", 0);
    expect(settleVm(stopping, status(1, "online", vmStatus("running", true)), vm)).toBe(stopping);
    expect(settleVm(stopping, status(1, "online", vmStatus("shut-off")), vm)).toBeUndefined();
    expect(settleVm(stopping, status(1, "offline"), vm)).toBeUndefined();
  });

  it("ends restarting when the guest answers again after going away", () => {
    const restarting = vmActivity("restarting", 0);
    expect(settleVm(restarting, status(1, "online", vmStatus("running", true)), vm)).toBe(
      restarting,
    );
    const down = settleVm(restarting, status(2, "online", vmStatus("running", false)), vm);
    expect(down?.wentDown).toBe(true);
    expect(settleVm(down!, status(3, "online", vmStatus("running", true)), vm)).toBeUndefined();
  });
});
