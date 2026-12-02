import { expect, test, type Locator, type Page } from "@playwright/test";
import { signInToWorld } from "./world";

/**
 * The settings search in Settings, community settings, and the dashboard, against the stubbed
 * world in `world.ts`, where Kate organises the Family community, which Bob owns, and
 * administers the deployment.
 */

test.beforeEach(async ({ page }) => {
  await signInToWorld(page);
});

const search = (scope: Page | Locator) => scope.getByRole("combobox", { name: "Search settings" });

/** Waits for `setting` to be outlined, and for the outline to go. */
async function expectRevealed(page: Page, setting: string) {
  const target = page.locator(`[data-setting="${setting}"]`);
  await expect(target).toHaveAttribute("data-setting-highlight", "on");
  await expect(target).toBeInViewport();
  await expect(target).not.toHaveAttribute("data-setting-highlight", /.*/, { timeout: 5000 });
}

test("Settings' search goes to a setting, and opens the dialog one is in", async ({ page }) => {
  await page.route(/\/api\/v1\/users\/(%40|@)me\/security$/, (route) =>
    route.fulfill({
      json: {
        hasPassword: true,
        identities: [],
        passkeys: [],
        recoveryCodesRemaining: 0,
        totp: false,
        twoFactorEnabled: false,
        twoFactorRequired: false,
        verifiedUntil: null,
      },
    }),
  );
  const back = page.getByRole("link", { name: "Back to channels" });
  if (await back.isVisible()) {
    await back.click();
  }
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings", exact: true });
  await search(settings).fill("line spacing");
  await page.getByRole("option", { name: /Line spacing/ }).click();
  await expect(search(settings)).toHaveValue("");
  await expectRevealed(page, "user.appearance.messageSpacing");

  await search(settings).fill("passkeys");
  await page.getByRole("option", { name: /Passkeys/ }).click();
  await expect(page.getByRole("dialog", { name: "Sign-in and security" })).toBeVisible();
  await expectRevealed(page, "user.security.passkeys");
});

test("community settings' search opens the tab, and marks what the reader may not use", async ({
  page,
}) => {
  await page.getByRole("button", { name: "Community settings" }).click();
  const dialog = page.getByRole("dialog");
  await search(dialog).fill("hand the community");
  const transfer = page.getByRole("option", { name: /Hand the community to/ });
  await expect(transfer).toContainText("(Access Denied)");
  await expect(transfer).toHaveAttribute("aria-disabled", "true");

  await search(dialog).fill("members");
  await page.getByRole("option", { name: "Members", exact: true }).click();
  await expect(dialog.getByRole("tab", { name: "Members" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expectRevealed(page, "community.tab.members");
});

test("the dashboard's search opens the tab a policy is on", async ({ page }) => {
  await page
    .getByRole("navigation", { name: "Communities" })
    .getByRole("link", { name: "Administration" })
    .click();
  await search(page).fill("second factor");
  await page.getByRole("option", { name: /Every account needs a second factor/ }).click();
  await expect(page).toHaveURL(/\/admin\/settings$/);
  await expectRevealed(page, "admin.policies.requireTwoFactor");
});
