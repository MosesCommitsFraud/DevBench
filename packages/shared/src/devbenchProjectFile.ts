import * as Exit from "effect/Exit";
import * as Schema from "effect/Schema";

import { DevBenchProjectFile } from "@devbench/contracts";

import { fromLenientJson } from "./schemaJson.ts";

export const DevBenchProjectFileFromJson = fromLenientJson(DevBenchProjectFile);

const decodeT3ProjectFile = Schema.decodeExit(DevBenchProjectFileFromJson);

export function parseT3ProjectFile(contents: string): DevBenchProjectFile | null {
  const decoded = decodeT3ProjectFile(contents);
  return Exit.isSuccess(decoded) ? decoded.value : null;
}
