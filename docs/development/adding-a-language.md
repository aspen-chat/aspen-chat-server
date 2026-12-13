# Adding a language

What a new language needs on every side before it is offered. The rules every string follows are
under Localization in `AGENTS.md` and `client/AGENTS.md`.

1. **The server**: a catalogue in `server/locales/` beside `en.yml` (`fr.yml`, `de.yml`), negotiated
   once `aspen_locale::DIRECTIONS` names the language's direction; a test fails until it does.
2. **The web client**: a catalogue of its own,
   `client/packages/app/src/i18n/locales/<language>.json` beside its `en.json`, which `TRANSLATIONS`
   finds by itself, its tag named in `LANGUAGES` in `client/packages/app/src/i18n/locales.ts`, in
   `BETA` while it is one, and in `NATIVE_NAMES` when its name is not what `Intl.DisplayNames` gives
   its tag.
3. **The native shells**: the strings they show on their own, translated as
   [Localization](../../client/docs/architecture/localization.md#the-native-shells-strings) says.

`locales.test.ts` and `scripts/check_lockstep.py translations` fail until every side has the
language.
