import { describe, expect, it } from "@effect/vitest";

import {
  ByteQueue,
  clientCutText,
  Framebuffer,
  framebufferUpdateRequest,
  keyEvent,
  parseVersion,
  pointerEvent,
  readServerMessage,
  setEncodings,
  setPixelFormat,
  versionBanner,
} from "./rfb.ts";

const ascii = (text: string) => new TextEncoder().encode(text);

/** A FramebufferUpdate as a server sends it. */
function updateMessage(
  rects: ReadonlyArray<{
    readonly x: number;
    readonly y: number;
    readonly width: number;
    readonly height: number;
    readonly encoding: number;
    readonly data: Uint8Array;
  }>,
): Uint8Array {
  const size = 4 + rects.reduce((total, rect) => total + 12 + rect.data.length, 0);
  const out = new Uint8Array(size);
  const view = new DataView(out.buffer);
  view.setUint16(2, rects.length);
  let offset = 4;
  for (const rect of rects) {
    view.setUint16(offset, rect.x);
    view.setUint16(offset + 2, rect.y);
    view.setUint16(offset + 4, rect.width);
    view.setUint16(offset + 6, rect.height);
    view.setInt32(offset + 8, rect.encoding);
    out.set(rect.data, offset + 12);
    offset += 12 + rect.data.length;
  }
  return out;
}

/** `count` pixels of one colour, as B, G, R, X. */
const solid = (count: number, [red, green, blue]: readonly [number, number, number]) => {
  const out = new Uint8Array(count * 4);
  for (let index = 0; index < count; index++) out.set([blue, green, red, 0], index * 4);
  return out;
};

const rgbAt = (framebuffer: Framebuffer, x: number, y: number) => {
  const offset = (y * framebuffer.width + x) * 4;
  return [
    framebuffer.pixels[offset + 2],
    framebuffer.pixels[offset + 1],
    framebuffer.pixels[offset],
  ];
};

describe("RFB versions", () => {
  it("speaks the newest version both sides know", () => {
    expect(parseVersion(ascii("RFB 003.008\n"))).toBe("3.8");
    expect(parseVersion(ascii("RFB 003.889\n"))).toBe("3.8");
    expect(parseVersion(ascii("RFB 004.001\n"))).toBe("3.8");
    expect(parseVersion(ascii("RFB 003.007\n"))).toBe("3.7");
    expect(parseVersion(ascii("RFB 003.003\n"))).toBe("3.3");
    expect(parseVersion(ascii("RFB 003.005\n"))).toBe("3.3");
    expect(parseVersion(ascii("HTTP/1.1 400"))).toBeNull();
    expect(new TextDecoder().decode(versionBanner("3.7"))).toBe("RFB 003.007\n");
  });
});

describe("RFB client messages", () => {
  it("encodes pixel format, encodings and update requests", () => {
    const format = setPixelFormat();
    expect(format.length).toBe(20);
    expect(Array.from(format.subarray(0, 8))).toEqual([0, 0, 0, 0, 32, 24, 0, 1]);
    expect(Array.from(format.subarray(14, 17))).toEqual([16, 8, 0]);
    expect(Array.from(setEncodings([1, 0, -223]))).toEqual([
      2, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x21,
    ]);
    expect(
      Array.from(framebufferUpdateRequest(true, { x: 1, y: 2, width: 1920, height: 1080 })),
    ).toEqual([3, 1, 0, 1, 0, 2, 7, 128, 4, 56]);
  });

  it("encodes pointer and key events", () => {
    expect(Array.from(pointerEvent(300, 2, 5))).toEqual([5, 5, 1, 44, 0, 2]);
    expect(Array.from(pointerEvent(-4, 70000.2, 0))).toEqual([5, 0, 0, 0, 0xff, 0xff]);
    expect(Array.from(keyEvent(0xffe3, true))).toEqual([4, 1, 0, 0, 0, 0, 0xff, 0xe3]);
    expect(Array.from(keyEvent(0x61, false))).toEqual([4, 0, 0, 0, 0, 0, 0, 0x61]);
    expect(Array.from(clientCutText("a€"))).toEqual([6, 0, 0, 0, 0, 0, 0, 2, 0x61, 0x3f]);
  });
});

