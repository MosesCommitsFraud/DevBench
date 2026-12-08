import type { MachineConfig, MachineLocalModelConfig } from "@devbench/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  commandFailure,
  gpuSharing,
  localModelScript,
  parseHostdevs,
  parseLspci,
  parseModelHealth,
  readyModels,
} from "./localModels.ts";

const LSPCI = [
  "0000:00:02.0 VGA compatible controller [0300]: Example Corp Integrated Graphics [8086:a780] (rev 04)",
  "\tSubsystem: Example Corp Device [1234:0001]",
  "\tKernel driver in use: i915",
  "\tKernel modules: i915",
  "0000:01:00.0 VGA compatible controller [0300]: Example GPU Corp Model X [10de:2684] (rev a1)",
  "\tSubsystem: Example Board Co Device [1234:0002]",
  "\tKernel driver in use: vfio-pci",
  "\tKernel modules: nouveau, nvidia_drm, nvidia",
  "0000:01:00.1 Audio device [0403]: Example GPU Corp HD Audio [10de:22ba] (rev a1)",
  "\tKernel driver in use: vfio-pci",
]
  .map((line) => `pci|${line}`)
  .join("\n");

const hostdev = (domain: string, lines: ReadonlyArray<string>) =>
  lines.map((line) => `hostdev|${domain}|${line}`).join("\n");

const GPU_VM = hostdev("win11", [
  "    <hostdev mode='subsystem' type='pci' managed='yes'>",
  "      <driver name='vfio'/>",
  "      <source>",
  "        <address domain='0x0000' bus='0x01' slot='0x00' function='0x0'/>",
  "      </source>",
  "      <address type='pci' domain='0x0000' bus='0x06' slot='0x00' function='0x0'/>",
  "    </hostdev>",
  "    <hostdev mode='subsystem' type='pci' managed='yes'>",
  "      <source>",
  "        <address domain='0x0000' bus='0x01' slot='0x00' function='0x1'/>",
  "      </source>",
  "    </hostdev>",
]);

const USB_VM = hostdev("linux", [
  "    <hostdev mode='subsystem' type='usb' managed='yes'>",
  "      <source>",
  "        <vendor id='0x1234'/>",
  "        <product id='0x5678'/>",
  "      </source>",
  "    </hostdev>",
]);

describe("PCI devices", () => {
  it("reads addresses, classes, names and drivers from lspci -Dnnk", () => {
    expect(parseLspci(LSPCI)).toEqual([
      {
        address: "0000:00:02.0",
        classCode: "0300",
        name: "Example Corp Integrated Graphics",
        driver: "i915",
      },
      {
        address: "0000:01:00.0",
        classCode: "0300",
        name: "Example GPU Corp Model X",
        driver: "vfio-pci",
      },
      {
        address: "0000:01:00.1",
        classCode: "0403",
        name: "Example GPU Corp HD Audio",
        driver: "vfio-pci",
      },
    ]);
  });

  it("reads the host addresses a domain passes through, not the guest's", () => {
    const hostdevs = parseHostdevs(`${GPU_VM}\n${USB_VM}`);
    expect([...hostdevs.keys()]).toEqual(["win11"]);
    expect([...hostdevs.get("win11")!]).toEqual(["0000:01:00.0", "0000:01:00.1"]);
  });

  it("finds the GPU a VM passes through and whether that VM holds it", () => {
    const running = gpuSharing(`${LSPCI}\n${GPU_VM}\n${USB_VM}`, [
      { domain: "win11", state: "running" },
      { domain: "linux", state: "running" },
    ]);
    expect(running.sharedGpus).toEqual([
      {
        address: "0000:01:00.0",
        name: "Example GPU Corp Model X",
        driver: "vfio-pci",
        domain: "win11",
      },
    ]);
    expect([...running.gpuDomains]).toEqual(["win11"]);

    const off = gpuSharing(`${LSPCI.replaceAll("vfio-pci", "nvidia")}\n${GPU_VM}`, [
      { domain: "win11", state: "shut-off" },
    ]);
    expect(off.sharedGpus).toEqual([
      { address: "0000:01:00.0", name: "Example GPU Corp Model X", driver: "nvidia" },
    ]);
  });

  it("shares nothing when no VM passes a display device through", () => {
    expect(gpuSharing(`${LSPCI}\n${USB_VM}`, [{ domain: "linux", state: "running" }])).toEqual({
      sharedGpus: [],
      gpuDomains: new Set(),
    });
  });
});

const model = (id: string, port?: number): MachineLocalModelConfig => ({
  id,
  label: id,
  startCommand: `start ${id}`,
  stopCommand: "stop",
  ...(port === undefined ? {} : { port }),
});

describe("model health", () => {
  it("checks each model's API only for a machine that has local models", () => {
    const machine: MachineConfig = {
      id: "server",
      label: "Server",
      ssh: { target: "server" },
      vms: [],
      agentAccess: { see: false, exec: false, power: false, control: false },
    };
    expect(localModelScript(machine)).toEqual([]);
    const script = localModelScript({
      ...machine,
      localModels: [{ ...model("small", 8081), healthPath: "/health" }],
    }).join("\n");
    expect(script).toContain("lspci -Dnnk");
    expect(script).toContain("'http://127.0.0.1:8081/health'");
    expect(script).toContain('echo "model|small|ok"');
  });

  it("gives a port's answer to one model: the one started last, else the first", () => {
    const models = [model("a"), model("b"), model("c", 9000)];
    const health = parseModelHealth("model|a|ok\nmodel|b|ok\nmodel|c|down\nnoise\n");
    expect(readyModels(models, health, undefined)).toEqual([
      { id: "a", ready: true },
      { id: "b", ready: false },
      { id: "c", ready: false },
    ]);
    expect(readyModels(models, health, "b").map((entry) => entry.ready)).toEqual([
      false,
      true,
      false,
    ]);
  });
});

describe("command failures", () => {
  const failure = (stdout: string, stderr: string, exitCode: number | null = 2) =>
    commandFailure({ stdout, stderr, exitCode, timeoutMins: 60 });

  it("prefers the message of a JSON answer", () => {
    expect(
      failure('progress\n{"ok":false,"error":"gpu_in_vm","message":"The GPU is in a VM."}\n', "x"),
    ).toBe("The GPU is in a VM.");
  });

  it("falls back to stderr, stdout and the exit code", () => {
    expect(failure("out", "line 1\nport 8080 is busy\n")).toBe("line 1\nport 8080 is busy");
    expect(failure("only stdout\n", "")).toBe("only stdout");
    expect(failure("", "", 3)).toBe("It exited with code 3.");
    expect(failure("", "", null)).toBe("It did not finish within 60 minutes.");
  });
});
