import * as Schema from "effect/Schema";
import { describe, expect, it } from "@effect/vitest";

import { MachineConfig, MachineConfigs, parseMacAddress } from "./machine.ts";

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
    expect(machine.agentAccess).toEqual({ see: false, exec: false, power: false });
    expect(machine.vms).toEqual([]);
    expect(
      decode({
        id: "server",
        label: "Server",
        ssh: { target: "server" },
        agentAccess: { exec: true },
      }).agentAccess,
    ).toEqual({ see: false, exec: true, power: false });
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
