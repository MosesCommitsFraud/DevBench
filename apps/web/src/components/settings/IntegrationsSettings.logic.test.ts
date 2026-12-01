import { describe, expect, it, vi } from "vite-plus/test";
import type { EnvironmentId } from "@devbench/contracts";

import { clearBrowserProfileData } from "./IntegrationsSettings";

const environmentId = "environment-a" as EnvironmentId;
const secondEnvironmentId = "environment-b" as EnvironmentId;

describe("clearBrowserProfileData", () => {
  it("does not report success without a server browser", async () => {
    const clear = vi.fn().mockResolvedValue(undefined);
    await expect(
      clearBrowserProfileData({ environmentIds: [], clear }, "profile-a"),
    ).rejects.toThrow();
    expect(clear).not.toHaveBeenCalled();
  });

  it("clears the profile on every server browser", async () => {
    const clear = vi.fn().mockResolvedValue(undefined);
    await clearBrowserProfileData(
      { environmentIds: [environmentId, secondEnvironmentId], clear },
      "profile-a",
    );
    expect(clear).toHaveBeenCalledWith(environmentId, "profile-a");
    expect(clear).toHaveBeenCalledWith(secondEnvironmentId, "profile-a");
  });

  it("fails when a server fails", async () => {
    const failure = new Error("server failed");
    await expect(
      clearBrowserProfileData(
        { environmentIds: [environmentId], clear: vi.fn().mockRejectedValue(failure) },
        "profile-a",
      ),
    ).rejects.toBe(failure);
  });
});
