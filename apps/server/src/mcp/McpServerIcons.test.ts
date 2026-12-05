// @effect-diagnostics nodeBuiltinImport:off
import * as NodeHttp from "node:http";

import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";

import * as McpServerIcons from "./McpServerIcons.ts";
import { faviconCandidates, redirectAllowed } from "./McpServerIcons.ts";

it("looks for a favicon at the server's own address, then its registrable domain", () => {
  assert.deepStrictEqual(faviconCandidates(new URL("https://mcp.axiom.co/mcp")), [
    "https://mcp.axiom.co/favicon.ico",
    "https://axiom.co/favicon.ico",
  ]);
  // Never a public suffix such as co.uk.
  assert.deepStrictEqual(faviconCandidates(new URL("https://mcp.example.co.uk/mcp")), [
    "https://mcp.example.co.uk/favicon.ico",
    "https://example.co.uk/favicon.ico",
  ]);
  assert.deepStrictEqual(faviconCandidates(new URL("https://example.com:8443/mcp")), [
    "https://example.com:8443/favicon.ico",
    "https://example.com/favicon.ico",
  ]);
  // A local server's own port, not whatever listens on port 80.
  assert.deepStrictEqual(faviconCandidates(new URL("http://localhost:3000/mcp")), [
    "http://localhost:3000/favicon.ico",
  ]);
});

it("follows a redirect only within the same origin", () => {
  const local = new URL("http://127.0.0.1:3000/favicon.ico");
  assert.isTrue(redirectAllowed(local, new URL("http://127.0.0.1:3000/static/icon.png")));
  assert.isFalse(redirectAllowed(local, new URL("http://127.0.0.1:8080/admin")));
  const remote = new URL("https://mcp.example.com/favicon.ico");
  assert.isTrue(redirectAllowed(remote, new URL("https://mcp.example.com/static/icon.png")));
  // Another site's name could resolve to a private address.
  assert.isFalse(redirectAllowed(remote, new URL("https://cdn.example.net/icon.png")));
  assert.isFalse(redirectAllowed(remote, new URL("https://127.0.0.1/admin")));
});

/** A site that serves a favicon at its root. */
const iconServer = Effect.acquireRelease(
  Effect.promise(
    () =>
      new Promise<{ readonly url: string; readonly close: () => void }>((resolve) => {
        const server = NodeHttp.createServer((request, response) => {
          if (request.url === "/favicon.ico") {
            response.writeHead(200, { "content-type": "image/x-icon" });
            return response.end("ico");
          }
          response.writeHead(404);
          response.end();
        });
        server.listen(0, "127.0.0.1", () => {
          const { port } = server.address() as { port: number };
          resolve({ url: `http://127.0.0.1:${port}/mcp`, close: () => server.close() });
        });
      }),
  ),
  (server) => Effect.sync(server.close),
);

it.effect("finds a server's favicon, only for servers at an address", () =>
  Effect.gen(function* () {
    const { url } = yield* iconServer;
    const icons = yield* McpServerIcons.McpServerIcons;
    const favicon = `data:image/x-icon;base64,${Buffer.from("ico").toString("base64")}`;
    assert.strictEqual(yield* icons.iconFor(url), favicon);
    assert.deepStrictEqual(
      yield* icons.iconsOf({
        notes: { enabled: true, transport: { type: "http", url, headers: [] } },
        local: { enabled: true, transport: { type: "stdio", command: "local", args: [], env: [] } },
      }),
      { icons: { notes: favicon } },
    );
  }).pipe(Effect.scoped, Effect.provide(McpServerIcons.layer)),
);

it("looks icons up only where a request carries no credential in the URL", () => {
  assert.isDefined(McpServerIcons.iconLookupDestination("https://mcp.example.com/mcp"));
  assert.isDefined(McpServerIcons.iconLookupDestination("http://localhost:3000/mcp"));
  assert.isUndefined(McpServerIcons.iconLookupDestination("http://mcp.example.com/mcp"));
  assert.isUndefined(McpServerIcons.iconLookupDestination("https://user:pw@mcp.example.com/mcp"));
});
