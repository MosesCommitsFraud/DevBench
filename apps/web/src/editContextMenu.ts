import type { ContextMenuItem } from "@devbench/contracts";
import { msg } from "gt-react";

import { showContextMenuFallback } from "./contextMenuFallback";
import { m } from "./i18n/messages";

type EditAction =
  | "cut"
  | "copy"
  | "paste"
  | "select-all"
  | "copy-link"
  | "copy-email"
  | "copy-image";

type TextField = HTMLInputElement | HTMLTextAreaElement;

const TEXT_INPUT_TYPES = new Set(["text", "search", "url", "tel", "email", "password", ""]);

export interface EditTarget {
  readonly field: TextField | null;
  readonly editable: HTMLElement | null;
  readonly selectedText: string;
  readonly link: string | null;
  readonly email: string | null;
  readonly image: HTMLImageElement | null;
  /** The editor's selection, restored before an edit because the menu takes focus. */
  readonly range: Range | null;
}

function isTextField(element: Element | null): element is TextField {
  if (element instanceof HTMLTextAreaElement) return !element.disabled;
  return (
    element instanceof HTMLInputElement &&
    !element.disabled &&
    TEXT_INPUT_TYPES.has(element.type.toLowerCase())
  );
}

function fieldSelection(field: TextField): string {
  const start = field.selectionStart ?? 0;
  const end = field.selectionEnd ?? 0;
  // Passwords never leave the field through the menu.
  if (field instanceof HTMLInputElement && field.type === "password") return "";
  return field.value.slice(Math.min(start, end), Math.max(start, end));
}

function editableRange(editable: HTMLElement): Range | null {
  const selection = window.getSelection();
  if (!selection || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  return editable.contains(range.commonAncestorContainer) ? range.cloneRange() : null;
}

/** What a right-click landed on, read before the menu takes focus away. */
export function readEditTarget(target: EventTarget | null): EditTarget {
  const element = target instanceof Element ? target : null;
  const field = isTextField(element) ? element : null;
  const editableRoot = element?.closest<HTMLElement>(
    "[contenteditable]:not([contenteditable='false'])",
  );
  const editable = field ? null : (editableRoot ?? null);
  const anchor = element?.closest<HTMLAnchorElement>("a[href]") ?? null;
  const href = anchor?.href ?? "";
  const isWebLink = /^https?:\/\//i.test(href);
  const email = href.toLowerCase().startsWith("mailto:")
    ? decodeURIComponent(href.slice("mailto:".length).split("?")[0] ?? "")
    : null;
  return {
    field,
    editable,
    selectedText: field ? fieldSelection(field) : (window.getSelection()?.toString() ?? ""),
    link: isWebLink ? href : null,
    email: email && email.length > 0 ? email : null,
    image: element instanceof HTMLImageElement ? element : null,
    range: editable ? editableRange(editable) : null,
  };
}

export function buildEditMenuItems(target: EditTarget): ContextMenuItem<EditAction>[] {
  const items: ContextMenuItem<EditAction>[] = [];
  if (target.link) {
    items.push({ id: "copy-link", label: m(msg("Copy Link")), icon: "link" });
  }
  if (target.email) {
    items.push({ id: "copy-email", label: m(msg("Copy Email Address")), icon: "copy" });
  }
  if (target.image) {
    items.push({ id: "copy-image", label: m(msg("Copy Image")), icon: "image" });
  }

  const canEdit = target.field !== null || target.editable !== null;
  const hasSelection = target.selectedText.length > 0;
  const startsGroup = items.length > 0;
  if (canEdit) {
    items.push(
      {
        id: "cut",
        label: m(msg("Cut", { $context: "Edit menu item" })),
        icon: "scissors",
        disabled: !hasSelection,
        separatorBefore: startsGroup,
      },
      {
        id: "copy",
        label: m(msg("Copy", { $context: "Edit menu item" })),
        icon: "copy",
        disabled: !hasSelection,
      },
      {
        id: "paste",
        label: m(msg("Paste", { $context: "Edit menu item" })),
        icon: "clipboard-paste",
      },
      {
        id: "select-all",
        label: m(msg("Select All", { $context: "Edit menu item" })),
        separatorBefore: true,
      },
    );
  } else if (hasSelection) {
    items.push({
      id: "copy",
      label: m(msg("Copy", { $context: "Edit menu item" })),
      icon: "copy",
      separatorBefore: startsGroup,
    });
  }
  return items;
}

async function copyImage(image: HTMLImageElement): Promise<void> {
  const canvas = document.createElement("canvas");
  canvas.width = image.naturalWidth;
  canvas.height = image.naturalHeight;
  canvas.getContext("2d")?.drawImage(image, 0, 0);
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
  if (blob) await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
}

function focusTarget(target: EditTarget): void {
  const element = target.field ?? target.editable;
  element?.focus({ preventScroll: true });
  if (target.range) {
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(target.range);
  }
}

async function runEditAction(action: EditAction, target: EditTarget): Promise<void> {
  switch (action) {
    case "copy-link":
      if (target.link) await navigator.clipboard.writeText(target.link);
      return;
    case "copy-email":
      if (target.email) await navigator.clipboard.writeText(target.email);
      return;
    case "copy-image":
      if (target.image) await copyImage(target.image);
      return;
    case "copy":
      await navigator.clipboard.writeText(target.selectedText);
      return;
    case "cut":
      await navigator.clipboard.writeText(target.selectedText);
      focusTarget(target);
      // execCommand keeps the editor's undo stack and fires the input events React listens to.
      document.execCommand("delete");
      return;
    case "paste": {
      const text = await navigator.clipboard.readText();
      focusTarget(target);
      if (text.length > 0) document.execCommand("insertText", false, text);
      return;
    }
    case "select-all":
      focusTarget(target);
      if (target.field) target.field.select();
      else document.execCommand("selectAll");
      return;
  }
}

/**
 * In the desktop shell every right-click opens the app's own menu: the page's handlers first,
 * then this one for text, links and images. A browser keeps its own menu.
 */
export function installEditContextMenu(win: Window): () => void {
  const onContextMenu = (event: MouseEvent) => {
    if (event.defaultPrevented) return;
    event.preventDefault();
    const target = readEditTarget(event.target);
    const items = buildEditMenuItems(target);
    if (items.length === 0) return;
    void showContextMenuFallback(items, { x: event.clientX, y: event.clientY }).then((action) =>
      action ? runEditAction(action, target).catch(() => undefined) : undefined,
    );
  };
  win.addEventListener("contextmenu", onContextMenu);
  return () => win.removeEventListener("contextmenu", onContextMenu);
}
