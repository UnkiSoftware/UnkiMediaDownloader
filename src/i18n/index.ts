// Tiny i18n: nested JSON dictionaries, `{name}` placeholders and plural objects
// (`{ "one": …, "few": …, "many": …, "other": … }`, picked with Intl.PluralRules).
// Static markup uses data-i18n / data-i18n-title / data-i18n-placeholder / data-i18n-aria.

import en from "./en.json";
import ru from "./ru.json";
import type { Language } from "../types";

type Entry = string | { [key: string]: Entry };
const DICTS: Record<Language, Entry> = { en, ru };

let lang: Language = "en";
let plurals = new Intl.PluralRules("en");

function lookup(dict: Entry, key: string): Entry | undefined {
  let node: Entry | undefined = dict;
  for (const part of key.split(".")) {
    if (node === undefined || typeof node === "string") return undefined;
    node = node[part];
  }
  return node;
}

export type Params = Record<string, string | number>;

export function has(key: string): boolean {
  return lookup(DICTS[lang], key) !== undefined || lookup(en, key) !== undefined;
}

export function t(key: string, params: Params = {}): string {
  let v = lookup(DICTS[lang], key) ?? lookup(en, key);
  if (v !== undefined && typeof v !== "string") {
    const n = Number(params.count ?? 0);
    const form = plurals.select(n);
    v = v[form] ?? v.other ?? v.one;
  }
  if (typeof v !== "string") return key;
  return v.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? ""));
}

export function language(): Language {
  return lang;
}

export function setLanguage(next: Language) {
  lang = next in DICTS ? next : "en";
  plurals = new Intl.PluralRules(lang);
  document.documentElement.lang = lang;
  translateStatic(document);
}

export function translateStatic(root: ParentNode) {
  root.querySelectorAll<HTMLElement>("[data-i18n]").forEach((el) => (el.textContent = t(el.dataset.i18n!)));
  root.querySelectorAll<HTMLElement>("[data-i18n-title]").forEach((el) => (el.title = t(el.dataset.i18nTitle!)));
  root
    .querySelectorAll<HTMLElement>("[data-i18n-aria]")
    .forEach((el) => el.setAttribute("aria-label", t(el.dataset.i18nAria!)));
  root
    .querySelectorAll<HTMLTextAreaElement | HTMLInputElement>("[data-i18n-placeholder]")
    .forEach((el) => (el.placeholder = t(el.dataset.i18nPlaceholder!)));
}
