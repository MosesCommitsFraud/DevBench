import { describe, expect, it } from "@effect/vitest";

import { vncAuthResponse } from "./des.ts";
import { RfbClient } from "./RfbClient.ts";

const ascii = (text: string) => new TextEncoder().encode(text);

const serverInit = (width: number, height: number, name: string) => {
  const out = new Uint8Array(24 + name.length);
  const view = new DataView(out.buffer);
  view.setUint16(0, width);
  view.setUint16(2, height);
  view.setUint32(20, name.length);
  out.set(ascii(name), 24);
  return out;
};

const u32 = (value: number) => {
  const out = new Uint8Array(4);
  new DataView(out.buffer).setUint32(0, value);
  return out;
};

/** A client wired to a recording channel, as the server side of a test sees it. */
const connect = (password = "") => {
  const written: Array<Uint8Array> = [];
  let closed = false;
  const client = new RfbClient(
    {
      write: (bytes) => void written.push(bytes),
      close: () => {
        closed = true;
      },
    },
    { password },
  );
  return {
    client,
    written,
    isClosed: () => closed,
    /** Everything the client wrote since the last call. */
    drain: () => written.splice(0).map((bytes) => Array.from(bytes)),
  };
};

describe("RfbClient handshake", () => {
  it("logs in with VNC Authentication on 3.8 and asks for the whole screen", async () => {
    const { client, drain } = connect("password");
    client.receive(ascii("RFB 003.008\n"));
    expect(drain()).toEqual([Array.from(ascii("RFB 003.008\n"))]);
    client.receive(Uint8Array.of(2, 1, 2));
    expect(drain()).toEqual([[2]]);
    const challenge = Uint8Array.from({ length: 16 }, (_, index) => index);
    client.receive(challenge);
    expect(drain()).toEqual([Array.from(vncAuthResponse("password", challenge))]);
    client.receive(u32(0));
    expect(drain()).toEqual([[1]]);
    client.receive(serverInit(1024, 768, "win11"));
    await expect(client.ready).resolves.toEqual({ width: 1024, height: 768, name: "win11" });
    const [pixelFormat, encodings, request] = drain();
    expect(pixelFormat?.[0]).toBe(0);
    expect(encodings?.[0]).toBe(2);
    expect(request).toEqual([3, 0, 0, 0, 0, 0, 4, 0, 3, 0]);
  });

  it("uses None without a password, and skips SecurityResult before 3.8", async () => {
    const { client, drain } = connect();
    client.receive(ascii("RFB 003.007\n"));
    client.receive(Uint8Array.of(2, 2, 1));
    expect(drain()).toEqual([Array.from(ascii("RFB 003.007\n")), [1], [1]]);
    client.receive(serverInit(640, 480, "vm"));
    await expect(client.ready).resolves.toMatchObject({ width: 640, height: 480 });
  });

  it("reads the 3.3 security type the server picks", async () => {
    const { client, drain } = connect("secret");
    client.receive(ascii("RFB 003.003\n"));
    client.receive(u32(2));
    client.receive(new Uint8Array(16));
    client.receive(u32(0));
    client.receive(serverInit(800, 600, ""));
    await expect(client.ready).resolves.toMatchObject({ width: 800 });
    expect(drain()[0]).toEqual(Array.from(ascii("RFB 003.003\n")));
  });

  it("says why a password was refused, with the server's reason on 3.8", async () => {
    const { client, isClosed } = connect("wrong");
    client.receive(ascii("RFB 003.008\n"));
    client.receive(Uint8Array.of(1, 2));
    client.receive(new Uint8Array(16));
    client.receive(Uint8Array.of(...u32(1), ...u32(22), ...ascii("Authentication faile")));
    client.receive(ascii("d."));
    await expect(client.ready).rejects.toThrow(
      "did not accept the password: Authentication failed. Check it",
    );
    expect(isClosed()).toBe(true);
  });

  it("asks for a password the server needs, and refuses security it does not speak", async () => {
    const needsPassword = connect();
    needsPassword.client.receive(ascii("RFB 003.008\n"));
    needsPassword.client.receive(Uint8Array.of(1, 2));
    await expect(needsPassword.client.ready).rejects.toThrow("asks for a password");

    const tlsOnly = connect("x");
    tlsOnly.client.receive(ascii("RFB 003.008\n"));
    tlsOnly.client.receive(Uint8Array.of(1, 19));
    await expect(tlsOnly.client.ready).rejects.toThrow("no security type DevBench speaks");
  });

  it("passes on the server's refusal", async () => {
    const { client } = connect();
    client.receive(ascii("RFB 003.008\n"));
    client.receive(Uint8Array.of(0, ...u32(4), ...ascii("busy")));
    await expect(client.ready).rejects.toThrow("refused the connection: busy");
  });

  it("rejects what is not a VNC server", async () => {
    const { client } = connect();
    client.receive(ascii("SSH-2.0-Open"));
    await expect(client.ready).rejects.toThrow("not a VNC server");
  });
});

describe("RfbClient updates and input", () => {
  const ready = async () => {
    const session = connect();
    session.client.receive(ascii("RFB 003.008\n"));
    session.client.receive(Uint8Array.of(1, 1));
    session.client.receive(u32(0));
    session.client.receive(serverInit(2, 1, ""));
    await session.client.ready;
    session.drain();
    return session;
  };

  const rawUpdate = Uint8Array.of(
    0,
    0,
    0,
    1, // update, one rect
    0,
    0,
    0,
    0,
    0,
    2,
    0,
    1,
    0,
    0,
    0,
    0, // 2x1 at 0,0, raw
    10,
    20,
    30,
    0,
    40,
    50,
    60,
    0,
  );

  it("counts whole updates and tells listeners after each", async () => {
    const { client } = await ready();
    const seen: Array<number> = [];
    const off = client.onChange(() => void seen.push(client.seq));
    client.receive(rawUpdate.subarray(0, 10));
    expect(seen).toEqual([]);
    client.receive(rawUpdate.subarray(10));
    expect(seen).toEqual([1]);
    expect(client.framebuffer.toRgb().pixels).toEqual(Uint8Array.of(30, 20, 10, 60, 50, 40));
    off();
    client.receive(rawUpdate);
    expect(seen).toEqual([1]);
    expect(client.seq).toBe(2);
  });

  it("keeps one incremental request outstanding at a time", async () => {
    const { client, drain } = await ready();
    client.receive(rawUpdate);
    client.requestUpdate(true);
    client.requestUpdate(true);
    expect(drain()).toEqual([[3, 1, 0, 0, 0, 0, 0, 2, 0, 1]]);
    client.receive(rawUpdate);
    client.requestUpdate(true);
    expect(drain()).toHaveLength(1);
  });

  it("sends pointer events inside the screen and key events", async () => {
    const { client, drain } = await ready();
    client.pointer(9, -3, 1);
    client.key(0xff0d, true);
    expect(drain()).toEqual([
      [5, 1, 0, 1, 0, 0],
      [4, 1, 0, 0, 0, 0, 0xff, 0x0d],
    ]);
  });

  it("tells listeners and refuses input once the connection ends", async () => {
    const { client } = await ready();
    let told = 0;
    client.onChange(() => void told++);
    client.end("ssh exited");
    expect(told).toBe(1);
    expect(client.closedReason).toBe("ssh exited");
    expect(() => client.key(0x61, true)).toThrow("ssh exited");
  });
});
