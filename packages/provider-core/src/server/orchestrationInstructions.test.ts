import { assert, describe, it } from "@effect/vitest";

import {
  DEVBENCH_DEVICE_TOOL_INSTRUCTIONS,
  DEVBENCH_ORCHESTRATION_INSTRUCTIONS,
  devbenchAcpPromptWithInstructions,
  devbenchOrchestrationPrompt,
  devbenchOrchestrationSystemPrompt,
} from "./orchestrationInstructions.ts";

describe("DevBench device instructions", () => {
  it("reach OpenCode and Cursor only when the session holds device access", () => {
    assert.include(
      devbenchOrchestrationSystemPrompt(true, true),
      DEVBENCH_DEVICE_TOOL_INSTRUCTIONS,
    );
    assert.notInclude(devbenchOrchestrationSystemPrompt(true, false), "## DevBench devices");
    assert.isUndefined(devbenchOrchestrationSystemPrompt(false, true));

    const firstRun = (hasDeviceTools: boolean) =>
      devbenchOrchestrationPrompt({
        prompt: "Check the login screen.",
        hasDevBenchMcp: true,
        hasDeviceTools,
        orchestrationDelivered: false,
        deviceInstructionsDelivered: false,
      });
    assert.include(firstRun(true), DEVBENCH_DEVICE_TOOL_INSTRUCTIONS);
    assert.notInclude(firstRun(false), "## DevBench devices");

    const laterRun = (deviceInstructionsDelivered: boolean) =>
      devbenchOrchestrationPrompt({
        prompt: "Check the login screen.",
        hasDevBenchMcp: true,
        hasDeviceTools: true,
        orchestrationDelivered: true,
        deviceInstructionsDelivered,
      });
    assert.include(laterRun(false), DEVBENCH_DEVICE_TOOL_INSTRUCTIONS);
    assert.notInclude(laterRun(false), DEVBENCH_ORCHESTRATION_INSTRUCTIONS.trim());
    assert.equal(laterRun(true), "Check the login screen.");

    // A provider's own guidance reaches a conversation that already had the rest.
    const providerRun = (providerInstructionsDelivered: boolean) =>
      devbenchOrchestrationPrompt({
        prompt: "Check the login screen.",
        hasDevBenchMcp: true,
        hasDeviceTools: false,
        orchestrationDelivered: true,
        deviceInstructionsDelivered: false,
        providerInstructions: "Mark awaited shells.",
        providerInstructionsDelivered,
      });
    assert.include(providerRun(false), "Mark awaited shells.");
    assert.notInclude(providerRun(false), DEVBENCH_ORCHESTRATION_INSTRUCTIONS.trim());
    assert.equal(providerRun(true), "Check the login screen.");
  });

  it("reach ACP agents again when device access changes mid-thread", () => {
    const state = {
      interactionMode: "default",
      hasDevBenchMcp: true,
      hasDeviceTools: false,
    } as const;
    const withDevices = devbenchAcpPromptWithInstructions({
      prompt: "Check the login screen.",
      state: { ...state, hasDeviceTools: true },
      previousState: state,
    });
    assert.include(withDevices, DEVBENCH_DEVICE_TOOL_INSTRUCTIONS);
    assert.equal(
      devbenchAcpPromptWithInstructions({ prompt: "Again.", state, previousState: state }),
      "Again.",
    );
    assert.notInclude(
      devbenchAcpPromptWithInstructions({ prompt: "Hi.", state }),
      "## DevBench devices",
    );
    const withProxy = devbenchAcpPromptWithInstructions({
      prompt: "Render a chart.",
      state: { ...state, toolExposure: "deferred-proxy" },
    });
    assert.include(withProxy, "including `delegate_task`");
    assert.include(withProxy, "tool_call({ name, arguments })");
    assert.notInclude(devbenchAcpPromptWithInstructions({ prompt: "Hi.", state }), "tool_call(");
  });
});
