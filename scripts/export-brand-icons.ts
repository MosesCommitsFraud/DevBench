#!/usr/bin/env node
// Renders every app, installer and web icon from the SVG sources in assets/brand.
//
//   node scripts/export-brand-icons.ts          write the icons
//   node scripts/export-brand-icons.ts --check  fail if a written icon is out of date

import * as NodeRuntime from "@effect/platform-node/NodeRuntime";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import { Command, Flag } from "effect/cli";
import sharp from "sharp";

import { BRAND_ASSET_PATHS } from "./lib/brand-assets.ts";
import { encodePngIco, WINDOWS_ICON_SIZES } from "./lib/icon-export.ts";

type OutputSize = number | "ico";

interface Variant {
  readonly source: string;
  readonly outputs: ReadonlyArray<readonly [path: string, size: OutputSize]>;
}

const VARIANTS: ReadonlyArray<Variant> = [
  {
    source: BRAND_ASSET_PATHS.productionIconSvg,
    outputs: [
      [BRAND_ASSET_PATHS.productionMacIconPng, 1024],
      [BRAND_ASSET_PATHS.productionWindowsIconIco, "ico"],
      [BRAND_ASSET_PATHS.productionWebFaviconIco, "ico"],
      [BRAND_ASSET_PATHS.productionWebFavicon16Png, 16],
      [BRAND_ASSET_PATHS.productionWebFavicon32Png, 32],
      [BRAND_ASSET_PATHS.productionWebAppleTouchIconPng, 180],
      [BRAND_ASSET_PATHS.productionWebIcon192Png, 192],
      [BRAND_ASSET_PATHS.productionWebIcon512Png, 512],
    ],
  },
  {
    source: BRAND_ASSET_PATHS.developmentIconSvg,
    outputs: [
      [BRAND_ASSET_PATHS.developmentDesktopIconPng, 1024],
      [BRAND_ASSET_PATHS.developmentWindowsIconIco, "ico"],
      [BRAND_ASSET_PATHS.developmentWebFaviconIco, "ico"],
      [BRAND_ASSET_PATHS.developmentWebFavicon16Png, 16],
      [BRAND_ASSET_PATHS.developmentWebFavicon32Png, 32],
      [BRAND_ASSET_PATHS.developmentWebAppleTouchIconPng, 180],
      [BRAND_ASSET_PATHS.developmentWebIcon192Png, 192],
      [BRAND_ASSET_PATHS.developmentWebIcon512Png, 512],
    ],
  },
];

const renderPng = (svg: Uint8Array, size: number) =>
  Effect.promise(() =>
    // The sources use a 256 px viewBox; raise the density so large renditions stay sharp.
    sharp(svg, { density: Math.max(72, Math.ceil((72 * size) / 256)) })
      .resize(size, size)
      .png({ compressionLevel: 9 })
      .toBuffer(),
  );

const render = (svg: Uint8Array, size: OutputSize) =>
  size === "ico"
    ? Effect.forEach(WINDOWS_ICON_SIZES, (iconSize) =>
        Effect.map(renderPng(svg, iconSize), (contents) => ({ size: iconSize, contents })),
      ).pipe(Effect.map(encodePngIco))
    : renderPng(svg, size);

export class BrandIconsOutOfDateError extends Schema.TaggedError<BrandIconsOutOfDateError>()(
  "BrandIconsOutOfDateError",
  { paths: Schema.Array(Schema.String) },
) {
  override get message(): string {
    return `Out of date, run pnpm icons:export: ${this.paths.join(", ")}`;
  }
}

const sameBytes = (a: Uint8Array, b: Uint8Array) =>
  a.length === b.length && a.every((byte, index) => byte === b[index]);

export const exportBrandIcons = Effect.fn("exportBrandIcons")(function* (check: boolean) {
  const fs = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const repoRoot = yield* path.fromFileUrl(new URL("..", import.meta.url));
  const stale: Array<string> = [];

  for (const variant of VARIANTS) {
    const svg = yield* fs.readFile(path.join(repoRoot, variant.source));
    for (const [relativePath, size] of variant.outputs) {
      const contents = yield* render(svg, size);
      const target = path.join(repoRoot, relativePath);
      if (check) {
        const current = yield* fs.readFile(target).pipe(Effect.option);
        if (current._tag === "None" || !sameBytes(current.value, contents)) {
          stale.push(relativePath);
        }
        continue;
      }
      yield* fs.makeDirectory(path.dirname(target), { recursive: true });
      yield* fs.writeFile(target, contents);
      yield* Effect.log(`wrote ${relativePath}`);
    }
  }

  if (stale.length > 0) {
    return yield* new BrandIconsOutOfDateError({ paths: stale });
  }
});

export const exportBrandIconsCommand = Command.make(
  "export-brand-icons",
  {
    check: Flag.Boolean("check").pipe(
      Flag.withDescription("Fail when a rendered icon differs from its SVG source."),
    ),
  },
  ({ check }) => exportBrandIcons(check),
).pipe(Command.withDescription("Render the app, installer and web icons from assets/brand."));

if (import.meta.main) {
  Command.run(exportBrandIconsCommand, { version: "0.0.0" }).pipe(
    Effect.provide(NodeServices.layer),
    NodeRuntime.runMain,
  );
}
