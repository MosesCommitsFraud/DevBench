import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

/**
 * Newline-delimited JSON between a desktop shell and the desktop host on the host's stdin and
 * stdout. Either side sends requests with its own increasing ids and answers the other's
 * requests by id; the host also sends events.
 */
const HostRequest = Schema.Struct({
  type: Schema.Literal("request"),
  id: Schema.Number,
  method: Schema.String,
  params: Schema.optionalKey(Schema.Unknown),
});

const HostResponse = Schema.Struct({
  type: Schema.Literal("response"),
  id: Schema.Number,
  result: Schema.optionalKey(Schema.Unknown),
  error: Schema.optionalKey(Schema.Struct({ message: Schema.String })),
});

const HostInboundMessage = Schema.Union([HostRequest, HostResponse]);
export type HostInboundMessage = typeof HostInboundMessage.Type;

export type HostOutboundMessage =
  | typeof HostRequest.Type
  | typeof HostResponse.Type
  | { readonly type: "event"; readonly event: string; readonly payload?: unknown };

const decodeInbound = Schema.decodeUnknownOption(HostInboundMessage);

export function parseInboundLine(line: string): Option.Option<HostInboundMessage> {
  try {
    return decodeInbound(JSON.parse(line));
  } catch {
    return Option.none();
  }
}

export const encodeOutbound = (message: HostOutboundMessage): string =>
  `${JSON.stringify(message)}\n`;
