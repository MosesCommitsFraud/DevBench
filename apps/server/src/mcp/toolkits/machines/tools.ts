import {
  MachineError,
  MachineExecResult,
  MachineListResult,
  MachineLocalModelsResult,
  MachineStatus,
  MachineToolActInput,
  MachineToolActResult,
  MachineToolExecInput,
  MachinePowerAction,
  MachineReadFileResult,
  MachineToolListInput,
  MachineToolLocalModelActionInput,
  MachineToolPowerInput,
  MachineToolReadFileInput,
  MachineToolScreenInput,
  MachineToolScreenshotResult,
  MachineToolTargetInput,
  MachineToolVmActionInput,
  MachineToolVmListResult,
  MachineToolWakeInput,
  MachineToolWriteFileInput,
  MachineWriteFileResult,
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
    "List the machines (servers and their VMs) the user lets agents use, with each one's permissions: see, exec, power, control. The user sets them per machine in Settings > Machines.",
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
    "Check a machine over SSH now: online or offline, uptime, CPU, memory, GPU and disk use, and the same for its VMs.",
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

const MachinePowerTool = Tool.make("machine_power", {
  description: "Shut down or restart a machine. machine_wake turns it on again.",
  parameters: MachineToolPowerInput,
  success: Schema.Struct({ machineId: Schema.String, action: MachinePowerAction }),
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Power a machine")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, true)
  .annotate(Tool.Idempotent, false)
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

const MachineReadFileTool = Tool.make("machine_read_file", {
  description: "Read a text file on a machine or inside one of its VMs.",
  parameters: MachineToolReadFileInput,
  success: MachineReadFileResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Read file on machine")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const MachineWriteFileTool = Tool.make("machine_write_file", {
  description: "Write or edit a text file on a machine or inside one of its VMs.",
  parameters: MachineToolWriteFileInput,
  success: MachineWriteFileResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Write file on machine")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, true)
  .annotate(Tool.Idempotent, false)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const VmListTool = Tool.make("vm_list", {
  description:
    "List a machine's VMs with their libvirt state, whether `machine_exec` can run inside them, and whether `vm_act` can drive their screen (display).",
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

const LocalModelListTool = Tool.make("local_model_list", {
  description:
    "List a machine's local AI models (OpenAI-compatible servers on the machine) with their state and endpoint, who has the machine's GPU now, and the VMs that need that GPU. A model and such a VM never run at once.",
  parameters: MachineToolTargetInput,
  success: MachineLocalModelsResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "List local models")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

const LocalModelActionTool = Tool.make("local_model_action", {
  description:
    "Start or stop a local AI model on a machine. Starting fails while a VM holds the GPU; starting such a VM with vm_action stops the running model.",
  parameters: MachineToolLocalModelActionInput,
  success: MachineLocalModelsResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Start or stop a local model")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.Idempotent, true)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

export const VmScreenshotTool = Tool.make("vm_screenshot", {
  description:
    "Get a PNG of a running VM's screen, or of the machine's own desktop. Its pixels are the coordinates `vm_act` takes.",
  parameters: MachineToolScreenInput,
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

export const VmActTool = Tool.make("vm_act", {
  description:
    "Drive the screen of a VM or of the machine itself over VNC: click, drag, scroll, type and press keys, in order, then get a screenshot. x and y are pixels of the last `vm_screenshot` or `vm_act` image of that screen; take one first. While the user has taken control in DevBench this fails; wait and try again.",
  parameters: MachineToolActInput,
  success: MachineToolActResult,
  failure,
  dependencies,
})
  .annotate(Tool.Title, "Act on VM screen")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, true)
  .annotate(Tool.Idempotent, false)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenWithoutMachines);

export const MachineStandardToolkit = Toolkit.make(
  MachineListTool,
  MachineStatusTool,
  MachineWakeTool,
  MachinePowerTool,
  MachineExecTool,
  MachineReadFileTool,
  MachineWriteFileTool,
  VmListTool,
  VmActionTool,
  LocalModelListTool,
  LocalModelActionTool,
);

export const MachineScreenshotToolkit = Toolkit.make(VmScreenshotTool);

export const MachineActToolkit = Toolkit.make(VmActTool);

export const MachineToolkit = Toolkit.make(
  MachineListTool,
  MachineStatusTool,
  MachineWakeTool,
  MachinePowerTool,
  MachineExecTool,
  MachineReadFileTool,
  MachineWriteFileTool,
  VmListTool,
  VmActionTool,
  LocalModelListTool,
  LocalModelActionTool,
  VmScreenshotTool,
  VmActTool,
);
