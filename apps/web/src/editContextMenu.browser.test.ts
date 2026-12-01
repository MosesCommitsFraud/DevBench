import { describe, expect, it } from "vite-plus/test";

import { dismissContextMenu } from "./contextMenuFallback";
import { buildEditMenuItems, installEditContextMenu, readEditTarget } from "./editContextMenu";

/** Clears the page and any open menu when the test ends. */
function page(): Disposable {
  return {
    [Symbol.dispose]: () => {
      dismissContextMenu(false);
      document.body.replaceChildren();
    },
  };
}

function editMenu(): Disposable {
  return { [Symbol.dispose]: installEditContextMenu(window) };
}

function mount<T extends HTMLElement>(element: T): T {
  document.body.append(element);
  return element;
}

describe("readEditTarget", () => {
  it("reads the selected part of a text field", () => {
    using _page = page();
    const input = mount(document.createElement("input"));
    input.value = "hello world";
    input.setSelectionRange(0, 5);

    const target = readEditTarget(input);

    expect(target.field).toBe(input);
    expect(target.selectedText).toBe("hello");
  });

  it("never exposes a password field's text", () => {
    using _page = page();
    const input = mount(document.createElement("input"));
    input.type = "password";
    input.value = "secret";
    input.setSelectionRange(0, 6);

    expect(readEditTarget(input).selectedText).toBe("");
  });

  it("finds web links and email addresses around the clicked node", () => {
    using _page = page();
    const link = mount(document.createElement("a"));
    link.href = "https://example.com/docs";
    const label = link.appendChild(document.createElement("span"));
    const mail = mount(document.createElement("a"));
    mail.href = "mailto:someone@example.com?subject=hi";

    expect(readEditTarget(label).link).toBe("https://example.com/docs");
    expect(readEditTarget(mail).email).toBe("someone@example.com");
    expect(readEditTarget(mail).link).toBeNull();
  });
});

describe("buildEditMenuItems", () => {
  it("offers cut, copy, paste and select all in an editor, disabling what needs a selection", () => {
    using _page = page();
    const input = mount(document.createElement("textarea"));
    const items = buildEditMenuItems(readEditTarget(input));

    expect(items.map((item) => item.id)).toEqual(["cut", "copy", "paste", "select-all"]);
    expect(items.find((item) => item.id === "cut")?.disabled).toBe(true);
    expect(items.find((item) => item.id === "paste")?.disabled).toBeUndefined();
  });

  it("offers only copy for selected page text", () => {
    using _page = page();
    const paragraph = mount(document.createElement("p"));
    paragraph.textContent = "some text";
    window.getSelection()?.selectAllChildren(paragraph);

    expect(buildEditMenuItems(readEditTarget(paragraph)).map((item) => item.id)).toEqual(["copy"]);
  });

  it("offers nothing on plain page content", () => {
    using _page = page();
    const div = mount(document.createElement("div"));
    window.getSelection()?.removeAllRanges();

    expect(buildEditMenuItems(readEditTarget(div))).toEqual([]);
  });
});

describe("installEditContextMenu", () => {
  it("leaves a right-click alone when the page already handled it", () => {
    using _page = page();
    using _menu = editMenu();
    const button = mount(document.createElement("button"));
    button.addEventListener("contextmenu", (event) => event.preventDefault());

    const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    button.dispatchEvent(event);

    expect(document.querySelector("[role='menu']")).toBeNull();
  });

  it("opens the app's menu instead of the default one in an editor", () => {
    using _page = page();
    using _menu = editMenu();
    const input = mount(document.createElement("input"));

    const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    input.dispatchEvent(event);

    expect(event.defaultPrevented).toBe(true);
    expect(document.querySelector("[role='menu']")).not.toBeNull();
  });
});
