import { EnvironmentHttpApi } from "@devbench/contracts";
import * as ByteSize from "effect/ByteSize";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as HttpIncomingMessage from "effect/http/HttpIncomingMessage";
import type * as HttpServerRequest from "effect/http/HttpServerRequest";
import * as HttpServerResponse from "effect/http/HttpServerResponse";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";

import * as Metrics from "../observability/Metrics.ts";
import * as ManagedPolicy from "../policy/ManagedPolicy.ts";
import * as Workflows from "./Workflows.ts";

export const WEBHOOK_MAX_BODY_BYTES = 1024 * 1024;

// Senders and proxies can read the outcome from this header.
const WEBHOOK_OUTCOME_HEADER = "x-devbench-hook-outcome";

const json = (
  status: number,
  body: Record<string, string>,
  outcome: string,
  headers?: Record<string, string>,
) =>
  HttpServerResponse.jsonUnsafe(body, {
    status,
    headers: { ...headers, [WEBHOOK_OUTCOME_HEADER]: outcome },
  });

/** Starts a workflow run from a request to one of its hook URLs. */
export const layer = HttpApiBuilder.group(
  EnvironmentHttpApi,
  "webhooks",
  Effect.fnUntraced(function* (handlers) {
    const workflows = yield* Workflows.Workflows;
    const managedPolicy = yield* ManagedPolicy.ManagedPolicy;
    const handler = Effect.fnUntraced(function* ({
      params,
      request,
    }: {
      readonly params: { readonly hookId: string; readonly token: string };
      readonly request: HttpServerRequest.HttpServerRequest;
    }) {
      // The router answers HEAD with the GET route; link checkers probe with HEAD.
      if (request.method === "HEAD") {
        return json(405, { error: "method_not_allowed" }, "method_not_allowed", {
          allow: "GET, POST, PUT, PATCH",
        });
      }
      const contentLength = Number(request.headers["content-length"] ?? "0");
      if (!Number.isFinite(contentLength) || contentLength > WEBHOOK_MAX_BODY_BYTES) {
        return json(413, { error: "body_too_large" }, "body_too_large");
      }
      // Chunked requests carry no content-length, so the reader itself is capped.
      const body = yield* request.arrayBuffer.pipe(
        Effect.map((buffer) => new Uint8Array(buffer)),
        Effect.provideService(
          HttpIncomingMessage.MaxBodySize,
          ByteSize.bytes(WEBHOOK_MAX_BODY_BYTES),
        ),
        Effect.option,
      );
      const tooLarge = (error: string) =>
        Metrics.increment(Metrics.webhookDeliveriesTotal, {
          outcome: "body_too_large",
          source: "direct",
        }).pipe(Effect.as(json(413, { error }, "body_too_large")));
      if (Option.isNone(body)) return yield* tooLarge("body_too_large_or_unreadable");
      if (body.value.byteLength > WEBHOOK_MAX_BODY_BYTES) {
        return yield* tooLarge("body_too_large");
      }
      if (!params.hookId.startsWith(Workflows.HOOK_PREFIX)) {
        return json(404, { error: "hook_not_found" }, "not_found");
      }
      if (ManagedPolicy.deniedBy(managedPolicy, "webhookTasks") !== undefined) {
        return json(403, { error: "blocked_by_policy" }, "blocked_by_policy");
      }

      const headers: Record<string, string> = {};
      for (const [name, value] of Object.entries(request.headers)) {
        // Webhook senders do not use cookies, so the request a workflow reads carries none.
        if (typeof value === "string" && name.toLowerCase() !== "cookie") {
          headers[name.toLowerCase()] = value;
        }
      }
      const queryIndex = request.url.indexOf("?");
      // Answered only once the run is stored, so a sender that hears nothing may send again.
      const started = yield* workflows
        .deliver({
          hookId: params.hookId,
          token: params.token,
          request: {
            method: request.method,
            headers,
            query: queryIndex === -1 ? "" : request.url.slice(queryIndex + 1),
            body: new TextDecoder().decode(body.value),
          },
        })
        .pipe(Effect.result);
      if (Result.isFailure(started)) {
        if (started.failure._tag === "WorkflowInputError") {
          return json(400, { error: "invalid_request", problem: started.failure.problem }, "invalid");
        }
        if (started.failure._tag === "WorkflowHookBusyError") {
          return json(429, { error: "rate_limited" }, "rate_limited", { "retry-after": "60" });
        }
        yield* Effect.logWarning("Workflow hook delivery failed", { hookId: params.hookId });
        return json(500, { error: "internal_error" }, "error");
      }
      return Option.isNone(started.success)
        ? json(404, { error: "hook_not_found" }, "not_found")
        : json(202, { runId: started.success.value.runId }, "accepted");
    });
    return handlers
      .handleRaw("webhookPost", handler)
      .handleRaw("webhookPut", handler)
      .handleRaw("webhookPatch", handler)
      .handleRaw("webhookGet", handler);
  }),
);
