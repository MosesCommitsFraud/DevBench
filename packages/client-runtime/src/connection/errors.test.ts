import { EnvironmentAuthInvalidError } from "@devbench/contracts";
import { describe, expect, it } from "@effect/vitest";

import {
  DPOP_UNKNOWN_HINT,
  dpopFailureText,
  isHostCredentialRefusal,
  mapRemoteDpopEnvironmentError,
} from "./errors.ts";
import { RemoteEnvironmentAuthFetchError, RemoteEnvironmentAuthTimeoutError } from "../rpc/http.ts";

describe("dpopFailureText", () => {
  it("presents clock skew as one possible cause for a generic DPoP error", () => {
    expect(dpopFailureText("The host rejected the DPoP proof.", undefined)).toEqual([
      "The host rejected the DPoP proof.",
      DPOP_UNKNOWN_HINT,
    ]);
  });
});

describe("mapRemoteDpopEnvironmentError", () => {
  it.each([
    new RemoteEnvironmentAuthFetchError({
      message: "Failed to fetch remote environment endpoint.",
      cause: new TypeError("Failed to fetch"),
    }),
    new RemoteEnvironmentAuthTimeoutError({
      requestUrl: "https://environment.example.test",
      timeoutMs: 10_000,
    }),
  ])("reports an unreachable host without a network hint: $_tag", (error) => {
    const mapped = mapRemoteDpopEnvironmentError(error);
    expect(mapped).toMatchObject({
      _tag: "ConnectionTransientError",
      detail: error.message,
      hop: "server",
    });
  });

  it("keeps a direct host's clock refusal apart from a refused pairing", () => {
    const mapped = mapRemoteDpopEnvironmentError(
      new EnvironmentAuthInvalidError({
        code: "auth_invalid",
        reason: "invalid_credential",
        dpopFailureReason: "time_window",
        traceId: "trace-clock",
      }),
    );
    expect(mapped).toMatchObject({ hop: "server", failureCause: "clock_skew" });
    expect(isHostCredentialRefusal(mapped)).toBe(false);
  });
});
