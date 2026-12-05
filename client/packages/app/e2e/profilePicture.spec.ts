import { expect, test, type Page } from "@playwright/test";
import { helper, PIXEL_PNG, signInToWorld } from "./world";

/**
 * A person's card shows their picture across it beside its menu, with their names beneath,
 * against the stubbed world in `world.ts`, where Helper is given an icon by an update once
 * signed in.
 */

const ICON = "019a0000-0000-7000-8000-0000000000f1";

async function openHelpersCard(page: Page, isMobile: boolean) {
  const publish = await signInToWorld(page, async (page) => {
    await page.route(`**/api/v1/icons/${ICON}`, (route) =>
      route.fulfill({ json: { id: ICON, mimeType: "image/png", downloadUrl: PIXEL_PNG } }),
    );
  });
  await page
    .getByRole("grid", { name: "Channels" })
    .first()
    .getByText("general", { exact: true })
    .click();
  publish({ serverEvent: "user", type: "update", id: helper, icon: ICON });
  if (isMobile) {
    await page.getByRole("button", { name: "Show members" }).first().click();
  }
  await page
    .getByRole("complementary", { name: "Members" })
    .or(page.getByRole("dialog", { name: "Members" }))
    .getByRole("button", { name: /^Show profile of Helper/ })
    .click();
  return page.getByRole("dialog", { name: "Profile of Helper" });
}

async function boxOf(locator: ReturnType<Page["locator"]>) {
  const box = await locator.boundingBox();
  expect(box).not.toBeNull();
  return box ?? { x: 0, y: 0, width: 0, height: 0 };
}

test("the card's picture spans the card beside its menu, with the names beneath", async ({
  page,
  isMobile,
}) => {
  const card = await openHelpersCard(page, isMobile);
  const picture = card.locator("img").first();
  await expect(picture).toBeVisible();
  const menu = card.getByRole("button", { name: "Actions for Helper" });
  const pictureBox = await boxOf(picture);
  const menuBox = await boxOf(menu);
  const cardBox = await boxOf(card);

  // Square, wider than half the card, and ending where the menu begins.
  expect(pictureBox.height).toBeCloseTo(pictureBox.width, 0);
  expect(pictureBox.width).toBeGreaterThan(cardBox.width / 2);
  expect(pictureBox.x + pictureBox.width).toBeLessThanOrEqual(menuBox.x);
  expect(menuBox.y).toBeLessThan(pictureBox.y + pictureBox.height / 2);

  const handle = await boxOf(card.getByText("@helper"));
  expect(handle.y).toBeGreaterThanOrEqual(pictureBox.y + pictureBox.height);
});
