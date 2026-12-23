# The data viewer

JSON and XML (and YAML and TOML, whose files are small) shown as what they mean instead of as
text. One view, `tree_view.rs` in the app over the `datatree` crate, used by a file's tab, by a
large file's tab, by an HTTP answer and by a value of a table or of the debugger.

## What it looks like

A switch in the corner of the tab, as Markdown has: **Text, Split, Tree, Table**. Table is there
when the shown node is a list of objects.

```
[ find a key, a value or a path          ] 3 of 128  ↑ ↓            Text Split Tree Table
$ › orders › 17 › customer                                      4,120 values · 6 levels · 1.2 MB
┌──────────────────────────────────────────────────────────────────────────────────────┬─────┐
│ v orders                       [ 2,048 ]                                             │ ▂   │
│   v 17                         { 5 }                                                 │ ▅   │
│       id                       90017                                                 │ ▇   │
│       created                  1766491200        2025-12-23 12:00:00 UTC             │ ▅   │
│       color                    ■ "#d97706"                                           │ ▂   │
│     > customer                 { 3 }  name: "Zoë", city: "Łódź", vip: true           │     │
└──────────────────────────────────────────────────────────────────────────────────────┴─────┘
```

- One row, one value, one line. Keys in the text color, values in the colors the theme has for
  strings, numbers and constants, so the tree looks like the file. Everything else (counts, previews,
  dates in words) is dim. No boxes, no badges; guides of the indentation, as in the editor.
- A folded node says how much is in it and how it begins. An element of XML shows its attributes and
  its text on its own row; mixed content is listed in order, text pieces as text.
- What a value is, beside it: a date for a Unix time, a swatch for a color, an underlined link, the
  kind and size of a picture in Base64 (the picture is in the value panel). The value itself is never replaced: what is drawn is what is in
  the file, a number with forty digits too.
- The **value panel** (Space) shows the selected value whole: text with its line breaks, a picture,
  a JWT, the JSON inside a string.
- The **outline** at the right edge is the document from top to bottom; a bar is as long as the
  nesting is deep there. It shows where the view is and where matches are. A click goes there.

## What it does

| | |
| --- | --- |
| Arrows, Home, End, Page Up / Down | move; Right opens or goes in, Left folds or goes out |
| `*`, 1 to 9 | open all below; fold everything to that depth |
| Ctrl+F, F3 | find: a word looks at keys and values, `$.a[3]`, `/a/3` and `data["a"][3]` go there |
| Enter, F2 | edit the value, rename the key |
| Delete, Ctrl+D | remove, duplicate |
| Ctrl+C, Ctrl+Shift+C | copy the value, the path; the menu has JSON Pointer, Python and XPath |
| Space, Ctrl+Enter | the value panel; the place in the text |

An edit replaces the bytes of that value and nothing else, as one Undo step of the editor. Compare
With shows the differences from another file by path, not by line.

## How it stays quick

A tree of a 300 MB file would take gigabytes. `datatree` reads the text once in the background and
keeps only the containers of 64 KB and more: where each one starts and ends, how many children it has,
and where every 64th child begins. Everything smaller is read again when it comes on screen, which is
at most a few milliseconds. The rows are computed from what is open, never listed.

The reader never refuses: a missing bracket, a stray comma or a cut file gives a tree of what is
there, with the first problems named above it. Nothing is recursive. Numbers, repeated keys and
unknown words stay bytes of the file.

YAML and TOML are parsed whole, up to 8 MB, and need a file without errors.
