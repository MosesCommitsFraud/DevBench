import { vncAuthResponse } from "./des.ts";
import {
  ByteQueue,
  clientInit,
  ENCODING_COPY_RECT,
  ENCODING_DESKTOP_SIZE,
  ENCODING_RAW,
  Framebuffer,
  framebufferUpdateRequest,
  keyEvent,
  parseVersion,
  pointerEvent,
  readServerMessage,
  type RfbVersion,
  SECURITY_NONE,
  SECURITY_VNC_AUTH,
  type ServerInit,
  setEncodings,
  setPixelFormat,
  versionBanner,
} from "./rfb.ts";

/** The byte stream to the VNC server; the owner feeds what arrives to `receive` and `end`. */
export interface RfbChannel {
  readonly write: (bytes: Uint8Array) => void;
  readonly close: () => void;
}

type State =
  | "version"
  | "security-types"
  | "security-type-33"
  | "challenge"
  | "security-result"
  | "failure-reason"
  | "server-init"
  | "normal"
  | "closed";

/** TigerVNC and RealVNC block an address for a while after several logins that did not finish. */
const refusal = (reason: string) =>
  /too many (security|authentication) failures/i.test(reason)
    ? "The VNC server blocks connections for a short while after failed logins. DevBench tries again by itself; if this stays, check the password in Settings > Machines or restart the VNC server."
    : `The VNC server refused the connection: ${reason}`;

/**
 * One RFB client connection: the handshake, then a framebuffer kept current from the server's
 * updates. Shared, so viewers already on the VM stay connected.
 */
export class RfbClient {
  readonly ready: Promise<ServerInit>;
  readonly framebuffer = new Framebuffer(0, 0);
  /** Counts finished framebuffer updates. */
  seq = 0;
  #state: State = "version";
  #version: RfbVersion = "3.8";
  #securityType = SECURITY_NONE;
  #closedReason: string | null = null;
  #updatePending = false;
  readonly #listeners = new Set<() => void>();
  readonly #queue = new ByteQueue();
  readonly #channel: RfbChannel;
  readonly #password: string;
  #resolveReady!: (init: ServerInit) => void;
  #rejectReady!: (error: Error) => void;

  constructor(channel: RfbChannel, options: { readonly password: string }) {
    this.#channel = channel;
    this.#password = options.password;
    this.ready = new Promise((resolve, reject) => {
      this.#resolveReady = resolve;
      this.#rejectReady = reject;
    });
    // Callers that never await `ready` must not see an unhandled rejection.
    this.ready.catch(() => undefined);
  }

  /** Why the connection ended, or null while it is open. */
  get closedReason(): string | null {
    return this.#closedReason;
  }

