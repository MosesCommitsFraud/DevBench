import {
  MachineError,
  MachineExecResult,
  MachineListResult,
  MachineStatus,
  MachineToolExecInput,
  MachineToolListInput,
  MachineToolScreenshotResult,
  MachineToolTargetInput,
  MachineToolVmActionInput,
  MachineToolVmInput,
  MachineToolVmListResult,
  MachineToolWakeInput,
  MachineWakeResult,
  OrchestratorMcpFailure,
} from "@devbench/contracts";
import * as Schema from "effect/Schema";
import { McpSchema, Tool, Toolkit } from "effect/ai";

import * as MachineService from "../../../machine/MachineService.ts";
import * as ThreadManagementService from "../../../orchestration-v2/ThreadManagementService.ts";
import * as McpInvocationContext from "../../McpInvocationContext.ts";

const dependencies = [
  McpInvocationContext.McpInvocationContext,
  ThreadManagementService.ThreadManagementService,
  MachineService.MachineService,
];

const failure = Schema.Union([MachineError, OrchestratorMcpFailure]);

const MachineListTool = Tool.make("machine_list", {
  description:
    "List the machines (servers and their VMs) the user lets agents use, with each one's permissions: see, exec, power. The user sets them per machine in Settings > Machines.",
  parameters: MachineToolListInput,
  success: MachineListResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "List machines")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const MachineStatusTool = Tool.make("machine_status", {
  description:
    "Check a machine over SSH now: online or offline, uptime, load, memory, disk and its VMs' states.",
  parameters: MachineToolTargetInput,
  success: MachineStatus,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Machine status")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const MachineWakeTool = Tool.make("machine_wake", {
  description: "Wake a sleeping machine by Wake-on-LAN and wait until SSH answers.",
  parameters: MachineToolWakeInput,
  success: MachineWakeResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Wake machine")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const MachineExecTool = Tool.make("machine_exec", {
  description:
    "Run a command on a machine, or inside one of its VMs through it, over SSH. Returns the exit code and up to 100 KiB each of stdout and stderr.",
  parameters: MachineToolExecInput,
  success: MachineExecResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Run on machine")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, true)
  .annotate(Tool.Idempotent, false)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const VmListTool = Tool.make("vm_list", {
  description:
    "List a machine's VMs with their libvirt state and whether `machine_exec` can run inside them.",
  parameters: MachineToolTargetInput,
  success: MachineToolVmListResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "List VMs")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const VmActionTool = Tool.make("vm_action", {
  description: "Start, shut down, reboot or force off a VM.",
  parameters: MachineToolVmActionInput,
  success: MachineStatus,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Power a VM")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, true)
  .annotate(Tool.Idempotent, false)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

export const VmScreenshotTool = Tool.make("vm_screenshot", {
  description: "Get a PNG of a running VM's screen.",
  parameters: MachineToolVmInput,
  success: MachineToolScreenshotResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Screenshot VM")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

export const MachineStandardToolkit = Toolkit.make(
  MachineListTool,
  MachineStatusTool,
  MachineWakeTool,
  MachineExecTool,
  VmListTool,
  VmActionTool,
);

export const MachineScreenshotToolkit = Toolkit.make(VmScreenshotTool);

export const MachineToolkit = Toolkit.make(
  MachineListTool,
  MachineStatusTool,
  MachineWakeTool,
  MachineExecTool,
  VmListTool,
  VmActionTool,
  VmScreenshotTool,
);
