import { resolveLocale } from "@devbench/client-runtime/locales";
import { decodeOptions, gtFallback } from "gt-i18n";
import { hashMessage } from "gt-i18n/internal";

import de from "./translations/de.json" with { type: "json" };
import es from "./translations/es.json" with { type: "json" };
import fr from "./translations/fr.json" with { type: "json" };
import ja from "./translations/ja.json" with { type: "json" };
import ko from "./translations/ko.json" with { type: "json" };
import pl from "./translations/pl.json" with { type: "json" };
import ptBR from "./translations/pt-BR.json" with { type: "json" };
import ru from "./translations/ru.json" with { type: "json" };
import sv from "./translations/sv.json" with { type: "json" };
import zh from "./translations/zh.json" with { type: "json" };

type Catalog = Readonly<Record<string, string>>;

const DEFAULT_LOCALE = "en";

// The pages that use these are small and shown before anything else loads, so every catalog is
// bundled. Keep the keys in step with gt.config.json.
const CATALOGS: Readonly<Record<string, Catalog>> = {
  [DEFAULT_LOCALE]: {},
  de,
  es,
  fr,
  ja,
  ko,
  pl,
  "pt-BR": ptBR,
  ru,
  sv,
  zh,
};

let activeLocale = DEFAULT_LOCALE;

/** Picks the UI language from the saved `language` setting and the system's languages. */
export function setLanguage(language: string, systemLocales: ReadonlyArray<string>): void {
  activeLocale = resolveLocale(language, systemLocales, Object.keys(CATALOGS), DEFAULT_LOCALE);
}

/**
 * Resolves a `msg()` string in the active UI language. Variables are strings so ICU never
 * reformats a number (a PID of 12345 would print "12,345").
 */
export function m(message: string, variables: Readonly<Record<string, string>> = {}): string {
  const decoded = decodeOptions(message);
  const source = typeof decoded?.$_source === "string" ? decoded.$_source : message;
  const options = typeof decoded?.$_source === "string" ? decoded : variables;
  const target =
    activeLocale === DEFAULT_LOCALE
      ? undefined
      : CATALOGS[activeLocale]?.[hashMessage(source, { ...options, $format: "ICU" })];
  // Untranslated text is English, so it takes English plural rules.
  return target === undefined
    ? gtFallback(source, { ...options, $locale: DEFAULT_LOCALE })
    : gtFallback(target, { ...options, $locale: activeLocale, $_fallback: source });
}
