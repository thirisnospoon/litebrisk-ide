gpui 0.2.2, patched
===================

GPUI from https://github.com/zed-industries/zed (`gpui` on crates.io),
Apache-2.0, as released, without its examples, plus the fixes below. Litebrisk IDE wires it in
through `[patch.crates-io]` in the root `Cargo.toml`. `README.md` is GPUI's own
(the crate's docs include it).

`App::window_invalidators_by_entity` kept an entry for every entity that was
ever drawn or notified, released ones too: in a long session that opens and
closes files it grew by about 3 KB a minute and never shrank. `src/app.rs` now
removes an entry when no window tracks the entity any more, when a notified
entity has no window, and when the entity is released. The changed lines are
marked `litebrisk:`.

Startup on Windows: `WindowsPlatform::new` made the Direct3D device, the
DirectWrite text system, OLE and the drag-and-drop helper one after another, and
the adapter probe made a whole Direct3D device only to drop it and make a second
one. Now the probe's device is kept (`directx_devices.rs`), and the device and
the device-independent half of DirectWrite (`DirectWritePrep` in
`direct_write.rs`) are made on two threads while the main thread does OLE, the
drag-and-drop helper, the icon and the Windows version (`platform.rs`). The
platform is ready in about 95 ms instead of 210. The changed lines are marked
`litebrisk:`.

`src/taffy.rs` line 312 spells two literals as `0.0_f32` and `1.0_f32`: as a path
dependency GPUI's warnings show in every build, and the current compiler warns
about the untyped ones.

AltGr on Windows: whether the keyboard layout has AltGr was looked up in a list
of 16 languages, so on Croatian, Ukrainian, Danish, Italian, Swiss and other
layouts AltGr+key arrived as a Ctrl+Alt shortcut instead of typing its
character. `src/platform/windows/keyboard.rs` now asks the layout (does some key
give a character with Ctrl+Alt held?) and keeps the answer per layout, and
`events.rs` uses that. The changed lines are marked `litebrisk:`.

Idle frames on Windows: the vsync thread invalidated every window on every monitor frame, so
an idle program woke 60 to 240 times a second. `FrameGate` in
`src/platform/windows/vsync.rs` lets the thread rest after 10 frames in which no message
was handled, nothing was drawn and no next frame was asked for
(`PlatformWindow::frame_wanted`), and wakes it at the first of these. A resting thread still
checks for a lost GPU device once a second. Marked `litebrisk:`.

The `image` crate is built with the formats GPUI names (`ImageFormat`) and ICO, not with its
defaults: EXR, AVIF, QOI and the rest only made the program and its build bigger.

Very long lines: `ShapedLine::placed` in `src/text_system/line.rs` puts a piece of a
line, shaped alone, where it sits in the whole line, so the editor shapes only the
part of a 600 KB line that is in view. Marked `litebrisk:`.

X11 event queue: xcb reads events that arrive while it waits for a reply (the
`MapNotify` of a new window, say) into its own queue, and the socket then has
nothing to wake the event loop. A window stayed black until the first mouse move.
`X11Client::run` in `src/platform/linux/x11/client.rs` now drains the queue after
every dispatch. Marked `litebrisk:`.

Software rendering on Linux: with llvmpipe (Xvfb, a VM without a GPU) MAILBOX
presentation held frames back until the X server sent events. `BladeRenderer::new`
in `src/platform/blade/blade_renderer.rs` uses FIFO when the adapter is software
emulated. Marked `litebrisk:`.

Quit while launching on Linux: a `quit` from the first window's setup came before
the event loop ran, and calloop clears its stop flag when `run` starts, so the
process never ended. `LinuxPlatform::run` in `src/platform/linux/platform.rs`
skips the loop when a quit was already asked for. Marked `litebrisk:`.

X11 visual: windows took the 32-bit (alpha) visual whenever the server had one. With
no compositor nothing blends it, and Mesa before 24 (Ubuntu 22.04, llvmpipe) then
presented nothing: the window stayed black. `X11WindowState::new` in
`src/platform/linux/x11/window.rs` takes it only when a compositor runs. Marked
`litebrisk:`.

This copy goes once a GPUI release has these fixes.

`ExternalPaths::new` in `src/interactive.rs` builds the paths of a file drop, and
`DispatchEventResult` in `src/window.rs` is public, so the IDE's smoke tests can send a whole
drop from the file manager through `Window::dispatch_event`.
Marked `litebrisk:`.

`TextSystem::glyph_image` and `GlyphImage` in `src/text_system.rs` give a glyph's pixels, so
the IDE can draw text into a picture (Copy Code as Picture) without a window. Marked
`litebrisk:`.

Window handles on X11: asking an X11 window for its raw handle panicked with "not
implemented". `HasWindowHandle for X11Window` in `src/platform/linux/x11/window.rs` gives the
window's id, and the display handle is an error. Marked `litebrisk:`.

Clipboard on Windows: `OpenClipboard` was tried once, so a paste right after a copy found
nothing while another program (clipboard history, a remote desktop) was reading the copy.
`open_clipboard` in `src/platform/windows/clipboard.rs` tries again for up to 0.1 s. Marked
`litebrisk:`.

A picture of a window: `Window::picture` draws the window anew, reads the pixels back from the
renderer (`picture` in `directx_renderer.rs` and `blade_renderer.rs`) and lists the texts it
painted (`PaintedText` in `src/text_system/line.rs`), so the IDE makes Clean Screenshot without
reading the screen. Marked `litebrisk:`.

Text measured twice: `TextLayout::layout` in `src/elements/text.rs` cut its text runs to the
shortened text of one width and used them again for another. With a character of several bytes
at the old end (`”`, Cyrillic) the program ended. It cuts a copy now. Marked `litebrisk:`.
