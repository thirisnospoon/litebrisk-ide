# Translations

The interface text is English in the code, and English is the fallback. Every other
language is a gettext `.po` file in [`crates/i18n/locales`](../crates/i18n/locales),
built into the executable.

## What is translated

The main menu, every action title (menus, Find Action, Search Everywhere) and the
Settings dialog. Other dialogs, tool windows and messages are English for now; they move
to the catalogs batch by batch.

## Correcting a translation

Edit the `msgstr` of the entry in the language's `.po` file (a text editor works, and so
does Poedit or any other `.po` editor), build, and open a pull request. Keep placeholders
such as `{n}` as they are; their order may change.

## Adding a language

1. Copy `zh-CN.po` to `<code>.po` (a BCP 47 code: `de`, `pt-BR`, `ja`) and replace every
   `msgstr` (an empty `msgstr` falls back to English).
2. Add the file to `CATALOGS` and the language with its own name to `LANGUAGES` in
   `crates/i18n/src/lib.rs`, and teach `for_locale` which system locales pick it.
3. `cargo test -p i18n` checks that the file parses, has no duplicate entries and keeps
   the placeholders of every English string.

## In code

`i18n::tr("English text")` returns the text in the interface language. `i18n::trf` fills
`{name}` placeholders: `trf("{n} file(s)", &[("n", &count.to_string())])`. New strings go
to every `.po` file; a missing one shows in English.
