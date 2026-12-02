import { expect, test } from "@playwright/test";
import { signInToWorld } from "./world";

/**
 * A select with more options than the window has room for keeps its list on screen and scrolls
 * it, so the last option can be reached and chosen. The microphone list in Settings stands in for
 * every select (`selectPopoverClass`), against a stand-in for the browser's media devices that
 * names sixty microphones.
 */

const microphones = 60;

test.beforeEach(async ({ page }) => {
  await page.addInitScript((count) => {
    const devices = Array.from({ length: count }, (_, i) => ({
      deviceId: `m${String(i + 1)}`,
      kind: "audioinput",
      label: `Microphone ${String(i + 1)}`,
      groupId: "",
    }));
    const mediaDevices = new EventTarget() as EventTarget & Record<string, unknown>;
    mediaDevices.enumerateDevices = () => Promise.resolve(devices);
    mediaDevices.getUserMedia = () => Promise.resolve({ getTracks: () => [] });
    Object.defineProperty(navigator, "mediaDevices", { value: mediaDevices });
    const status = Object.assign(new EventTarget(), { state: "granted" });
    Object.defineProperty(navigator, "permissions", {
      value: { query: () => Promise.resolve(status) },
    });
  }, microphones);
});

test("a long list scrolls within the window, and its last option can be chosen", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1000, height: 500 });
  await signInToWorld(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await settings.getByRole("button", { name: "System default Microphone" }).click();
  const list = page.getByRole("listbox");
  await expect(list.getByRole("option", { name: "Microphone 1", exact: true })).toBeVisible();

  const popover = page.locator("[data-trigger=Select]").filter({ has: list });
  const box = await popover.boundingBox();
  expect(box).not.toBeNull();
  expect((box?.y ?? 0) + (box?.height ?? Infinity)).toBeLessThanOrEqual(500);
  // More options than fit, held in a list that scrolls rather than one that spills.
  expect(await popover.evaluate((element) => element.scrollHeight > element.clientHeight)).toBe(
    true,
  );

  // The list itself scrolls to the last option, which then lies within the popover's box,
  // rather than spilling past it for the page to scroll to.
  const last = list.getByRole("option", { name: `Microphone ${String(microphones)}`, exact: true });
  await last.scrollIntoViewIfNeeded();
  await expect(last).toBeInViewport();
  expect(await popover.evaluate((element) => element.scrollTop)).toBeGreaterThan(0);
  const lastBox = await last.boundingBox();
  const scrolled = await popover.boundingBox();
  expect(lastBox).not.toBeNull();
  expect(scrolled).not.toBeNull();
  expect((lastBox?.y ?? Infinity) + (lastBox?.height ?? 0)).toBeLessThanOrEqual(
    (scrolled?.y ?? 0) + (scrolled?.height ?? 0),
  );
  await last.click();
  await expect(list).toBeHidden();
  await expect(
    settings.getByRole("button", { name: `Microphone ${String(microphones)} Microphone` }),
  ).toBeVisible();
});
