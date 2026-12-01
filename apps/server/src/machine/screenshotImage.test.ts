import * as NodeZlib from "node:zlib";

import { describe, expect, it } from "@effect/vitest";

import {
  MAX_SCREENSHOT_EDGE,
  decodePpm,
  downscale,
  encodePng,
  screenshotToPng,
} from "./screenshotImage.ts";

const ppm = (header: string, samples: ArrayLike<number>) => {
  const head = new TextEncoder().encode(header);
  const out = new Uint8Array(head.length + samples.length);
  out.set(head);
  out.set(samples, head.length);
  return out;
};

/** Reads back an 8-bit RGB PNG written by `encodePng`, undoing its Sub filter. */
const readPng = (png: Uint8Array) => {
  const view = new DataView(png.buffer, png.byteOffset, png.byteLength);
  let offset = 8;
  let width = 0;
  let height = 0;
  const data: Array<Uint8Array> = [];
  while (offset < png.length) {
    const length = view.getUint32(offset);
    const type = new TextDecoder().decode(png.subarray(offset + 4, offset + 8));
    const body = png.subarray(offset + 8, offset + 8 + length);
    expect(view.getUint32(offset + 8 + length)).toBe(
      NodeZlib.crc32(png.subarray(offset + 4, offset + 8 + length)),
    );
    if (type === "IHDR") {
      width = new DataView(body.buffer, body.byteOffset).getUint32(0);
      height = new DataView(body.buffer, body.byteOffset).getUint32(4);
    }
    if (type === "IDAT") data.push(body);
    offset += 12 + length;
  }
  const raw = NodeZlib.inflateSync(Buffer.concat(data));
  const stride = width * 3;
  const pixels = new Uint8Array(stride * height);
  for (let y = 0; y < height; y++) {
    expect(raw[y * (stride + 1)]).toBe(1);
    for (let x = 0; x < stride; x++) {
      const left = x >= 3 ? pixels[y * stride + x - 3]! : 0;
      pixels[y * stride + x] = (raw[y * (stride + 1) + 1 + x]! + left) & 0xff;
    }
  }
  return { width, height, pixels };
};

describe("screenshot conversion", () => {
  it("turns QEMU's PPM into a PNG with the same pixels", () => {
    const samples = [255, 0, 0, 0, 255, 0, 0, 0, 255, 10, 20, 30, 200, 100, 50, 0, 0, 0];
    const png = screenshotToPng(ppm("P6\n# written by QEMU\n3 2\n255\n", samples));
    expect({ width: png.width, height: png.height }).toEqual({ width: 3, height: 2 });
    expect(png.screen).toEqual({ width: 3, height: 2 });
    expect(readPng(png.png)).toEqual({ width: 3, height: 2, pixels: Uint8Array.from(samples) });
  });

  it("scales 16-bit samples to 8 bits", () => {
    const image = decodePpm(ppm("P6 1 1 65535\n", [0xff, 0xff, 0x80, 0x00, 0x00, 0x00]));
    expect([...image.pixels]).toEqual([255, 128, 0]);
  });

  it("rejects what is not a complete binary PPM", () => {
    expect(() => decodePpm(new TextEncoder().encode("P3\n1 1\n255\n0 0 0\n"))).toThrow();
    expect(() => decodePpm(ppm("P6\n2 2\n255\n", [1, 2, 3]))).toThrow("cut short");
    expect(() => screenshotToPng(new Uint8Array([1, 2, 3]))).toThrow();
  });

  it("averages a large frame down to the long-edge limit and passes a PNG through", () => {
    const width = MAX_SCREENSHOT_EDGE * 2;
    const pixels = new Uint8Array(width * 2 * 3);
    // Alternate black and white columns: each 2x2 block averages to mid grey.
    for (let index = 0; index < width * 2; index++) {
      pixels.fill(index % 2 === 0 ? 0 : 255, index * 3, index * 3 + 3);
    }
    const small = downscale({ width, height: 2, pixels }, MAX_SCREENSHOT_EDGE);
    expect({ width: small.width, height: small.height }).toEqual({
      width: MAX_SCREENSHOT_EDGE,
      height: 1,
    });
    expect(new Set(small.pixels)).toEqual(new Set([128]));

    const png = encodePng(small);
    expect(screenshotToPng(png)).toEqual({
      png,
      width: MAX_SCREENSHOT_EDGE,
      height: 1,
      screen: { width: MAX_SCREENSHOT_EDGE, height: 1 },
    });
  });
});
