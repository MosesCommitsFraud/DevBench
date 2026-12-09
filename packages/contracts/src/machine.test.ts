import * as Schema from "effect/Schema";
import { describe, expect, it } from "@effect/vitest";

import {
  MachineConfig,
  MachineConfigs,
  type MachineStatus,
  MachineToolActInput,
  MachineVmDisplayConfig,
  gpuOwner,
  gpuVmsHolding,
  localModelPort,
  machineAllowsAgents,
  parseMacAddress,
} from "./machine.ts";
import { isSecretSetting } from "./settings.ts";
import { acceptsSecretReference } from "./settingsSecretValue.ts";

const decode = Schema.decodeUnknownSync(MachineConfig);
const decodeAll = Schema.decodeUnknownExit(MachineConfigs);

describe("parseMacAddress", () => {
  it("reads the common notations and rejects anything else", () => {
    const bytes = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x01];
    expect(parseMacAddress("00:00:5E:00:53:01")).toEqual(bytes);
    expect(parseMacAddress("00-00-5e-00-53-01")).toEqual(bytes);
    expect(parseMacAddress("0000.5e00.5301")).toEqual(bytes);
    expect(parseMacAddress(" 00005E005301 ")).toEqual(bytes);
    expect(parseMacAddress("00:00:5E:00:53")).toBeNull();
    expect(parseMacAddress("00:00:5E:00:53:01:02")).toBeNull();
    expect(parseMacAddress("zz:00:5E:00:53:01")).toBeNull();
    expect(parseMacAddress("00_00_5E_00_53_01")).toBeNull();
  });
});

describe("MachineConfig", () => {
  it("turns every agent permission off and lists no VMs unless the settings say otherwise", () => {
    const machine = decode({ id: "server", label: "Server", ssh: { target: "server" } });
    expect(machine.agentAccess).toEqual({ see: false, exec: false, power: false, control: false });
    expect(machine.vms).toEqual([]);
    expect(
      decode({
        id: "server",
        label: "Server",
        ssh: { target: "server" },
        agentAccess: { exec: true },
      }).agentAccess,
    ).toEqual({ see: false, exec: true, power: false, control: false });
  });

  it("rejects a bad MAC, broadcast address, SSH target or libvirt URI", () => {
    const base = { id: "server", label: "Server", ssh: { target: "admin@192.0.2.10" } };
    expect(() => decode({ ...base, wakeOnLan: { mac: "00:00:5E:00:53" } })).toThrow(
      "Enter a MAC address",
    );
    expect(() =>
      decode({ ...base, wakeOnLan: { mac: "00:00:5E:00:53:01", broadcast: "192.0.2.256" } }),
    ).toThrow("IPv4");
    expect(() => decode({ ...base, ssh: { target: "-oProxyCommand=x" } })).toThrow();
    expect(() => decode({ ...base, libvirtUri: "qemu:///system' ; reboot" })).toThrow();
    expect(
      decode({
        ...base,
        wakeOnLan: { mac: "00-00-5E-00-53-01", broadcast: "192.0.2.255", port: 7 },
        libvirtUri: "qemu+ssh://admin@192.0.2.10/system",
      }).wakeOnLan,
    ).toEqual({ mac: "00-00-5E-00-53-01", broadcast: "192.0.2.255", port: 7 });
  });

  it("refuses SSH values a shell would act on, because they reach ssh's ProxyCommand", () => {
    const withSsh = (ssh: object) => () => decode({ id: "server", label: "Server", ssh });
    const withGuest = (guest: object) => () =>
      decode({
        id: "server",
        label: "Server",
        ssh: { target: "server" },
        vms: [{ id: "win", label: "Windows", domain: "win11", guest: { os: "windows", ...guest } }],
      });

    expect(withSsh({ target: 'server";touch x;"' })).toThrow();
    expect(withSsh({ target: "server$(id)" })).toThrow();
    expect(withSsh({ target: "server", jumpHost: "jump`id`" })).toThrow();
    expect(withSsh({ target: "server", identityFile: "~/.ssh/key$(id)" })).toThrow();
    expect(withGuest({ address: "192.0.2.20;id" })).toThrow();
    expect(withGuest({ sshUser: "user'x" })).toThrow();
    expect(withGuest({ identityFile: 'C:\\keys\\a"b' })).toThrow();

    expect(withSsh({ target: "admin@server.example", jumpHost: "[2001:db8::1]:22" })).not.toThrow();
    expect(
      withSsh({ target: "server", identityFile: "C:\\Users\\me\\.ssh\\id ed25519" }),
    ).not.toThrow();
    expect(
      withGuest({ address: "192.0.2.20", sshUser: "vm.user", identityFile: "~/.ssh/vm" }),
    ).not.toThrow();
  });

  it("requires unique machine ids and unique VM ids within a machine", () => {
    const machine = { id: "server", label: "Server", ssh: { target: "server" } };
    expect(decodeAll([machine, machine])._tag).toBe("Failure");
    const vm = { id: "win", label: "Windows", domain: "win11" };
    expect(decodeAll([{ ...machine, vms: [vm, { ...vm, domain: "win10" }] }])._tag).toBe("Failure");
    expect(
      decodeAll([
        { ...machine, vms: [vm] },
        { ...machine, id: "other" },
      ])._tag,
    ).toBe("Success");
  });
});

