import { EnvironmentId } from "@devbench/contracts";
import { describe, expect, it } from "@effect/vitest";
import * as Option from "effect/Option";
import { mFallback } from "gt-i18n";
import type { M } from "gt-i18n";

import {
  BearerConnectionProfile,
  type ConnectionCatalogEntry,
  type ConnectionRoute,
} from "./catalog.ts";
import { pullRequestRoutingConnectionKey } from "./pullRequestRoutingPermissions.ts";
import { BearerConnectionTarget, SshConnectionTarget } from "./model.ts";
import {
  connectionRouteId,
  connectionRouteLabelText,
  credentialConnectionId,
  insertRoute,
  entryWithRoutes,
  mergeLearnedRoutes,
  routeKeepsItsHost,
  routesAfterRemoving,
  sendsTokenInClear,
  upsertRoute,
  usableRoutes,
} from "./routes.ts";

const ENVIRONMENT_ID = EnvironmentId.make("environment-1");

function direct(id: string, httpBaseUrl: string): ConnectionRoute {
  return {
    target: new BearerConnectionTarget({
      environmentId: ENVIRONMENT_ID,
      label: "Desk",
      connectionId: id,
    }),
    profile: Option.some(
      new BearerConnectionProfile({
        connectionId: id,
        environmentId: ENVIRONMENT_ID,
        label: "Desk",
        httpBaseUrl,
        wsBaseUrl: httpBaseUrl.replace(/^http/, "ws"),
      }),
    ),
  };
}

const SSH: ConnectionRoute = {
  target: new SshConnectionTarget({
    environmentId: ENVIRONMENT_ID,
    label: "Desk",
    connectionId: "ssh",
  }),
  profile: Option.none(),
};
const LAN = direct("lan", "http://192.168.1.10:3773/");
const TAILNET = direct("tailnet", "https://desk.tail1234.ts.net/");
const PUBLIC = direct("public", "https://desk.example.com/");

function learned(id: string, httpBaseUrl: string): ConnectionRoute {
  const route = direct(id, httpBaseUrl);
  const profile = Option.getOrThrow(route.profile) as BearerConnectionProfile;
  return {
    target: route.target,
    profile: Option.some(new BearerConnectionProfile({ ...profile, learned: true })),
  };
}

describe("connection routes", () => {
  it("knows which addresses reach the same machine on every network", () => {
    const tailnetIp = direct("ts-ip", "http://100.101.102.103:3773/");
    const profile = Option.getOrThrow(tailnetIp.profile) as BearerConnectionProfile;
    const marked = {
      target: tailnetIp.target,
      profile: Option.some(new BearerConnectionProfile({ ...profile, network: "tailscale" })),
    };
    expect(routeKeepsItsHost(PUBLIC)).toBe(true);
    expect(routeKeepsItsHost(direct("ts-tls", "https://desk.tail1234.ts.net/"))).toBe(true);
    expect(routeKeepsItsHost(direct("lo", "http://127.0.0.1:3773/"))).toBe(true);
    // With Tailscale down, a plain http tailnet address can reach another host:
    // carrier networks use 100.64.0.0/10 too, and nothing proves who answers.
    expect(routeKeepsItsHost(direct("ts", "http://desk.tail1234.ts.net:3773/"))).toBe(false);
    expect(routeKeepsItsHost(marked)).toBe(false);
    expect(routeKeepsItsHost(tailnetIp)).toBe(false);
    expect(routeKeepsItsHost(LAN)).toBe(false);
    expect(routeKeepsItsHost(direct("http", "http://desk.example.com/"))).toBe(false);
    expect(routeKeepsItsHost(SSH)).toBe(false);
  });

  it("translates the Tailscale HTTPS label", () => {
    const resolve: M = (encodedMsg, options) => {
      const english = mFallback(encodedMsg, options);
      return `[${english}]` as typeof english;
    };
    expect(connectionRouteLabelText(TAILNET, resolve)).toBe("[Tailscale HTTPS]");
    expect(
      connectionRouteLabelText(direct("ts", "http://desk.tail1234.ts.net:3773/"), resolve),
    ).toBe("Tailscale");
  });

  it("places a new route after faster kinds and ahead of SSH", () => {
    expect(insertRoute([SSH], LAN)).toEqual([LAN, SSH]);
    expect(insertRoute([LAN, SSH], TAILNET)).toEqual([LAN, TAILNET, SSH]);
    expect(insertRoute([TAILNET], LAN)).toEqual([LAN, TAILNET]);
    expect(insertRoute([LAN, TAILNET], SSH)).toEqual([LAN, TAILNET, SSH]);
  });

  it("puts a newly paired route ahead of saved routes of the same kind", () => {
    const pasted = direct("lan-2", "http://192.168.1.11:3773/");
    expect(upsertRoute([LAN, TAILNET], pasted)).toEqual([pasted, LAN, TAILNET]);
  });
});

