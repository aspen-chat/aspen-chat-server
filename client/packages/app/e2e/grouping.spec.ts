import { expect, test, type Page } from "@playwright/test";
import { bob, general, longPress, me, signInToWorld } from "./world";
import { gifPageLink, message, PIXEL_PNG } from "./world/fixtures";

/**
 * One author's messages drawn as a group, against the stubbed world in `world.ts` with a
 * history of its own: Bob's four within minutes, then the caller's three, then Bob again forty
 * minutes on, which begins a group of its own, and ends with a picture, then, at the foot of
 * the list, a link and its card.
 */

/** A link long enough to wrap over several lines, whose last line leaves room after it. */
const longLink = "https://example.com/" + "segment/".repeat(30) + "?query=" + "abc".repeat(30);

/**
 * When the newest message of the history was sent: now, unless the history would then reach
 * back past midnight, where a new day starts every group anew; then just before midnight.
 */
const newest = (() => {
  const now = new Date();
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  return now.getTime() - 48 * 60_000 > midnight ? now.getTime() : midnight - 60_000;
})();

/** Message `n` by `author`, sent `minutes` before the newest, with `extra` where given. */
const sent = (
  n: number,
  author: string,
  content: string,
  minutes: number,
  extra: Parameters<typeof message>[4] = {},
) =>
  message(n, author, content, 0, {
    timestamp: new Date(newest - minutes * 60_000).toISOString(),
    ...extra,
  });

/** The page the last message links to, whose card it ends with. */
const article = "https://example.org/an-article";

const history = [
  sent(313, bob, article, 0, {
    linkPreviews: [
      {
        url: article,
        title: "An article worth reading",
        description: "What the article is about, at some length, so the card has a body.",
        siteName: "Example",
        imageUrl: null,
        imageWidth: null,
        imageHeight: null,
        themeColor: null,
        video: null,
      },
    ],
  }),
  // A link to a share page the server found a picture at, which shows the picture alone.
  sent(312, bob, gifPageLink, 0, {
    linkPreviews: [
      {
        url: gifPageLink,
        title: "Ghost GIF",
        description: null,
        siteName: "Tenor",
        imageUrl: PIXEL_PNG,
        imageWidth: 400,
        imageHeight: 300,
        themeColor: null,
        video: null,
      },
    ],
  }),
  sent(311, bob, `A very long URL: ${longLink}`, 0),
  sent(310, bob, "Back again after forty minutes.", 1),
  sent(309, me, "Third of mine.", 41),
  sent(308, me, "Second of mine.", 42),
  sent(307, me, "My first.", 43),
  sent(306, bob, "Four.", 44),
  sent(305, bob, "Three.", 45),
  sent(304, bob, "Two.", 46),
  sent(303, bob, "One.", 47),
];

async function serveHistory(page: Page) {
  await page.route(`**/api/v1/channels/${general}/messages*`, (route) =>
    route.fulfill({ json: { data: history, included: {} } }),
  );
}

const row = (page: Page, text: string) =>
  page.locator("article[data-message-id]").filter({ hasText: text });
const named = (page: Page, text: string) =>
  row(page, text).getByRole("button", { name: /^Show profile of / });

test.beforeEach(async ({ page }) => {
  await signInToWorld(page, serveHistory);
  await page
    .getByRole("grid", { name: "Channels" })
    .first()
    .getByText("general", { exact: true })
    .click();
  await expect(row(page, "Back again")).toBeVisible();
});

test("a run of one author's messages shows the author once, and a long gap starts again", async ({
  page,
}) => {
  for (const first of ["One.", "My first.", "Back again"]) {
    await expect(named(page, first)).not.toHaveCount(0);
  }
  for (const grouped of ["Two.", "Three.", "Four.", "Second of mine.", "Third of mine."]) {
    await expect(named(page, grouped)).toHaveCount(0);
    // Its author is still read out with it.
    await expect(row(page, grouped).locator(".sr-only")).toContainText(
      grouped.endsWith("mine.") ? "Kate" : "Bob",
    );
  }
});

test("a grouped message shows its time after its text while the pointer is over it", async ({
  page,
  isMobile,
}) => {
  test.skip(isMobile, "a phone's actions say when it was sent instead");
  const time = row(page, "Three.").locator("time[aria-hidden]");
  await expect(time).toBeHidden();
  await row(page, "Three.").hover();
  await expect(time).toBeVisible();
});

