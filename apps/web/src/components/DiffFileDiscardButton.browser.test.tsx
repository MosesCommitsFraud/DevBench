import { expect, it, vi } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";

import "~/index.css";
import { render } from "../../test/render";
import { DiffFileDiscardButton } from "./DiffFileDiscardButton";

it("discards only after a second click on the same button", async () => {
  const onDiscard = vi.fn();
  await using screen = await render(
    <DiffFileDiscardButton filePath="src/a.ts" disabled={false} onDiscard={onDiscard} />,
  );
  await userEvent.click(screen.getByRole("button", { name: "Discard changes" }));
  expect(onDiscard).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Confirm discard" }));
  expect(onDiscard).toHaveBeenCalledWith("src/a.ts");
});

it("drops the confirmation on Escape", async () => {
  const onDiscard = vi.fn();
  await using screen = await render(
    <DiffFileDiscardButton filePath="src/a.ts" disabled={false} onDiscard={onDiscard} />,
  );
  await userEvent.click(screen.getByRole("button", { name: "Discard changes" }));
  await userEvent.keyboard("{Escape}");
  await expect.element(screen.getByRole("button", { name: "Discard changes" })).toBeVisible();
  expect(onDiscard).not.toHaveBeenCalled();
});
