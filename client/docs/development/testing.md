# Testing the client

```sh
npm run format && pnpm typecheck && pnpm lint && pnpm test
```

runs before every hand-off (see `client/AGENTS.md`). The browser suite below runs when a change
touches the login flow, the layout, or anything its specs cover.

## The browser suite

`pnpm e2e` runs the Playwright suite against a stubbed server in Chromium, Firefox, and WebKit at
desktop size and on two phones (`phone-chromium`, a Pixel 7, and `phone-webkit`, an iPhone 14),
which also run `e2e/mobile.spec.ts`: the one-pane navigation, no sideways scrolling, tap-revealed
message actions, 44px touch areas, and pickers that fit the screen. Add browser-specific regressions
here rather than in unit tests; CI runs the Chromium desktop and phone projects.

`e2e/accessibility.spec.ts` audits every screen and dialog with axe (`@axe-core/playwright`), as
`client/AGENTS.md` says under UI.

## The stubbed world

Specs that need a signed-in account with communities, channels, a thread, and a DM sign in to the
stubbed world in `e2e/world.ts` (its records, sub-worlds, and routes are under `e2e/world/`), which
refuses any request it does not answer with a Problem naming it. Its messages, roles, channels, and
deployment profiles, the event stream's frames (`readyFrame`, `eventFrame`, and `ephemeralFrame` in
`e2e/stubs.ts`), and every event a spec publishes are typed as the generated wire types, and its
limits are the generated `LIMITS`, so a field the wire gains fails the typecheck rather than the
client's schema check at run time. A spec announces a new message with `messageCreated`, which fills
in what it does not name.

## Running it

- Outside CI a run uses at most four workers, each with its own browser.
- `E2E_PORT` picks the dev server's port (5173 by default) when another one is already running
  there.
- `pnpm e2e:docker` runs the suite, or the projects named after it
  (`pnpm e2e:docker --project=phone-webkit`), in Playwright's own Docker image, which has every
  browser: WebKit has no supported build for most Linux distributions (Arch among them), and this is
  how to run the WebKit projects there. The Docker suite starts its own dev server too, so run it
  separately from a local run rather than alongside one.
