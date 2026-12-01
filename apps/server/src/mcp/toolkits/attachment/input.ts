import { ChatFileAttachment, ChatImageAttachment } from "@devbench/contracts";
import * as Schema from "effect/Schema";

export const McpAttachmentInput = Schema.Union([ChatImageAttachment, ChatFileAttachment]);
