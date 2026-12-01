import * as NodeZlib from "node:zlib";

/** Long edge of a screenshot handed to an agent; larger frames cost context without helping it. */
export const MAX_SCREENSHOT_EDGE = 1600;

const PNG_SIGNATURE = Uint8Array.of(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a);

export interface RgbImage {
  readonly width: number;
  readonly height: number;
  /** Three bytes per pixel, rows top to bottom. */
  readonly pixels: Uint8Array;
}

export interface PngImage {
  readonly png: Uint8Array;
  readonly width: number;
  readonly height: number;
  /** The screen's own size, before scaling down. */
  readonly screen: { readonly width: number; readonly height: number };
}

const isPng = (bytes: Uint8Array) =>
  bytes.length >= 24 && PNG_SIGNATURE.every((byte, index) => bytes[index] === byte);

function pngSize(bytes: Uint8Array): { readonly width: number; readonly height: number } {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return { width: view.getUint32(16), height: view.getUint32(20) };
}

const isWhitespace = (byte: number) =>
  byte === 0x20 || byte === 0x09 || byte === 0x0a || byte === 0x0d;

/** A binary PPM (P6), as QEMU writes it for `virsh screenshot`. 16-bit samples keep their high byte. */
export function decodePpm(bytes: Uint8Array): RgbImage {
  let offset = 0;
  const token = () => {
    for (;;) {
      while (offset < bytes.length && isWhitespace(bytes[offset]!)) offset++;
      if (bytes[offset] !== 0x23) break;
      while (offset < bytes.length && bytes[offset] !== 0x0a) offset++;
    }
    const start = offset;
    while (offset < bytes.length && !isWhitespace(bytes[offset]!)) offset++;
    return new TextDecoder().decode(bytes.subarray(start, offset));
  };
  if (token() !== "P6") throw new Error("Not a binary PPM image.");
  const width = Number(token());
  const height = Number(token());
  const maxValue = Number(token());
  if (
    !Number.isInteger(width) ||
    !Number.isInteger(height) ||
    width <= 0 ||
    height <= 0 ||
    !Number.isInteger(maxValue) ||
    maxValue <= 0 ||
    maxValue > 65535
  ) {
    throw new Error("The PPM header is not valid.");
  }
  // Exactly one whitespace byte separates the header from the samples.
  offset++;
  const sampleBytes = maxValue > 255 ? 2 : 1;
  const expected = width * height * 3 * sampleBytes;
  if (bytes.length - offset < expected) throw new Error("The PPM image is cut short.");
  const samples = bytes.subarray(offset, offset + expected);
  if (sampleBytes === 1 && maxValue === 255) return { width, height, pixels: samples };
  const pixels = new Uint8Array(width * height * 3);
  for (let index = 0; index < pixels.length; index++) {
    const sample =
      sampleBytes === 2 ? (samples[index * 2]! << 8) | samples[index * 2 + 1]! : samples[index]!;
    pixels[index] = Math.round((sample * 255) / maxValue);
  }
  return { width, height, pixels };
}

/** Area-averages `image` so its long edge is at most `maxEdge`. */
export function downscale(image: RgbImage, maxEdge: number): RgbImage {
  const scale = Math.max(image.width, image.height) / maxEdge;
  if (scale <= 1) return image;
  const width = Math.max(1, Math.round(image.width / scale));
  const height = Math.max(1, Math.round(image.height / scale));
  const pixels = new Uint8Array(width * height * 3);
  for (let y = 0; y < height; y++) {
    const top = Math.floor((y * image.height) / height);
    const bottom = Math.max(top + 1, Math.floor(((y + 1) * image.height) / height));
    for (let x = 0; x < width; x++) {
      const left = Math.floor((x * image.width) / width);
      const right = Math.max(left + 1, Math.floor(((x + 1) * image.width) / width));
      let red = 0;
      let green = 0;
      let blue = 0;
      for (let sourceY = top; sourceY < bottom; sourceY++) {
        let index = (sourceY * image.width + left) * 3;
        for (let sourceX = left; sourceX < right; sourceX++) {
          red += image.pixels[index]!;
          green += image.pixels[index + 1]!;
          blue += image.pixels[index + 2]!;
          index += 3;
        }
      }
      const count = (bottom - top) * (right - left);
      const target = (y * width + x) * 3;
      pixels[target] = Math.round(red / count);
      pixels[target + 1] = Math.round(green / count);
      pixels[target + 2] = Math.round(blue / count);
    }
  }
  return { width, height, pixels };
}

const chunk = (type: string, data: Uint8Array) => {
  const out = new Uint8Array(12 + data.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  out.set(new TextEncoder().encode(type), 4);
  out.set(data, 8);
  view.setUint32(8 + data.length, NodeZlib.crc32(out.subarray(4, 8 + data.length)));
  return out;
};

/**
 * An 8-bit RGB PNG. Rows use the Sub filter, which suits flat screen content. A live view trades
 * size for speed with a lower `level`.
 */
export function encodePng(image: RgbImage, level = 6): Uint8Array {
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, image.width);
  view.setUint32(4, image.height);
  header[8] = 8;
  header[9] = 2;
  const stride = image.width * 3;
  const raw = new Uint8Array((stride + 1) * image.height);
  for (let y = 0; y < image.height; y++) {
    const row = y * (stride + 1);
    raw[row] = 1;
    const source = y * stride;
    for (let index = 0; index < stride; index++) {
      const left = index >= 3 ? image.pixels[source + index - 3]! : 0;
      raw[row + 1 + index] = (image.pixels[source + index]! - left) & 0xff;
    }
  }
  const parts = [
    PNG_SIGNATURE,
    chunk("IHDR", header),
    chunk("IDAT", NodeZlib.deflateSync(raw, { level })),
    chunk("IEND", new Uint8Array(0)),
  ];
  const png = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
  let offset = 0;
  for (const part of parts) {
    png.set(part, offset);
    offset += part.length;
  }
  return png;
}

/**
 * What `virsh screenshot` wrote, as a PNG no larger than `MAX_SCREENSHOT_EDGE`. QEMU writes PPM;
 * a PNG it may write instead passes through unscaled.
 */
export function screenshotToPng(bytes: Uint8Array): PngImage {
  if (isPng(bytes)) {
    const size = pngSize(bytes);
    return { png: bytes, ...size, screen: size };
  }
  return rgbToPng(decodePpm(bytes), MAX_SCREENSHOT_EDGE);
}

/** `image` as a PNG no larger than `maxEdge`. */
export function rgbToPng(image: RgbImage, maxEdge: number, level = 6): PngImage {
  const scaled = downscale(image, maxEdge);
  return {
    png: encodePng(scaled, level),
    width: scaled.width,
    height: scaled.height,
    screen: { width: image.width, height: image.height },
  };
}
