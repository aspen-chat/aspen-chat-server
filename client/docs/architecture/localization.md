# Localization

The app's strings, the language it shows, and writing for both directions. The server's side is
Localization in the root `AGENTS.md`.

## The catalogue

User-facing strings live in `packages/app/src/i18n/locales/en.json`, nested by feature, with
camelCase keys matching the server's locale files; `messages.ts` gives it to the app as `en` and its
shape as `Messages`. It is plain JSON so translation platforms read and write it as they find it:
each language is a file of the same shape beside it, laid over English (`translated` in
`locales.ts`) so a string not yet translated reads in English.

Each string is an ICU MessageFormat template, which `format` (and `formatNodes`, for elements)
fills: a count of something is given as a number, not as text, so a translation may choose a plural
form by it even where English needs none, and words that change with it are a plural in the template
(`{count, plural, one {# reply} other {# replies}}`), never a second key for one, which English
alone would get right. A template's plural forms, and how `#` and `{n, number}` write their number,
are those of the catalogue it comes from (`register`). Server Problem text is already localized and
is shown as-is.

## The language shown

The language shown (`src/i18n/locales.ts`, `I18nProvider`) is the account preference `LANGUAGE`,
which Settings sets and `FollowLanguagePreference` applies once the account's preferences are read,
or `automatic`, which follows the browser's languages; this install remembers the last one for the
sign-in screen. It picks the catalogue (English, a translation named in `LANGUAGES`, or the
pseudo-locales `en-XA` and `ar-XB` made from English by `src/i18n/pseudo.ts`), React Aria's locale,
the document's `lang` and `dir`, and the languages every `AspenClient` request and event stream asks
servers to write in (`setPreferredLanguages`).

Dates and numbers are formatted in that locale through `useDateFormat` and `useNumberFormat`
(`src/i18n/format.ts`) and the dashboard's `useFigures`, never `Intl` with the browser's default.

The language list (`LanguageSection`) names each catalogue in itself, from `NATIVE_NAMES` or
`Intl.DisplayNames`, marks the ones `BETA` holds, and while one of those is shown links to the
project's issue tracker (`issues` in `virtual:build-info`) for mistakes.

## The native shells' strings

The few strings the native shells show on their own (a push's placeholder text, iOS's permission
prompts) are translated beside the catalogue: Android's `values-<language>/strings.xml`, and iOS's
`<language>.lproj/Localizable.strings` in the app and the notification extension and
`InfoPlist.strings` in the app, each a variant group in the Xcode project with the language in
`knownRegions`. `scripts/check_lockstep.py translations` fails when a language or a key is missing
on any side.

## Both directions

Layout is written for both directions: logical utilities (`ms-`, `pe-`, `start-`, `border-s`,
`text-start`), never `ml-`, `pr-`, `left-`, `border-l`, or `text-left`, and an icon that points
somewhere (a back arrow, a next caret) mirrors with `rtl:-scale-x-100`; a chart of time keeps
`dir="ltr"`.
