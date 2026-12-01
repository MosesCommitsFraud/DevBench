import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Etag from "effect/http/Etag";
import * as HttpPlatform from "effect/http/HttpPlatform";
import * as HttpRouter from "effect/http/HttpRouter";
import * as HttpApi from "effect/http-api/HttpApi";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";

import { EnvironmentHttpApi } from "@devbench/contracts";
import * as ManagedPolicy from "../policy/ManagedPolicy.ts";
import * as WebhookRoute from "./webhookRoute.ts";
import { WEBHOOK_MAX_BODY_BYTES } from "./webhookRoute.ts";
import * as Workflows from "./Workflows.ts";

class WebhookTestApi extends HttpApi.make("environment").add(EnvironmentHttpApi.groups.webhooks) {}

type Deliver = Workflows.Workflows["Service"]["deliver"];
type Delivery = Parameters<Deliver>[0];

const handlerFor = (deliver: Deliver) =>
  HttpRouter.toWebHandler(
    HttpApiBuilder.layer(WebhookTestApi).pipe(
      Layer.provide(WebhookRoute.layer),
      Layer.provide([Layer.mock(Workflows.Workflows)({ deliver }), ManagedPolicy.layerTest()]),
      Layer.provide(
        HttpPlatform.layer.pipe(
          Layer.provideMerge(NodeServices.layer),
          Layer.provideMerge(Etag.layerWeak),
        ),
      ),
      Layer.provide(NodeServices.layer),
    ),
    { disableLogger: true },
  );

const recording =
  (received: Array<Delivery>): Deliver =>
  (delivery) =>
    Effect.sync(() => {
      received.push(delivery);
      return delivery.token === "tok" ? Option.some({ runId: "run-1" }) : Option.none();
    }).pipe(
      Effect.filterOrFail(
        () => delivery.token !== "busy",
        () => new Workflows.WorkflowHookBusyError({ hook: "push" }),
      ),
    );

const post = (
  path: string,
  body: string | Uint8Array<ArrayBuffer>,
  headers: Record<string, string> = {},
) => new Request(`http://env.local${path}`, { method: "POST", body, headers });

const HOOK_ID = "wf-inbound.push";
const HOOK = `/api/hooks/${HOOK_ID}`;

describe("webhook route", () => {
  it.live("a workflow's hook starts a run", () =>
    Effect.gen(function* () {
      const received: Array<Delivery> = [];
      const { handler, dispose } = handlerFor(recording(received));
      const send = (token: string) =>
        Effect.promise(() =>
          handler(post(`${HOOK}/${token}?a=1`, "hello", { "X-Delivery": "d1" })),
        );
      const accepted = yield* send("tok");
      expect(accepted.status).toBe(202);
      expect(accepted.headers.get("x-devbench-hook-outcome")).toBe("accepted");
      expect(yield* Effect.promise(() => accepted.json())).toEqual({ runId: "run-1" });
      expect((yield* send("wrong")).status).toBe(404);
      const busy = yield* send("busy");
      expect([busy.status, busy.headers.get("retry-after")]).toEqual([429, "60"]);
      expect(yield* Effect.promise(() => busy.json())).toEqual({ error: "rate_limited" });
      expect(received[0]).toMatchObject({
        hookId: HOOK_ID,
        request: { method: "POST", query: "a=1", body: "hello", headers: { "x-delivery": "d1" } },
      });
      yield* Effect.promise(dispose);
    }),
  );

  it.live("answers 404 for a hook that is not a workflow's", () =>
    Effect.gen(function* () {
      const received: Array<Delivery> = [];
      const { handler, dispose } = handlerFor(recording(received));
      const response = yield* Effect.promise(() => handler(post("/api/hooks/other/tok", "{}")));
      expect(response.status).toBe(404);
      expect(received).toHaveLength(0);
      yield* Effect.promise(dispose);
    }),
  );

  it("keeps a browser's session cookie out of the request a workflow reads", async () => {
    const received: Array<Delivery> = [];
    const { handler, dispose } = handlerFor(recording(received));
    try {
      const response = await handler(
        new Request(`http://env.local${HOOK}/tok`, {
          headers: { Cookie: "devbench_session=session-secret", "x-github-event": "push" },
        }),
      );
      expect(response.status).toBe(202);
      expect(received[0]?.request.headers).not.toHaveProperty("cookie");
      expect(received[0]?.request.headers["x-github-event"]).toBe("push");
    } finally {
      await dispose();
    }
  });

  it("rejects oversized bodies and malformed paths before reaching the workflow", async () => {
    const received: Array<Delivery> = [];
    const { handler, dispose } = handlerFor(recording(received));
    try {
      const big = new Uint8Array(WEBHOOK_MAX_BODY_BYTES + 1);
      expect((await handler(post(`${HOOK}/tok`, big))).status).toBe(413);
      expect((await handler(post(HOOK, "{}"))).status).toBe(404);
      expect((await handler(post(`${HOOK}/tok/extra`, "{}"))).status).toBe(404);
      expect((await handler(post("/api/hooks/%E0/tok", "{}"))).status).toBe(404);
      const chunked = new ReadableStream<Uint8Array>({
        start(controller) {
          for (let sent = 0; sent <= WEBHOOK_MAX_BODY_BYTES; sent += 64 * 1024) {
            controller.enqueue(new Uint8Array(64 * 1024));
          }
          controller.close();
        },
      });
      const streamed = await handler(
        new Request(`http://env.local${HOOK}/tok`, {
          method: "POST",
          body: chunked,
          // Node's fetch needs duplex for streamed bodies.
          duplex: "half",
        }),
      );
      expect(streamed.status).toBe(413);
      expect(received).toHaveLength(0);
    } finally {
      await dispose();
    }
  });

  it("refuses HEAD probes without triggering the hook", async () => {
    const received: Array<Delivery> = [];
    const { handler, dispose } = handlerFor(recording(received));
    try {
      const response = await handler(
        new Request(`http://env.local${HOOK}/tok`, { method: "HEAD" }),
      );
      expect(response.status).toBe(405);
      expect(response.headers.get("allow")).toBe("GET, POST, PUT, PATCH");
      expect(response.headers.get("x-devbench-hook-outcome")).toBe("method_not_allowed");
      expect(received).toHaveLength(0);
      const get = await handler(new Request(`http://env.local${HOOK}/tok`));
      expect(get.status).toBe(202);
      expect(received).toHaveLength(1);
    } finally {
      await dispose();
    }
  });
});
