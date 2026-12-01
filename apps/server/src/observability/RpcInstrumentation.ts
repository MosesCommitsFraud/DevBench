import { WS_METHODS } from "@devbench/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as References from "effect/References";
import * as RpcMiddleware from "effect/rpc/RpcMiddleware";

const RPC_SPAN_PREFIX = "ws.rpc";
const DEFAULT_RPC_SPAN_ATTRIBUTES = {
  "rpc.transport": "websocket",
  "rpc.system": "effect-rpc",
} as const;
const RPC_METHODS_WITH_TRACING_DISABLED: ReadonlySet<string> = new Set([
  WS_METHODS.serverGetTraceDiagnostics,
  WS_METHODS.serverGetProcessDiagnostics,
  WS_METHODS.serverGetProcessResourceHistory,
  WS_METHODS.serverSignalProcess,
]);

/** Add after RpcScopeAuthorization to wrap authorization and record rejected calls. */
export class RpcInstrumentation extends RpcMiddleware.Service<RpcInstrumentation>()(
  "devbench/server/RpcInstrumentation",
) {}

export const rpcInstrumentationLayer = Layer.succeed(RpcInstrumentation)((effect, { rpc }) => {
  const method = rpc._tag;
  if (RPC_METHODS_WITH_TRACING_DISABLED.has(method)) {
    return effect.pipe(Effect.provideService(References.TracerEnabled, false));
  }
  // The ambient span is the socket's `GET /ws` request, open for the whole connection. Parenting
  // every call to it would put a whole connection's calls in one trace.
  return Effect.currentParentSpan.pipe(
    Effect.option,
    Effect.flatMap((connection) =>
      effect.pipe(
        Effect.withSpan(`${RPC_SPAN_PREFIX}.${method}`, {
          root: true,
          links: Option.match(connection, {
            onNone: () => [],
            onSome: (span) => [{ span, attributes: {} }],
          }),
          attributes: {
            ...DEFAULT_RPC_SPAN_ATTRIBUTES,
            "rpc.method": method,
          },
        }),
      ),
    ),
  );
});
