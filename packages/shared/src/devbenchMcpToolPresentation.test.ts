import { describe, expect, it } from "vite-plus/test";

import {
  DEVBENCH_MCP_TOOL_NAMES,
  resolveDevBenchMcpSummaryAction,
  resolveDevBenchMcpToolDefinition,
  resolveDevBenchMcpToolPresentation,
} from "./devbenchMcpToolPresentation.ts";

describe("resolveDevBenchMcpToolPresentation", () => {
  it("recognizes every DevBench tool across provider prefixes and completion suffixes", () => {
    for (const tool of DEVBENCH_MCP_TOOL_NAMES) {
      const presentation = resolveDevBenchMcpToolPresentation(tool);
      for (const prefix of [
        "mcp__devbench__",
        "mcp__devbench-direct__",
        "mcp__devbench_direct__",
        "DevBench.",
        "devbench.",
        "devbench-direct.",
        "devbench_direct/",
        "devbench:",
        "mcp_devbench_",
        "DevBench ",
        "devbench · ",
      ]) {
        expect(resolveDevBenchMcpToolPresentation(`${prefix}${tool} completed`), tool).toEqual(
          presentation,
        );
      }
      expect(resolveDevBenchMcpToolPresentation(`mcp__another-server__${tool}`), tool).toBeNull();
    }
  });

  it("matches OpenCode 2's per-thread server names, whose thread ids hold underscores", () => {
    expect(
      resolveDevBenchMcpToolPresentation("devbench-thread_opencode2-adapter_delegate_task")
        ?.displayName,
    ).toBe("Delegate a child task");
    expect(
      resolveDevBenchMcpToolPresentation("devbench-thread_opencode2-adapter_not_a_tool"),
    ).toBeNull();
  });
});

describe("resolveDevBenchMcpToolDefinition", () => {
  it("labels an action tool call as the action it ran", () => {
    expect(
      resolveDevBenchMcpToolDefinition("mcp__devbench__preview_act", { action: "type" })?.labels,
    ).toEqual(resolveDevBenchMcpToolDefinition("preview_type")?.labels);
    expect(
      resolveDevBenchMcpToolDefinition("devbench_thread_transfer", { action: "fork" })?.displayName,
    ).toBe(resolveDevBenchMcpToolDefinition("devbench_thread_fork")?.displayName);
    expect(resolveDevBenchMcpToolDefinition("preview_act", { action: "unknown" })?.labels[2]).toBe(
      "Used",
    );
  });
});

describe("resolveDevBenchMcpSummaryAction", () => {
  it("summarizes an action tool by the action each call ran", () => {
    expect(
      resolveDevBenchMcpSummaryAction("mcp__devbench__devbench_queue", { action: "list" }),
    ).toBe("queue-list");
    expect(resolveDevBenchMcpSummaryAction("devbench_queue", { action: "edit" })).toBe(
      "queue-edit",
    );
    expect(resolveDevBenchMcpSummaryAction("devbench_thread_transfer", { action: "status" })).toBe(
      "thread-transfers",
    );
    expect(resolveDevBenchMcpSummaryAction("devbench_thread_configure", {})).toBe(
      "thread-configuration",
    );
    expect(resolveDevBenchMcpSummaryAction("delegate_task", { task: "x" })).toBe("delegate");
  });
});