test("a grouped message's time ends the last line of its text where the line has room", async ({
  page,
  isMobile,
}) => {
  test.skip(isMobile, "a phone's actions say when it was sent instead");
  const long = row(page, "A very long URL");
  const link = long.getByRole("link", { name: /example\.com/ });
  // In view before it is measured, so hovering it scrolls nothing.
  await long.scrollIntoViewIfNeeded();
  const lines = await link.evaluate((a) =>
    Array.from(a.getClientRects(), (r) => ({ top: r.top, bottom: r.bottom, right: r.right })),
  );
  expect(lines.length).toBeGreaterThan(1);
  const height = (await long.boundingBox())?.height;
  await long.hover();
  const time = long.locator("time[aria-hidden]");
  await expect(time).toBeVisible();
  const box = await time.boundingBox();
  const last = lines.at(-1);
  if (box === null || last === undefined) {
    throw new Error("the time or the link's last line has no box");
  }
  // Beside the link's last line, not under it, and the message no taller for it.
  expect(box.y + box.height / 2).toBeGreaterThan(last.top);
  expect(box.y + box.height / 2).toBeLessThan(last.bottom);
  expect(box.x).toBeGreaterThanOrEqual(last.right);
  expect((await long.boundingBox())?.height).toBe(height);
});

test("hovering a grouped message that ends with a card moves nothing in a narrow window", async ({
  page,
  isMobile,
}) => {
  test.skip(isMobile, "a phone's actions say when it was sent instead");
  await page.setViewportSize({ width: 600, height: 800 });
  const carded = row(page, article);
  const title = carded.getByText("An article worth reading");
  const time = carded.locator("time[aria-hidden]");
  const above = row(page, "A very long URL");
  await expect(title).toBeVisible();
  await page.mouse.move(0, 0);
  await expect(time).toBeHidden();
  const before = { row: await carded.boundingBox(), above: await above.boundingBox() };
  await carded.hover();
  await expect(time).toBeVisible();
  const [titleBox, timeBox] = [await title.boundingBox(), await time.boundingBox()];
  if (titleBox === null || timeBox === null) {
    throw new Error("the card's title or the time has no box");
  }
  // The window is too narrow for the time beside the card, level with its top, so it is under
  // the card, below its title.
  expect(timeBox.y).toBeGreaterThanOrEqual(titleBox.y + titleBox.height);
  expect({ row: await carded.boundingBox(), above: await above.boundingBox() }).toEqual(before);
});

test("a grouped picture's time clears the actions beside it, moving nothing", async ({
  page,
  isMobile,
}) => {
  test.skip(isMobile, "a phone's actions say when it was sent instead");
  // Narrow enough that the actions reach over the time beside the picture.
  await page.setViewportSize({ width: 660, height: 800 });
  const pictured = page
    .locator("article[data-message-id]")
    .filter({ has: page.locator(`[alt*="${gifPageLink}"]`) });
  const picture = pictured.getByRole("img");
  const time = pictured.locator("time[aria-hidden]");
  const above = row(page, "A very long URL");
  await pictured.scrollIntoViewIfNeeded();
  await expect(picture).toBeVisible();
  await page.mouse.move(0, 0);
  await expect(time).toBeHidden();
  const before = { row: await pictured.boundingBox(), above: await above.boundingBox() };
  await pictured.hover();
  await expect(time).toBeVisible();
  const actions = pictured.getByRole("group", { name: "Message actions" });
  await expect(actions).toBeVisible();
  const [pictureBox, timeBox, actionsBox] = [
    await picture.boundingBox(),
    await time.boundingBox(),
    await actions.boundingBox(),
  ];
  if (pictureBox === null || timeBox === null || actionsBox === null) {
    throw new Error("the picture, the time, or the actions have no box");
  }
  // Beside the picture, where the actions reach over it, so it is drawn below them.
  expect(timeBox.x).toBeGreaterThanOrEqual(pictureBox.x + pictureBox.width);
  expect(timeBox.x + timeBox.width).toBeGreaterThan(actionsBox.x);
  expect(timeBox.y).toBeGreaterThanOrEqual(actionsBox.y + actionsBox.height);
  expect({ row: await pictured.boundingBox(), above: await above.boundingBox() }).toEqual(before);
});

test("a long press says when a grouped message was sent", async ({ page, isMobile }) => {
  test.skip(!isMobile, "a long press is a touch screen's");
  await longPress(page, row(page, "Three.").locator(".message-body"));
  await expect(
    page.getByRole("dialog", { name: "Message actions" }).getByText(/^Sent at /),
  ).toBeVisible();
});
