import type { MachineConfig } from "@devbench/contracts";
import { describe, expect, it } from "@effect/vitest";

import {
  guestSsh,
  isOfflineSshFailure,
  machineSsh,
  parseStatusOutput,
  parseVncDisplay,
  vmStatuses,
  vncDisplayCommand,
  execRun,
  readFileCommand,
  windowsScriptExit,
} from "./machineCommands.ts";
import { magicPacket, magicPacketTarget } from "./wakeOnLan.ts";

const machine: MachineConfig = {
  id: "server",
  label: "Server",
  ssh: { target: "admin@192.0.2.10", port: 2222, identityFile: "C:\\Keys\\server key" },
  vms: [
    {
      id: "win",
      label: "Windows",
      domain: "win11",
      guest: { os: "windows", address: "192.0.2.20", sshUser: "tester" },
    },
    { id: "lab", label: "Lab", domain: "lab" },
  ],
  agentAccess: { see: true, exec: false, power: false, control: false },
};

describe("Wake-on-LAN", () => {
  it("builds the magic packet: six 0xFF bytes, then the MAC sixteen times", () => {
    const mac = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x01];
    const packet = magicPacket(mac);
    expect(packet.length).toBe(102);
    expect([...packet.subarray(0, 6)]).toEqual([0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    for (let repeat = 0; repeat < 16; repeat++) {
      expect([...packet.subarray(6 + repeat * 6, 12 + repeat * 6)]).toEqual(mac);
    }
    expect(magicPacketTarget({ mac: "00-00-5E-00-53-01" })).toEqual({
      packet,
      address: "255.255.255.255",
      port: 9,
    });
  });
});

describe("status output", () => {
  it("reads the host's figures and libvirt's domains", () => {
    const parsed = parseStatusOutput(
      [
        "host|server",
        "os|Ubuntu 24.04 LTS",
        "up|3600",
        "load|0.50|0.25|0.10",
        "mem|16000000000|8000000000",
        "disk|500000000000|200000000000",
        "virsh|ok",
        "vm|win11|running",
        "vm|other|shut off",
        "vm|odd|pmsuspended",
        "",
      ].join("\r\n"),
    );
    expect(parsed.host).toEqual({
      hostname: "server",
      os: "Ubuntu 24.04 LTS",
      uptimeSecs: 3600,
      load: [0.5, 0.25, 0.1],
      memoryTotalBytes: 16000000000,
      memoryAvailableBytes: 8000000000,
      diskTotalBytes: 500000000000,
      diskFreeBytes: 200000000000,
    });
    expect(parsed.libvirt).toEqual({ available: true });
    expect(vmStatuses(machine, parsed.domains, true)).toEqual([
      { domain: "win11", vmId: "win", label: "Windows", state: "running" },
      { domain: "lab", vmId: "lab", label: "Lab", state: "unknown" },
      { domain: "other", state: "shut-off" },
      { domain: "odd", state: "suspended" },
    ]);
  });

  it("ignores nvidia-smi error text when the card belongs to a VM", () => {
    const parsed = parseStatusOutput(
      [
        "virsh|ok",
        "nvidia|Failed to initialize NVML: No supported GPUs were found",
        "nvidia|Unable to determine the number of GPUs",
        "cpu|16|3.5",
      ].join("\n"),
    );
    expect(parsed.host?.gpus).toBeUndefined();
  });

  it("reads CPU, GPU and each VM's use and address", () => {
    const parsed = parseStatusOutput(
      [
        "virsh|ok",
        "vm|win11|running",
        "vm|lab|shut off",
        "addr|win11|192.0.2.20",
        "addr|lab|-oProxyCommand=x",
        "nvidia|NVIDIA RTX, 12, 1024, 8192, 41.6",
        "amdgpu|7|100|200",
        "domtime|0|1000000000",
        "dom|0|Domain: 'win11'",
        "dom|0|cpu.time=500000000",
        "cpu|16|3.5",
        "domtime|1|2000000000",
        "dom|1|Domain: 'win11'",
        "dom|1|cpu.time=1500000000",
        "dom|1|vcpu.current=4",
        "dom|1|balloon.current=2048",
        "dom|1|balloon.usable=1024",
      ].join("\n"),
    );
    expect(parsed.host).toMatchObject({
      cpuCount: 16,
      cpuPercent: 3.5,
      gpus: [
        {
          name: "NVIDIA RTX",
          percent: 12,
          memoryUsedBytes: 1024 * 1024 * 1024,
          memoryTotalBytes: 8192 * 1024 * 1024,
          temperatureC: 42,
        },
        { name: "AMD GPU", percent: 7, memoryUsedBytes: 100, memoryTotalBytes: 200 },
      ],
    });
    expect(parsed.domains).toEqual([
      {
        domain: "win11",
        state: "running",
        address: "192.0.2.20",
        resources: {
          cpuCount: 4,
          cpuPercent: 25,
          memoryTotalBytes: 2048 * 1024,
          memoryAvailableBytes: 1024 * 1024,
        },
      },
      { domain: "lab", state: "shut-off" },
    ]);
  });

  it("says why libvirt is unavailable and leaves out what the host did not report", () => {
    expect(parseStatusOutput("virsh|missing\n")).toEqual({
      host: { hostname: "", os: "", uptimeSecs: 0 },
      libvirt: { available: false, reason: "virsh is not installed." },
      domains: [],
    });
    expect(
      parseStatusOutput("virsh|error|error: failed to connect to the hypervisor\n").libvirt,
    ).toEqual({ available: false, reason: "error: failed to connect to the hypervisor" });
  });

  it("tells a machine that did not answer from one that refused the login", () => {
    expect(
      isOfflineSshFailure("ssh: connect to host 192.0.2.10 port 22: Connection timed out"),
    ).toBe(true);
    expect(isOfflineSshFailure("ssh: connect to host 192.0.2.10 port 22: No route to host")).toBe(
      true,
    );
    expect(isOfflineSshFailure("admin@192.0.2.10: Permission denied (publickey).")).toBe(false);
    expect(isOfflineSshFailure("Host key verification failed.")).toBe(false);
  });
});

describe("ssh invocations", () => {
  it("reaches a guest through its machine with the machine's own options", () => {
    expect(machineSsh(machine, 5).args).toEqual(
      expect.arrayContaining([
        "BatchMode=yes",
        "ConnectTimeout=5",
        "-p",
        "2222",
        "-i",
        "C:\\Keys\\server key",
      ]),
    );
    const guest = guestSsh("ssh.exe", machine, machine.vms[0]!);
    expect(guest?.destination).toBe("tester@192.0.2.20");
    expect(guest?.args).toContain(
      'ProxyCommand=ssh.exe -o BatchMode=yes -o ConnectTimeout=10 -p 2222 -i "C:\\Keys\\server key" -W %h:%p admin@192.0.2.10',
    );
    expect(guestSsh("ssh", machine, machine.vms[1]!)).toBeNull();
  });
});

describe("VNC display lookup", () => {
  it("asks libvirt for the domain's VNC display", () => {
    expect(vncDisplayCommand(machine, machine.vms[0]!)).toBe(
      "virsh -c 'qemu:///system' domdisplay --type vnc 'win11'",
    );
  });

  it("reads host and port from virsh domdisplay, using loopback for a wildcard listen", () => {
    expect(parseVncDisplay("vnc://127.0.0.1:0")).toEqual({ host: "127.0.0.1", port: 5900 });
    expect(parseVncDisplay("vnc://localhost:3")).toEqual({ host: "127.0.0.1", port: 5903 });
    expect(parseVncDisplay("vnc://0.0.0.0:1")).toEqual({ host: "127.0.0.1", port: 5901 });
    expect(parseVncDisplay("vnc://192.0.2.10:2")).toEqual({ host: "192.0.2.10", port: 5902 });
    expect(parseVncDisplay("vnc://[::]:0")).toEqual({ host: "127.0.0.1", port: 5900 });
    expect(parseVncDisplay("spice://127.0.0.1:5930")).toBeNull();
    expect(parseVncDisplay("")).toBeNull();
  });
});

describe("screens and files", () => {
  it("finds the machine's own VNC server and leaves the VMs' out", () => {
    const status = parseStatusOutput(
      "virsh|ok\nvm|win11|running\nvmvnc|win11|vnc://127.0.0.1:0\nvnc|5901\nvnc|5900\n",
    );
    expect(status.host.screenPort).toBe(5901);
    expect(status.domains[0]?.screen).toEqual({ mode: "libvirt" });
    expect(parseStatusOutput("vnc|x\n").host.screenPort).toBeUndefined();
  });

  it("reads a Windows script's exit code from the end of stderr", () => {
    expect(windowsScriptExit("oops\r\ndevbench-exit:3\r\n")).toEqual({
      stderr: "oops\r",
      exitCode: 3,
    });
    expect(windowsScriptExit("ssh died")).toEqual({ stderr: "ssh died" });
  });

  it("quotes folders and paths, and keeps ~ the home folder", () => {
    expect(execRun("ls", false, "~/a b").command).toBe("cd -- \"$HOME\"/'a b' || exit 1\nls");
    expect(readFileCommand("it's", false)).toContain("cat -- 'it'");
    expect(execRun("dir", true, "C:\\it's").stdin).toBe(
      "Set-Location -LiteralPath 'C:\\it''s' -ErrorAction Stop\ndir",
    );
  });
});
