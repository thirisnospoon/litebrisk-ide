# Translations

The interface text is English in the code, and English is the fallback. Every other
language is a gettext `.po` file in [`crates/i18n/locales`](../crates/i18n/locales),
built into the executable.

## What is translated

The whole interface: menus, actions, tool windows, dialogs, popups, tooltips and
messages. Output of the tools themselves (git, ruff, ty, pip, the console) and code stay as
they are.

Languages: Simplified Chinese (`zh-CN`), Traditional Chinese (`zh-TW`), Japanese (`ja`),
Korean (`ko`), Russian (`ru`), Ukrainian (`uk`), German (`de`), French (`fr`), Spanish
(`es`) and Brazilian Portuguese (`pt-BR`). The first versions were machine-assisted;
corrections from native speakers are the most useful contribution.

## Correcting a translation

Edit the `msgstr` of the entry in the language's `.po` file (a text editor works, and so
does Poedit or any other `.po` editor), build, and open a pull request. Keep placeholders
such as `{n}` as they are; their order may change.

## Adding a language

1. Create `<code>.po` (a BCP 47 code such as `it` or `pl`) with the header of another
   catalog, run `cargo xtask i18n` to fill in every English string, and write the
   `msgstr` of each (an empty `msgstr` falls back to English).
2. Add the file to `CATALOGS` and the language with its own name to `LANGUAGES` in
   `crates/i18n/src/lib.rs`, and teach `for_locale` which system locales pick it.
3. `cargo test -p i18n` checks that the file parses, has no duplicate entries and keeps
   the placeholders of every English string.

## In code

- `i18n::tr("English text")` returns the text in the interface language.
- `i18n::trf` fills `{name}` placeholders: `trf("{n} files", &[("n", &count.to_string())])`.
  Keep a sentence one string, and write singular and plural as two strings.
- `i18n::mark("English text")` returns the text unchanged; it marks text that is kept in
  English (a constant, a saved value, a key) and goes through `tr` where it is shown.
- `cargo xtask i18n` collects the literals of `tr`, `trf` and `mark` and the action titles,
  and brings every `.po` file up to date: new strings added untranslated, unused ones
  dropped. `cargo test -p i18n` fails while a catalog lacks a string.