  receive(chunk: Uint8Array): void {
    if (this.#state === "closed") return;
    this.#queue.push(chunk);
    try {
      // Each step handles one whole message; keep going while whole ones are queued.
      let progressed = true;
      while (progressed) progressed = this.#step();
    } catch (error) {
      this.#fail(error instanceof Error ? error.message : String(error));
    }
  }

  /** The channel ended. */
  end(reason: string): void {
    this.#fail(reason || "The VNC connection closed.");
  }

  close(): void {
    this.#fail("Closed.");
  }

  /** Asks for what changed (or all of it). At most one incremental request is outstanding. */
  requestUpdate(incremental: boolean): void {
    if (this.#state !== "normal") return;
    if (incremental && this.#updatePending) return;
    this.#updatePending = true;
    this.#channel.write(
      framebufferUpdateRequest(incremental, {
        x: 0,
        y: 0,
        width: this.framebuffer.width,
        height: this.framebuffer.height,
      }),
    );
  }

  /** Calls `listener` after each finished update and when the connection ends; returns its removal. */
  onChange(listener: () => void): () => void {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  }

  pointer(x: number, y: number, buttons: number): void {
    if (this.#state !== "normal") throw new Error(this.#closedReason ?? "Not connected yet.");
    const clampedX = Math.max(0, Math.min(this.framebuffer.width - 1, x));
    const clampedY = Math.max(0, Math.min(this.framebuffer.height - 1, y));
    this.#channel.write(pointerEvent(clampedX, clampedY, buttons));
  }

  key(keysym: number, down: boolean): void {
    if (this.#state !== "normal") throw new Error(this.#closedReason ?? "Not connected yet.");
    this.#channel.write(keyEvent(keysym, down));
  }

  #notify(): void {
    for (const listener of this.#listeners) listener();
  }

  #fail(reason: string): void {
    if (this.#state === "closed") return;
    this.#state = "closed";
    this.#closedReason = reason;
    this.#rejectReady(new Error(reason));
    this.#channel.close();
    this.#notify();
  }

  #reason(offset: number): string | null {
    if (this.#queue.length < offset + 4) return null;
    const length = this.#queue.u32(offset);
    if (this.#queue.length < offset + 4 + length) return null;
    const text = new TextDecoder("latin1").decode(this.#queue.view(offset + 4, length));
    this.#queue.skip(offset + 4 + length);
    return text;
  }

  /** Handles one message; false when it needs more bytes. */
  #step(): boolean {
    const queue = this.#queue;
    switch (this.#state) {
      case "version": {
        if (queue.length < 12) return false;
        const version = parseVersion(queue.take(12));
        if (version === null) throw new Error("This is not a VNC server.");
        this.#version = version;
        this.#channel.write(versionBanner(version));
        this.#state = version === "3.3" ? "security-type-33" : "security-types";
        return true;
      }
      case "security-types": {
        if (queue.length < 1) return false;
        const count = queue.u8(0);
        if (count === 0) {
          const reason = this.#reason(1);
          if (reason === null) return false;
          throw new Error(refusal(reason));
        }
        if (queue.length < 1 + count) return false;
        const offered = Array.from(queue.take(1 + count).subarray(1));
        const type = this.#chooseSecurity(offered);
        this.#channel.write(Uint8Array.of(type));
        this.#afterSecurityChosen(type);
        return true;
      }
      case "security-type-33": {
        if (queue.length < 4) return false;
        const type = queue.u32(0);
        if (type === 0) {
          const reason = this.#reason(4);
          if (reason === null) return false;
          throw new Error(refusal(reason));
        }
        queue.skip(4);
        this.#chooseSecurity([type]);
        this.#afterSecurityChosen(type);
        return true;
      }
      case "challenge": {
        if (queue.length < 16) return false;
        this.#channel.write(vncAuthResponse(this.#password, queue.take(16)));
        this.#state = "security-result";
        return true;
      }
      case "security-result": {
        if (queue.length < 4) return false;
        const result = queue.u32(0);
        if (result === 0) {
          queue.skip(4);
          this.#sendClientInit();
          return true;
        }
        if (this.#version === "3.8") {
          queue.skip(4);
          this.#state = "failure-reason";
          return true;
        }
        throw new Error(this.#authFailure(""));
      }
      case "failure-reason": {
        const reason = this.#reason(0);
        if (reason === null) return false;
        throw new Error(this.#authFailure(reason));
      }
      case "server-init": {
        if (queue.length < 24) return false;
        const nameLength = queue.u32(20);
        if (queue.length < 24 + nameLength) return false;
        const width = queue.u16(0);
        const height = queue.u16(2);
        const name = new TextDecoder().decode(queue.view(24, nameLength));
        queue.skip(24 + nameLength);
        this.framebuffer.resize(width, height);
        this.#channel.write(setPixelFormat());
        this.#channel.write(
          setEncodings([ENCODING_COPY_RECT, ENCODING_RAW, ENCODING_DESKTOP_SIZE]),
        );
        this.#state = "normal";
        this.requestUpdate(false);
        this.#resolveReady({ width, height, name });
        return true;
      }
      case "normal": {
        const message = readServerMessage(queue, this.framebuffer);
        if (message === null) return false;
        if (message.type === "update") {
          this.#updatePending = false;
          this.seq++;
          this.#notify();
        }
        return true;
      }
      case "closed":
        return false;
    }
  }

  #chooseSecurity(offered: ReadonlyArray<number>): number {
    // With a password, VNC Authentication wins; a server that also offers None takes either.
    if (this.#password !== "" && offered.includes(SECURITY_VNC_AUTH)) return SECURITY_VNC_AUTH;
    if (offered.includes(SECURITY_NONE)) return SECURITY_NONE;
    if (offered.includes(SECURITY_VNC_AUTH)) {
      throw new Error("The VNC server asks for a password. Set it in Settings > Machines.");
    }
    throw new Error(
      `The VNC server offers no security type DevBench speaks (it offers ${offered.join(", ")}; DevBench speaks None and VNC Authentication). Turn off TLS or VeNCrypt for this display, and reach it only through SSH.`,
    );
  }

  #afterSecurityChosen(type: number): void {
    this.#securityType = type;
    if (type === SECURITY_VNC_AUTH) {
      this.#state = "challenge";
      return;
    }
    // Before 3.8 the server sends no SecurityResult for None.
    if (this.#version === "3.8") this.#state = "security-result";
    else this.#sendClientInit();
  }

  #authFailure(serverReason: string): string {
    const reason = serverReason.trim().replace(/\.$/, "");
    return this.#securityType === SECURITY_VNC_AUTH
      ? `The VNC server did not accept the password${reason ? `: ${reason}` : ""}. Check it in Settings > Machines.`
      : `The VNC server refused the connection${reason ? `: ${reason}` : ""}.`;
  }

  #sendClientInit(): void {
    this.#channel.write(clientInit(true));
    this.#state = "server-init";
  }
}