describe("RFB server messages", () => {
  it("waits for a whole update before drawing it", () => {
    const framebuffer = new Framebuffer(4, 2);
    const queue = new ByteQueue();
    const message = updateMessage([
      { x: 1, y: 0, width: 2, height: 2, encoding: 0, data: solid(4, [200, 100, 50]) },
    ]);
    queue.push(message.subarray(0, 20));
    expect(readServerMessage(queue, framebuffer)).toBeNull();
    expect(queue.length).toBe(20);
    queue.push(message.subarray(20));
    expect(readServerMessage(queue, framebuffer)).toEqual({ type: "update", rects: 1 });
    expect(queue.length).toBe(0);
    expect(rgbAt(framebuffer, 0, 0)).toEqual([0, 0, 0]);
    expect(rgbAt(framebuffer, 1, 0)).toEqual([200, 100, 50]);
    expect(rgbAt(framebuffer, 2, 1)).toEqual([200, 100, 50]);
    expect(rgbAt(framebuffer, 3, 1)).toEqual([0, 0, 0]);
  });

  it("copies rectangles, also when source and target overlap", () => {
    const framebuffer = new Framebuffer(3, 3);
    const queue = new ByteQueue();
    const column = (value: number) => solid(1, [value, value, value]);
    const rows = new Uint8Array(9 * 4);
    for (let y = 0; y < 3; y++) rows.set(column(y * 10 + 1), y * 3 * 4);
    queue.push(updateMessage([{ x: 0, y: 0, width: 3, height: 3, encoding: 0, data: rows }]));
    readServerMessage(queue, framebuffer);
    const source = new Uint8Array(4);
    new DataView(source.buffer).setUint16(0, 0);
    new DataView(source.buffer).setUint16(2, 0);
    // Moves rows 0-1 down by one: an overlapping copy.
    queue.push(updateMessage([{ x: 0, y: 1, width: 1, height: 2, encoding: 1, data: source }]));
    readServerMessage(queue, framebuffer);
    expect(rgbAt(framebuffer, 0, 0)).toEqual([1, 1, 1]);
    expect(rgbAt(framebuffer, 0, 1)).toEqual([1, 1, 1]);
    expect(rgbAt(framebuffer, 0, 2)).toEqual([11, 11, 11]);
  });

  it("resizes on DesktopSize and skips bells, colour maps and clipboard text", () => {
    const framebuffer = new Framebuffer(2, 2);
    const queue = new ByteQueue();
    queue.push(
      updateMessage([{ x: 0, y: 0, width: 8, height: 6, encoding: -223, data: new Uint8Array() }]),
    );
    queue.push(Uint8Array.of(2));
    queue.push(Uint8Array.of(1, 0, 0, 0, 0, 1, 1, 2, 3, 4, 5, 6));
    queue.push(Uint8Array.of(3, 0, 0, 0, 0, 0, 0, 2, 0x68, 0x69));
    expect(readServerMessage(queue, framebuffer)).toEqual({ type: "update", rects: 1 });
    expect([framebuffer.width, framebuffer.height]).toEqual([8, 6]);
    expect(readServerMessage(queue, framebuffer)).toEqual({ type: "bell" });
    expect(readServerMessage(queue, framebuffer)).toEqual({ type: "colour-map" });
    expect(readServerMessage(queue, framebuffer)).toEqual({ type: "cut-text", text: "hi" });
    expect(queue.length).toBe(0);
  });

  it("refuses encodings it did not ask for", () => {
    const queue = new ByteQueue();
    queue.push(
      updateMessage([{ x: 0, y: 0, width: 1, height: 1, encoding: 7, data: new Uint8Array() }]),
    );
    expect(() => readServerMessage(queue, new Framebuffer(1, 1))).toThrow(
      "which was not asked for",
    );
  });

  it("keeps bytes in order across many small pushes", () => {
    const queue = new ByteQueue();
    const data = Uint8Array.from({ length: 200_000 }, (_, index) => index & 0xff);
    for (let offset = 0; offset < data.length; offset += 777) {
      queue.push(data.subarray(offset, offset + 777));
      if (queue.length > 5000) queue.skip(3000);
    }
    const rest = queue.take(queue.length);
    expect(rest[rest.length - 1]).toBe(data[data.length - 1]);
  });
});
