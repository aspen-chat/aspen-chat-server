import { en, register, type Messages, type StringTree } from "./messages";
import { accented, mirrored, pseudoCatalogue } from "./pseudo";

/**
 * The catalogues the app has, by BCP 47 tag: English, the two pseudo-locales made from it, and
 * each translation in `TRANSLATIONS`.
 */
export const LANGUAGES = ["en", "es", "en-XA", "ar-XB"] as const;
export type Language = (typeof LANGUAGES)[number];

/**
 * The translations of English, by the tag `LANGUAGES` names each by: every `locales/<tag>.json`
 * but English's, as a translation platform writes it, any of English's strings in English's
 * places. One it lacks reads in English. `locales.test.ts` holds every file here to a tag
 * `LANGUAGES` names.
 */
const TRANSLATIONS: Readonly<Partial<Record<Language, StringTree>>> = Object.fromEntries(
  Object.entries(
    import.meta.glob<StringTree>(["./locales/*.json", "!./locales/en.json"], {
      eager: true,
      import: "default",
    }),
  )
    .map(([path, tree]) => [catalogueTag(path), tree] as const)
    .filter(([tag]) => isLanguage(tag)),
);

/** The tag of the catalogue at `path`, `./locales/<tag>.json`. */
export function catalogueTag(path: string): string {
  return path.replace(/^.*\//, "").replace(/\.json$/, "");
}

/**
 * Translations still in beta: offered, named as such in the language list, and shown with a note
 * saying where to report mistakes. A translation leaves this set once its speakers have reviewed
 * it in use.
 */
export const BETA: ReadonlySet<Language> = new Set<Language>(["es"]);

/**
 * A translation's name in itself where it differs from what `Intl.DisplayNames` gives for its
 * tag: a catalogue written in one region's variety says so, since speakers of another look for
 * their own.
 */
export const NATIVE_NAMES: Readonly<Partial<Record<Language, string>>> = {
  es: "Español (Latinoamérica)",
};

/** The language choice that follows the platform's languages. */
export const AUTOMATIC = "automatic";

/** The pseudo-locales, made from English rather than translated. */
export const PSEUDO: readonly string[] = ["en-XA", "ar-XB"];

/** Languages written right to left, by primary subtag. */
const RIGHT_TO_LEFT = new Set(["ar", "ckb", "dv", "fa", "he", "ps", "sd", "ug", "ur", "yi"]);

/** `english` with each string `translation` has in its place, and English wherever it has none. */
export function translated<T extends StringTree>(english: T, translation: StringTree): T {
  return Object.fromEntries(
    Object.entries(english).map(([key, value]) => {
      const given = translation[key];
      if (typeof value === "string") {
        return [key, typeof given === "string" && given !== "" ? given : value];
      }
      return [key, translated(value, typeof given === "object" ? given : {})];
    }),
  ) as T;
}

const made = new Map<Language, Messages>([["en", en]]);

function catalogue(language: Language): Messages {
  let messages = made.get(language);
  if (messages === undefined) {
    switch (language) {
      case "en-XA":
        messages = pseudoCatalogue(en, accented);
        register(messages, language);
        break;
      case "ar-XB":
        messages = pseudoCatalogue(en, mirrored);
        register(messages, language);
        break;
      default: {
        const translation = TRANSLATIONS[language] ?? {};
        messages = translated(en, translation);
        // Only what the translation itself holds is in its language: the rest reads in English.
        register(translation, language);
      }
    }
    made.set(language, messages);
  }
  return messages;
}

/** What a language choice comes to on this platform. */
export interface ResolvedLocale {
  /** The catalogue shown. */
  readonly language: Language;
  readonly messages: Messages;
  /**
   * The locale dates, times, and numbers are formatted in: the platform's own variant of the
   * catalogue's language when it has one (`en-GB`), so it never mixes two languages.
   */
  readonly locale: string;
  /** What servers are asked to write in, most preferred first. */
  readonly languages: readonly string[];
  readonly direction: "ltr" | "rtl";
}

const primary = (tag: string) => tag.split("-")[0]?.toLowerCase() ?? "";

/** The browser's languages, most preferred first; none outside a browser. */
export function platformLanguages(): readonly string[] {
  if (typeof navigator === "undefined") {
    return [];
  }
  return navigator.languages.length > 0 ? navigator.languages : [navigator.language];
}

function isLanguage(tag: string): tag is Language {
  return (LANGUAGES as readonly string[]).includes(tag);
}

/**
 * The catalogue `choice` names, or for `automatic` the first of `platform` (the browser's
 * languages, most preferred first) that the app has, matched whole and then by language
 * (`en-GB` shows `en`); English when none is. A pseudo-locale is only ever matched whole.
 */
export function resolveLocale(choice: string, platform: readonly string[]): ResolvedLocale {
  const language: Language = isLanguage(choice)
    ? choice
    : (platform.flatMap((tag): Language[] => {
        const exact = LANGUAGES.find((l) => l.toLowerCase() === tag.toLowerCase());
        if (exact !== undefined) {
          return [exact];
        }
        const same = LANGUAGES.find((l) => !PSEUDO.includes(l) && l === primary(tag));
        return same === undefined ? [] : [same];
      })[0] ?? "en");
  const locale = PSEUDO.includes(language)
    ? language
    : (platform.find((tag) => primary(tag) === language) ?? language);
  return {
    language,
    messages: catalogue(language),
    locale,
    languages: locale === language ? [language] : [locale, language],
    direction: language === "ar-XB" || RIGHT_TO_LEFT.has(primary(language)) ? "rtl" : "ltr",
  };
}
