/** RFB (VNC) wire format, RFC 6143: the messages DevBench's client sends and the ones it reads. */

export const SECURITY_NONE = 1;
export const SECURITY_VNC_AUTH = 2;

export const ENCODING_RAW = 0;
export const ENCODING_COPY_RECT = 1;
export const ENCODING_DESKTOP_SIZE = -223;

/** Pointer button mask bits. */
export const BUTTON_LEFT = 1;
export const BUTTON_MIDDLE = 2;
export const BUTTON_RIGHT = 4;
export const WHEEL_UP = 8;
export const WHEEL_DOWN = 16;
export const WHEEL_LEFT = 32;
export const WHEEL_RIGHT = 64;

export type RfbVersion = "3.3" | "3.7" | "3.8";

/** The server's banner, `RFB 003.008\n`, as the newest version both sides speak. */
export function parseVersion(banner: Uint8Array): RfbVersion | null {
  const text = new TextDecoder("latin1").decode(banner);
  const match = /^RFB (\d{3})\.(\d{3})\n$/.exec(text);
  if (match === null) return null;
  const major = Number(match[1]);
  const minor = Number(match[2]);
  if (major < 3) return null;
  if (major > 3 || minor >= 8) return "3.8";
  if (minor === 7) return "3.7";
  // 3.5 and other odd minors from old servers speak 3.3.
  return "3.3";
}

export const versionBanner = (version: RfbVersion) =>
  new TextEncoder().encode(`RFB 003.00${version.slice(2)}\n`);

/** 32 bits per pixel, little endian, red in bits 16-23: B, G, R, X in memory. */
const PIXEL_FORMAT = Uint8Array.of(
  32, // bits per pixel
  24, // depth
  0, // big endian
  1, // true colour
  0,
  255, // red max
  0,
  255, // green max
  0,
  255, // blue max
  16, // red shift
  8, // green shift
  0, // blue shift
  0,
  0,
  0,
);

export const clientInit = (shared: boolean) => Uint8Array.of(shared ? 1 : 0);

export function setPixelFormat(): Uint8Array {
  const out = new Uint8Array(20);
  out.set(PIXEL_FORMAT, 4);
  return out;
}

export function setEncodings(encodings: ReadonlyArray<number>): Uint8Array {
  const out = new Uint8Array(4 + encodings.length * 4);
  const view = new DataView(out.buffer);
  out[0] = 2;
  view.setUint16(2, encodings.length);
  encodings.forEach((encoding, index) => view.setInt32(4 + index * 4, encoding));
  return out;
}

export function framebufferUpdateRequest(
  incremental: boolean,
  rect: { readonly x: number; readonly y: number; readonly width: number; readonly height: number },
): Uint8Array {
  const out = new Uint8Array(10);
  const view = new DataView(out.buffer);
  out[0] = 3;
  out[1] = incremental ? 1 : 0;
  view.setUint16(2, rect.x);
  view.setUint16(4, rect.y);
  view.setUint16(6, rect.width);
  view.setUint16(8, rect.height);
  return out;
}

export function keyEvent(keysym: number, down: boolean): Uint8Array {
  const out = new Uint8Array(8);
  const view = new DataView(out.buffer);
  out[0] = 4;
  out[1] = down ? 1 : 0;
  view.setUint32(4, keysym >>> 0);
  return out;
}

export function pointerEvent(x: number, y: number, buttons: number): Uint8Array {
  const out = new Uint8Array(6);
  const view = new DataView(out.buffer);
  out[0] = 5;
  out[1] = buttons & 0xff;
  view.setUint16(2, Math.max(0, Math.min(0xffff, Math.round(x))));
  view.setUint16(4, Math.max(0, Math.min(0xffff, Math.round(y))));
  return out;
}

/** RFB clipboard text is Latin-1; other characters become "?". */
export function clientCutText(text: string): Uint8Array {
  const out = new Uint8Array(8 + text.length);
  const view = new DataView(out.buffer);
  out[0] = 6;
  view.setUint32(4, text.length);
  for (let index = 0; index < text.length; index++) {
    const code = text.charCodeAt(index);
    out[8 + index] = code <= 0xff ? code : 0x3f;
  }
  return out;
}

export interface ServerInit {
  readonly width: number;
  readonly height: number;
  readonly name: string;
}

/** A growable byte queue: the socket appends, the parser reads from the front. */
export class ByteQueue {
  #buffer = new Uint8Array(64 * 1024);
  #start = 0;
  #end = 0;

  get length(): number {
    return this.#end - this.#start;
  }