describe("MachineVmDisplayConfig", () => {
  const withDisplay = (display: object) =>
    decode({
      id: "server",
      label: "Server",
      ssh: { target: "server" },
      vms: [{ id: "win", label: "Windows", domain: "win11", display }],
    }).vms[0]?.display;

  it("defaults the password to none and keeps a secret reference", () => {
    expect(withDisplay({ mode: "libvirt" })).toEqual({ mode: "libvirt", password: "" });
    expect(
      withDisplay({
        mode: "guest",
        host: "192.0.2.20",
        port: 5901,
        password: { provider: "vault", reference: "vm/vnc" },
      }),
    ).toEqual({
      mode: "guest",
      host: "192.0.2.20",
      port: 5901,
      password: { provider: "vault", reference: "vm/vnc" },
    });
    expect(withDisplay({ mode: "guest", host: "[2001:db8::20]" })?.host).toBe("[2001:db8::20]");
    expect(withDisplay({ mode: "guest", host: "win11.example.test" })?.host).toBe(
      "win11.example.test",
    );
  });

  it("refuses hosts and ports that ssh -W could misread", () => {
    expect(() => withDisplay({ mode: "vnc" })).toThrow();
    for (const host of [
      "-oProxyCommand=x",
      "192.0.2.20:5900",
      "a b",
      "host;reboot",
      "2001:db8::1",
      "x.",
      "@host",
    ]) {
      expect(() => withDisplay({ mode: "guest", host })).toThrow();
    }
    for (const port of [0, 65536, 5900.5]) {
      expect(() => withDisplay({ mode: "libvirt", port })).toThrow();
    }
  });

  it("marks the password as a settings secret", () => {
    const password = MachineVmDisplayConfig.fields.password;
    expect(isSecretSetting(password)).toBe(true);
    expect(acceptsSecretReference(password)).toBe(true);
  });

  it("counts mouse and keyboard as letting agents use a machine", () => {
    const access = { see: false, exec: false, power: false, control: true };
    expect(machineAllowsAgents({ agentAccess: access })).toBe(true);
    expect(machineAllowsAgents({ agentAccess: { ...access, control: false } })).toBe(false);
  });
});

describe("MachineInputAction", () => {
  const decodeAct = Schema.decodeUnknownSync(MachineToolActInput);

  it("takes the actions vm_act offers and refuses unknown ones", () => {
    const input = decodeAct({
      machineId: "server",
      vmId: "win",
      actions: [
        { type: "click", x: 10, y: 20, button: "right", double: true },
        { type: "drag", from: { x: 0, y: 0 }, to: { x: 5, y: 5 } },
        { type: "scroll", x: 1, y: 1, dy: 3 },
        { type: "type", text: "hello" },
        { type: "key", keys: "ctrl+alt+delete" },
        { type: "wait", ms: 500 },
        { type: "move", x: 1, y: 2 },
      ],
    });
    expect(input.actions).toHaveLength(7);
    expect(() =>
      decodeAct({ machineId: "server", vmId: "win", actions: [{ type: "shell", command: "x" }] }),
    ).toThrow();
    expect(() => decodeAct({ machineId: "server", vmId: "win", actions: [] })).toThrow();
    expect(() =>
      decodeAct({ machineId: "server", vmId: "win", actions: [{ type: "move", x: -1, y: 0 }] }),
    ).toThrow();
  });
});

describe("local models", () => {
  const base = { id: "server", label: "Server", ssh: { target: "server" } };
  const model = {
    id: "qwen",
    label: "Qwen",
    startCommand: "ai start example-model --json",
    stopCommand: "ai stop --json",
  };

  it("keeps a machine without models as it was and defaults a model's port", () => {
    expect(decode(base).localModels).toBeUndefined();
    const [decoded] = decode({ ...base, localModels: [model] }).localModels ?? [];
    expect(decoded).toEqual(model);
    expect(localModelPort(decoded!)).toBe(8080);
  });

  it("refuses duplicate ids, empty commands and health paths a shell would act on", () => {
    const invalid = (localModels: unknown) =>
      decodeAll([{ ...base, localModels }])._tag === "Failure";
    expect(invalid([model, model])).toBe(true);
    expect(invalid([{ ...model, startCommand: " " }])).toBe(true);
    expect(invalid([{ ...model, port: 70000 }])).toBe(true);
    expect(invalid([{ ...model, healthPath: "health" }])).toBe(true);
    expect(invalid([{ ...model, healthPath: "/v1/models'; reboot" }])).toBe(true);
    expect(invalid([{ ...model, healthPath: "/health?full=1", port: 9000 }])).toBe(false);
  });

  const status = (
    vmState: MachineStatus["vms"][number]["state"],
    driver: string,
  ): MachineStatus => ({
    machineId: "server",
    checkedAt: 0,
    reachability: "online",
    vms: [
      { domain: "win11", vmId: "win", state: vmState, usesGpu: true },
      { domain: "plain", state: "running" },
    ],
    sharedGpus: [
      {
        address: "0000:01:00.0",
        name: "GPU",
        driver,
        ...(vmState === "running" || vmState === "paused" ? { domain: "win11" } : {}),
      },
    ],
  });

  it("tells who has the GPU and which VM blocks a model", () => {
    expect(gpuOwner(status("shut-off", "nvidia"))).toEqual({ kind: "host", driver: "nvidia" });
    expect(gpuVmsHolding(status("shut-off", "nvidia"))).toEqual([]);
    expect(gpuOwner(status("running", "vfio-pci"))).toEqual({
      kind: "vm",
      domain: "win11",
      vmId: "win",
    });
    expect(gpuVmsHolding(status("paused", "vfio-pci")).map((vm) => vm.domain)).toEqual(["win11"]);
    expect(gpuOwner(status("shut-off", "vfio-pci"))).toEqual({ kind: "detached" });
    expect(gpuOwner({ ...status("shut-off", "nvidia"), sharedGpus: [] })).toBeUndefined();
    expect(gpuOwner(null)).toBeUndefined();
  });
});
