import * as PlatformNodeCrypto from "@effect/platform-node/NodeCrypto";
import { assert, describe, it } from "@effect/vitest";
import * as Effect from "effect/Effect";

import { constantTimeEquals } from "./constantTimeEquals.ts";
import { withoutWebhookUrlToken } from "./webhookUrlToken.ts";

describe("constantTimeEquals", () => {
  it.effect("matches equal strings and rejects different ones of any length", () =>
    Effect.gen(function* () {
      assert.isTrue(yield* constantTimeEquals("token", "token"));
      assert.isFalse(yield* constantTimeEquals("token", "tokem"));
      assert.isFalse(yield* constantTimeEquals("token", "token-longer"));
    }).pipe(Effect.provide(PlatformNodeCrypto.layerDigest)),
  );
});

describe("withoutWebhookUrlToken", () => {
  it("withholds the token segment of hook URLs and leaves other text alone", () => {
    assert.equal(
      withoutWebhookUrlToken("POST https://host.test/api/hooks/wf-release.push/abc_DEF-123 done"),
      "POST https://host.test/api/hooks/wf-release.push/[withheld] done",
    );
    assert.equal(
      withoutWebhookUrlToken("https://relay.test/v1/hooks/0123456789abcdef/task-1/secret"),
      "https://relay.test/v1/hooks/0123456789abcdef/task-1/[withheld]",
    );
    assert.equal(withoutWebhookUrlToken("no hooks here"), "no hooks here");
  });
});