  push(chunk: Uint8Array): void {
    if (this.#end + chunk.length > this.#buffer.length) {
      const length = this.length;
      const needed = length + chunk.length;
      if (needed <= this.#buffer.length) {
        this.#buffer.copyWithin(0, this.#start, this.#end);
      } else {
        const next = new Uint8Array(Math.max(needed, this.#buffer.length * 2));
        next.set(this.#buffer.subarray(this.#start, this.#end));
        this.#buffer = next;
      }
      this.#start = 0;
      this.#end = length;
    }
    this.#buffer.set(chunk, this.#end);
    this.#end += chunk.length;
  }

  u8(offset: number): number {
    return this.#buffer[this.#start + offset]!;
  }

  u16(offset: number): number {
    return (this.u8(offset) << 8) | this.u8(offset + 1);
  }

  u32(offset: number): number {
    return ((this.u16(offset) << 16) >>> 0) + this.u16(offset + 2);
  }

  s32(offset: number): number {
    return this.u32(offset) | 0;
  }

  /** A view of bytes at `offset`; valid until the next push. */
  view(offset: number, length: number): Uint8Array {
    return this.#buffer.subarray(this.#start + offset, this.#start + offset + length);
  }

  take(length: number): Uint8Array {
    const out = this.view(0, length).slice();
    this.skip(length);
    return out;
  }

  skip(length: number): void {
    this.#start += length;
    if (this.#start === this.#end) {
      this.#start = 0;
      this.#end = 0;
    }
  }
}

/** The screen as the server last drew it, four bytes per pixel in `PIXEL_FORMAT`. */
export class Framebuffer {
  width: number;
  height: number;
  pixels: Uint8Array;

  constructor(width: number, height: number) {
    this.width = width;
    this.height = height;
    this.pixels = new Uint8Array(width * height * 4);
  }

  resize(width: number, height: number): void {
    this.width = width;
    this.height = height;
    this.pixels = new Uint8Array(width * height * 4);
  }

  putRaw(x: number, y: number, width: number, height: number, data: Uint8Array): void {
    const columns = Math.min(width, this.width - x);
    if (columns <= 0) return;
    for (let row = 0; row < height && y + row < this.height; row++) {
      const source = row * width * 4;
      this.pixels.set(
        data.subarray(source, source + columns * 4),
        ((y + row) * this.width + x) * 4,
      );
    }
  }

  copyRect(
    x: number,
    y: number,
    width: number,
    height: number,
    sourceX: number,
    sourceY: number,
  ): void {
    const columns = Math.min(width, this.width - x, this.width - sourceX);
    const rows = Math.min(height, this.height - y, this.height - sourceY);
    if (columns <= 0 || rows <= 0) return;
    const stride = this.width * 4;
    // Overlapping copies read rows in the direction that has not been overwritten yet.
    const downward = y > sourceY;
    for (let step = 0; step < rows; step++) {
      const row = downward ? rows - 1 - step : step;
      const from = (sourceY + row) * stride + sourceX * 4;
      this.pixels.copyWithin((y + row) * stride + x * 4, from, from + columns * 4);
    }
  }

  /** Three bytes per pixel, red first. */
  toRgb(): { readonly width: number; readonly height: number; readonly pixels: Uint8Array } {
    const count = this.width * this.height;
    const rgb = new Uint8Array(count * 3);
    for (let index = 0; index < count; index++) {
      rgb[index * 3] = this.pixels[index * 4 + 2]!;
      rgb[index * 3 + 1] = this.pixels[index * 4 + 1]!;
      rgb[index * 3 + 2] = this.pixels[index * 4]!;
    }
    return { width: this.width, height: this.height, pixels: rgb };
  }
}

export type ServerMessage =
  | { readonly type: "update"; readonly rects: number }
  | { readonly type: "bell" }
  | { readonly type: "cut-text"; readonly text: string }
  | { readonly type: "colour-map" };

/**
 * Reads one server message from the front of `queue` into `framebuffer`, or returns null and
 * consumes nothing while the message is incomplete.
 */
export function readServerMessage(
  queue: ByteQueue,
  framebuffer: Framebuffer,
): ServerMessage | null {
  if (queue.length < 1) return null;
  const type = queue.u8(0);
  switch (type) {
    case 0: {
      if (queue.length < 4) return null;
      const count = queue.u16(2);
      // First pass: is the whole update here? Raw rectangles can be megabytes.
      let offset = 4;
      for (let index = 0; index < count; index++) {
        if (queue.length < offset + 12) return null;
        const width = queue.u16(offset + 4);
        const height = queue.u16(offset + 6);
        const encoding = queue.s32(offset + 8);
        offset += 12;
        if (encoding === ENCODING_RAW) offset += width * height * 4;
        else if (encoding === ENCODING_COPY_RECT) offset += 4;
        else if (encoding !== ENCODING_DESKTOP_SIZE) {
          throw new Error(`The VNC server sent encoding ${encoding}, which was not asked for.`);
        }
      }
      if (queue.length < offset) return null;
      offset = 4;
      for (let index = 0; index < count; index++) {
        const x = queue.u16(offset);
        const y = queue.u16(offset + 2);
        const width = queue.u16(offset + 4);
        const height = queue.u16(offset + 6);
        const encoding = queue.s32(offset + 8);
        offset += 12;
        if (encoding === ENCODING_RAW) {
          const size = width * height * 4;
          framebuffer.putRaw(x, y, width, height, queue.view(offset, size));
          offset += size;
        } else if (encoding === ENCODING_COPY_RECT) {
          framebuffer.copyRect(x, y, width, height, queue.u16(offset), queue.u16(offset + 2));
          offset += 4;
        } else {
          framebuffer.resize(width, height);
        }
      }
      queue.skip(offset);
      return { type: "update", rects: count };
    }
    case 1: {
      if (queue.length < 6) return null;
      const size = 6 + queue.u16(4) * 6;
      if (queue.length < size) return null;
      queue.skip(size);
      return { type: "colour-map" };
    }
    case 2:
      queue.skip(1);
      return { type: "bell" };
    case 3: {
      if (queue.length < 8) return null;
      const size = 8 + queue.u32(4);
      if (queue.length < size) return null;
      const text = new TextDecoder("latin1").decode(queue.view(8, size - 8));
      queue.skip(size);
      return { type: "cut-text", text };
    }
    default:
      throw new Error(`The VNC server sent unknown message type ${type}.`);
  }
}
