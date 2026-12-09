import { expect, test, type Page } from "@playwright/test";
import { stubAuthMethods } from "./stubs";

/**
 * The age gate as the web client has it, where no device gives an age: the question an install
 * that has not answered is asked, what a "Yes" and a "No" keep, the three days a "No" holds,
 * and the notice at the foot of each screen someone signs in or creates an account on.
 */

const QUESTION = "Are you 18 or older?";
const BLOCKED = "You must be 18 or older to use Aspen.";
const NOTICE =
  "Aspen does not have any child protection features. Children and minors should not be allowed to use Aspen under any circumstance.";
const DAY_MS = 24 * 60 * 60 * 1000;

/** The age question or its refusal, open over a page that shows nothing else. */
const gate = (page: Page) => page.getByRole("alertdialog");

/** Starts as an install that kept `stored` and nothing else of the age question. */
async function launchWith(page: Page, stored: Record<string, string>) {
  await stubAuthMethods(page);
  await page.addInitScript((entries) => {
    // Only on the first load: what the page itself keeps afterwards must survive a reload.
    if (window.sessionStorage.getItem("ageGateSeeded") === null) {
      window.sessionStorage.setItem("ageGateSeeded", "1");
      window.localStorage.removeItem("aspen.over18");
      for (const [key, value] of Object.entries(entries)) {
        window.localStorage.setItem(key, value);
      }
    }
  }, stored);
  await page.goto("/");
}

/** Shows only the refusal: no way to answer again, and nothing of the app behind it. */
async function expectBlocked(page: Page) {
  await expect(gate(page)).toHaveAccessibleName(BLOCKED);
  await expect(page.getByRole("button")).toHaveCount(0);
  await expect(page.getByLabel("Username")).toHaveCount(0);
}

test.describe("an install that has not answered", () => {
  test("is asked, and once it says yes opens on sign-in and is not asked again", async ({
    page,
  }) => {
    await launchWith(page, {});
    await expect(gate(page)).toHaveAccessibleName(QUESTION);
    await expect(page.getByLabel("Username")).toHaveCount(0);
    // Escape and a press outside do not leave the question.
    await page.keyboard.press("Escape");
    await page.mouse.click(5, 5);
    await expect(gate(page)).toHaveAccessibleName(QUESTION);

    await gate(page).getByRole("button", { name: "Yes" }).click();
    await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
    expect(await page.evaluate(() => localStorage.getItem("aspen.over18"))).toBe("yes");
    await page.reload();
    await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
    await expect(gate(page)).toHaveCount(0);
  });

  test("that says no is refused, and still is after a reload", async ({ page }) => {
    await launchWith(page, {});
    const before = Date.now();
    await gate(page).getByRole("button", { name: "No" }).click();
    await expectBlocked(page);
    const kept = await page.evaluate(() => localStorage.getItem("aspen.notOver18"));
    expect(kept).not.toBeNull();
    const said = Date.parse(kept ?? "");
    expect(said).toBeGreaterThanOrEqual(before - 1000);
    expect(said).toBeLessThanOrEqual(Date.now() + 1000);
    await page.reload();
    await expectBlocked(page);
  });
});

test.describe("a kept no", () => {
  test("refuses without asking within three days", async ({ page }) => {
    await launchWith(page, {
      "aspen.notOver18": new Date(Date.now() - 3 * DAY_MS + 60_000).toISOString(),
    });
    await expectBlocked(page);
  });

  test("outweighs a kept yes", async ({ page }) => {
    await launchWith(page, {
      "aspen.over18": "yes",
      "aspen.notOver18": new Date(Date.now() - DAY_MS).toISOString(),
    });
    await expectBlocked(page);
  });

  test("dated after now, as a clock set back leaves it, still refuses", async ({ page }) => {
    await launchWith(page, {
      "aspen.notOver18": new Date(Date.now() + 30 * DAY_MS).toISOString(),
    });
    await expectBlocked(page);
  });

  test("that cannot be read refuses, and is dated now so that it lifts", async ({ page }) => {
    await launchWith(page, { "aspen.notOver18": "not a date" });
    await expectBlocked(page);
    const kept = await page.evaluate(() => localStorage.getItem("aspen.notOver18"));
    expect(Math.abs(Date.parse(kept ?? "") - Date.now())).toBeLessThan(60_000);
  });

  test("asks again once three days have passed", async ({ page }) => {
    await launchWith(page, {
      "aspen.notOver18": new Date(Date.now() - 3 * DAY_MS - 60_000).toISOString(),
    });
    await expect(gate(page)).toHaveAccessibleName(QUESTION);
    await gate(page).getByRole("button", { name: "Yes" }).click();
    await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
    expect(await page.evaluate(() => localStorage.getItem("aspen.notOver18"))).toBeNull();
  });
});

test.describe("the notice that Aspen is not for minors", () => {
  /** The notice, at the foot of the screen and above the deployment's policies where they are. */
  async function expectNotice(page: Page, { abovePolicies }: { abovePolicies: boolean }) {
    const notice = page.getByText(NOTICE, { exact: true });
    await expect(notice).toBeVisible();
    if (abovePolicies) {
      const policies = page.getByRole("navigation", { name: "The deployment's policies" });
      const [noticeBox, policiesBox] = await Promise.all([
        notice.boundingBox(),
        policies.boundingBox(),
      ]);
      expect(noticeBox).not.toBeNull();
      expect(policiesBox).not.toBeNull();
      expect((noticeBox?.y ?? 0) + (noticeBox?.height ?? 0)).toBeLessThanOrEqual(
        policiesBox?.y ?? 0,
      );
    }
  }

  test("is on the sign-in and create-account screens", async ({ page }) => {
    await stubAuthMethods(page);
    await page.goto("/");
    await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
    await expectNotice(page, { abovePolicies: true });
    await page.goto("/register");
    await expect(page.getByRole("heading", { name: "Create an account" })).toBeVisible();
    await expectNotice(page, { abovePolicies: true });
  });

  test("is on the screen an invite link opens, signed out", async ({ page }) => {
    await stubAuthMethods(page);
    await page.goto("/invite/abcdefgh?at=elsewhere.example");
    await expect(page.getByText("elsewhere.example")).toBeVisible();
    await expectNotice(page, { abovePolicies: true });
  });

  test("is on the return from an identity provider", async ({ page }) => {
    await stubAuthMethods(page);
    await page.goto("/sign-in/provider#flow=never-started&code=return-code");
    await expect(page.getByRole("heading", { name: "Couldn't sign in" })).toBeVisible();
    await expectNotice(page, { abovePolicies: false });
  });
});
