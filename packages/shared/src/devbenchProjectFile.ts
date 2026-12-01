import * as Exit from "effect/Exit";
import * as Schema from "effect/Schema";

import { DevBenchProjectFile } from "@devbench/contracts";

import { fromLenientJson } from "./schemaJson.ts";

export const DevBenchProjectFileFromJson = fromLenientJson(DevBenchProjectFile);

const decodeDevBenchProjectFile = Schema.decodeExit(DevBenchProjectFileFromJson);

export function parseDevBenchProjectFile(contents: string): DevBenchProjectFile | null {
  const decoded = decodeDevBenchProjectFile(contents);
  return Exit.isSuccess(decoded) ? decoded.value : null;
}