describe("learned routes", () => {
  const publicOnly: ConnectionCatalogEntry = {
    target: PUBLIC.target,
    profile: PUBLIC.profile,
    enabled: true,
  };
  const lanOnly: ConnectionCatalogEntry = {
    target: LAN.target,
    profile: LAN.profile,
    enabled: true,
  };
  const ids = (routes: ReadonlyArray<ConnectionRoute> | null) =>
    routes?.map((route) => connectionRouteId(route.target)) ?? null;
  const profileOf = (route: ConnectionRoute) => Option.getOrThrow(route.profile);
  const overLan = (origin: string) => `learned:${ENVIRONMENT_ID}:${origin}@lan`;
  const overPublic = (origin: string) => `learned:${ENVIRONMENT_ID}:${origin}@public`;
  const isLearnedId = (route: ConnectionRoute) =>
    connectionRouteId(route.target).startsWith("learned:");

  it("learns a reported address using the token of the route it was learned over", () => {
    const routes = mergeLearnedRoutes({
      entry: lanOnly,
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "http://10.0.0.42:3773/" }],
      allowInsecure: true,
    });
    expect(ids(routes)).toEqual(["lan", overLan("http://10.0.0.42:3773")]);
    expect(profileOf(routes![1]!)).toMatchObject({
      learned: true,
      wsBaseUrl: "ws://10.0.0.42:3773/",
    });
    expect(profileOf(routes![1]!)).not.toHaveProperty("authorization");
    expect(credentialConnectionId(connectionRouteId(routes![1]!.target))).toBe("lan");
  });

  it("does not learn over a route that has no token to lend", () => {
    expect(
      mergeLearnedRoutes({
        entry: entryWithRoutes(lanOnly, [SSH, LAN]),
        activeRoute: SSH,
        reported: [{ httpBaseUrl: "https://desk.tail1234.ts.net/" }],
        allowInsecure: true,
      }),
    ).toBeNull();
  });

  it("replaces a learned address when the server reports a new one", () => {
    const first = mergeLearnedRoutes({
      entry: lanOnly,
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "http://10.0.0.42:3773/" }],
      allowInsecure: true,
    })!;
    const moved = mergeLearnedRoutes({
      entry: entryWithRoutes(lanOnly, first),
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "http://10.0.0.43:3773/" }],
      allowInsecure: true,
    });
    expect(ids(moved)).toEqual(["lan", overLan("http://10.0.0.43:3773")]);
  });

  it("leaves user routes alone and does not learn an address already saved", () => {
    const entry = entryWithRoutes(lanOnly, [LAN, PUBLIC]);
    expect(
      mergeLearnedRoutes({
        entry,
        activeRoute: PUBLIC,
        reported: [{ httpBaseUrl: "http://192.168.1.10:3773" }],
        allowInsecure: true,
      }),
    ).toBeNull();
    expect(
      mergeLearnedRoutes({ entry, activeRoute: PUBLIC, reported: [], allowInsecure: true }),
    ).toBeNull();
  });

  it("keeps a token paired over HTTPS off plain HTTP addresses outside the tailnet", () => {
    const routes = mergeLearnedRoutes({
      entry: entryWithRoutes(publicOnly, [PUBLIC, SSH]),
      activeRoute: PUBLIC,
      reported: [
        { kind: "lan", httpBaseUrl: "http://192.168.1.10:3773/" },
        { kind: "tailnet", httpBaseUrl: "http://100.101.102.103:3773/" },
        { kind: "tailnet", httpBaseUrl: "https://desk.tail1234.ts.net/" },
      ],
      allowInsecure: true,
    });
    expect(ids(routes)).toEqual([
      overPublic("http://100.101.102.103:3773"),
      overPublic("https://desk.tail1234.ts.net"),
      "public",
      "ssh",
    ]);
  });

  it("drops a stale plain HTTP route borrowing an HTTPS-paired token while another route is active", () => {
    const lanOrigin = "http://10.0.0.42:3773";
    const stale = learned(overPublic(lanOrigin), `${lanOrigin}/`);
    const entry = entryWithRoutes(publicOnly, [stale, LAN, PUBLIC]);
    expect(sendsTokenInClear([stale, LAN, PUBLIC], stale)).toBe(true);
    expect(ids(usableRoutes(entry))).toEqual(["lan", "public"]);
    const routes = mergeLearnedRoutes({
      entry,
      activeRoute: LAN,
      reported: [{ kind: "lan", httpBaseUrl: `${lanOrigin}/` }],
      allowInsecure: true,
    });
    // The stale route is gone; the address is learned again with the LAN route's token.
    expect(ids(routes)).toEqual(["lan", overLan(lanOrigin), "public"]);
  });

  it("learns plain HTTP LAN addresses over a token paired over plain HTTP", () => {
    const entry = entryWithRoutes(publicOnly, [LAN, PUBLIC]);
    const routes = mergeLearnedRoutes({
      entry,
      activeRoute: LAN,
      reported: [{ kind: "lan", httpBaseUrl: "http://10.0.0.42:3773/" }],
      allowInsecure: true,
    });
    expect(ids(routes)).toEqual([
      "lan",
      `learned:${ENVIRONMENT_ID}:http://10.0.0.42:3773@lan`,
      "public",
    ]);
  });

  it("skips plain HTTP from an HTTPS page and never learns loopback", () => {
    expect(
      mergeLearnedRoutes({
        entry: lanOnly,
        activeRoute: LAN,
        reported: [
          { httpBaseUrl: "http://10.0.0.42:3773/" },
          { httpBaseUrl: "http://127.0.0.1:3773/" },
        ],
        allowInsecure: false,
      }),
    ).toBeNull();
  });

  it("removes learned routes along with the route whose token they borrow", () => {
    const learnedOverLan = mergeLearnedRoutes({
      entry: entryWithRoutes(lanOnly, [LAN, PUBLIC]),
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "https://desk.tail1234.ts.net/" }],
      allowInsecure: true,
    })!;
    expect(ids(routesAfterRemoving(learnedOverLan, "lan"))).toEqual(["public"]);
    expect(ids(routesAfterRemoving(learnedOverLan, "public"))).toHaveLength(2);
  });

  it("keeps pull request routing trust when a route is learned", () => {
    const routes = mergeLearnedRoutes({
      entry: lanOnly,
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "https://desk.tail1234.ts.net/" }],
      allowInsecure: true,
    })!;
    expect(pullRequestRoutingConnectionKey(entryWithRoutes(lanOnly, routes))).toBe(
      pullRequestRoutingConnectionKey(lanOnly),
    );
  });

  it("keeps the original token when learning over a learned route", () => {
    const first = mergeLearnedRoutes({
      entry: lanOnly,
      activeRoute: LAN,
      reported: [{ httpBaseUrl: "http://10.0.0.42:3773/" }],
      allowInsecure: true,
    })!;
    const next = mergeLearnedRoutes({
      entry: entryWithRoutes(lanOnly, first),
      activeRoute: first[1]!,
      reported: [
        { httpBaseUrl: "http://10.0.0.42:3773/" },
        { httpBaseUrl: "https://desk.tail1234.ts.net/" },
      ],
      allowInsecure: true,
    })!;
    const learnedRoutes = next.filter(isLearnedId);
    expect(learnedRoutes).toHaveLength(2);
    for (const route of learnedRoutes) {
      expect(credentialConnectionId(connectionRouteId(route.target))).toBe("lan");
    }
  });
});
