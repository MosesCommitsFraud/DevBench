import {
  bootstrapRemoteBearerSession,
  fetchRemoteSessionState,
  RemoteEnvironmentAuthUndeclaredStatusError,
  type RemoteEnvironmentAuthError,
} from "@devbench/client-runtime/authorization";
import { fetchRemoteEnvironmentDescriptor } from "@devbench/client-runtime/environment";
import {
  EnvironmentAuthInvalidError,
  EnvironmentInternalError,
  EnvironmentOperationForbiddenError,
  EnvironmentRequestInvalidError,
  EnvironmentScopeRequiredError,
} from "@devbench/contracts";
import { SshHttpBridgeError } from "@devbench/ssh/errors";
import { resolveLoopbackSshHttpBaseUrl } from "@devbench/ssh/tunnel";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

const DesktopSshEnvironmentRequestOperation = Schema.Literals([
  "fetch-environment-descriptor",
  "bootstrap-bearer-session",
  "fetch-session-state",
]);
type DesktopSshEnvironmentRequestOperation = typeof DesktopSshEnvironmentRequestOperation.Type;

type DesktopSshEnvironmentRequestCause = RemoteEnvironmentAuthError | SshHttpBridgeError;

const isEnvironmentAuthInvalidError = Schema.is(EnvironmentAuthInvalidError);
const isEnvironmentInternalError = Schema.is(EnvironmentInternalError);
const isEnvironmentOperationForbiddenError = Schema.is(EnvironmentOperationForbiddenError);
const isEnvironmentRequestInvalidError = Schema.is(EnvironmentRequestInvalidError);
const isEnvironmentScopeRequiredError = Schema.is(EnvironmentScopeRequiredError);
const isRemoteEnvironmentAuthUndeclaredStatusError = Schema.is(
  RemoteEnvironmentAuthUndeclaredStatusError,
);
const isSshHttpBridgeError = Schema.is(SshHttpBridgeError);

function readSshHttpStatus(cause: DesktopSshEnvironmentRequestCause): number | null {
  if (isRemoteEnvironmentAuthUndeclaredStatusError(cause) || isSshHttpBridgeError(cause)) {
    return cause.status ?? null;
  }
  if (isEnvironmentRequestInvalidError(cause)) {
    return 400;
  }
  if (isEnvironmentAuthInvalidError(cause)) {
    return 401;
  }
  if (isEnvironmentScopeRequiredError(cause)) {
    return 403;
  }
  if (isEnvironmentOperationForbiddenError(cause)) {
    return 403;
  }
  if (isEnvironmentInternalError(cause)) {
    return 500;
  }
  return null;
}

export class DesktopSshEnvironmentRequestError extends Schema.TaggedError<DesktopSshEnvironmentRequestError>()(
  "DesktopSshEnvironmentRequestError",
  {
    operation: DesktopSshEnvironmentRequestOperation,
    cause: Schema.Defect(),
    sshHttpStatus: Schema.NullOr(Schema.Number),
  },
) {
  // The web client matches "[ssh_http:500]" to explain version-skewed SSH pairing.
  override get message() {
    const prefix = this.sshHttpStatus === null ? "" : `[ssh_http:${this.sshHttpStatus}] `;
    return `${prefix}SSH remote API request failed during ${this.operation}.`;
  }
}

const withLoopbackSshApi =
  <A, R>(
    operation: DesktopSshEnvironmentRequestOperation,
    use: (httpBaseUrl: string) => Effect.Effect<A, RemoteEnvironmentAuthError, R>,
  ) =>
  (httpBaseUrl: string): Effect.Effect<A, DesktopSshEnvironmentRequestError, R> =>
    resolveLoopbackSshHttpBaseUrl(httpBaseUrl).pipe(
      Effect.flatMap(use),
      Effect.mapError(
        (cause) =>
          new DesktopSshEnvironmentRequestError({
            operation,
            cause,
            sshHttpStatus: readSshHttpStatus(cause),
          }),
      ),
    );

/** Reads the descriptor of the SSH environment behind a loopback tunnel. */
export const fetchSshEnvironmentDescriptor = (httpBaseUrl: string) =>
  withLoopbackSshApi("fetch-environment-descriptor", (resolvedHttpBaseUrl) =>
    fetchRemoteEnvironmentDescriptor({ httpBaseUrl: resolvedHttpBaseUrl }),
  )(httpBaseUrl);

export const bootstrapSshBearerSession = (input: {
  readonly httpBaseUrl: string;
  readonly credential: string;
}) =>
  withLoopbackSshApi("bootstrap-bearer-session", (resolvedHttpBaseUrl) =>
    bootstrapRemoteBearerSession({
      httpBaseUrl: resolvedHttpBaseUrl,
      credential: input.credential,
    }),
  )(input.httpBaseUrl);

export const fetchSshSessionState = (input: {
  readonly httpBaseUrl: string;
  readonly bearerToken: string;
}) =>
  withLoopbackSshApi("fetch-session-state", (resolvedHttpBaseUrl) =>
    fetchRemoteSessionState({ httpBaseUrl: resolvedHttpBaseUrl, bearerToken: input.bearerToken }),
  )(input.httpBaseUrl);
