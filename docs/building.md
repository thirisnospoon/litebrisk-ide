# Building

## From source

```sh
cargo build --release -p litebrisk-ide
```

The binary is `target\release\litebrisk-ide.exe`. Pass a project folder as the argument:

```sh
target\release\litebrisk-ide.exe <project folder>
```

Or build and run in one step:

```sh
cargo run --release -p litebrisk-ide -- examples/demo_project
```

`examples/demo_project` is a small Python project for trying things out. Its SQLite data source `data/shop.db` is generated:

```sh
cargo run -p db --example make_demo
```

### On Linux

The same commands work on Linux x64. GPUI needs these development packages (Ubuntu and Debian names):

```sh
sudo apt-get install pkg-config clang cmake libssl-dev libfontconfig-dev libfreetype-dev \
  libwayland-dev libx11-xcb-dev libxkbcommon-x11-dev libxkbcommon-dev libvulkan-dev libzstd-dev \
  libsqlite3-dev libasound2-dev
```

At run time Litebrisk IDE needs Vulkan (`libvulkan1` and a driver: `mesa-vulkan-drivers` covers Intel, AMD and the llvmpipe software renderer) and X11 (Wayland is built in but not tested yet). Optional: `libsecret-tools` (saved database passwords in the keyring through `secret-tool`), `hunspell` with dictionaries (spell checking), `xdg-utils` (opening links and files).

## Bundled tools

Litebrisk IDE prefers ty, ruff and debugpy from the project interpreter or `PATH`. For machines that have none, a build can carry its own copies, fetched from PyPI with `pip download` (it needs a Python with pip):

```sh
cargo xtask fetch
```

- ty and ruff from the wheels for this system (Windows x64 or Linux x64) go into `vendor/tools`, each with its license from the wheel (`ty.LICENSE.txt`, `ruff.LICENSE.txt`). A tool already present at the wanted version is not downloaded again. The versions are in `xtask/src/fetch.rs`.
- The pure-Python debugpy wheel is unpacked into `vendor/debugpy-lib`.

Development builds look for the tools in these folders. The packages copy them into `lib/`. `scripts\fetch-tools.ps1` and `scripts\fetch-debugpy.ps1` call the same task.

## Portable Windows package

```powershell
cargo xtask package-portable   # --no-build packages an already built exe
```

`scripts\package-portable.ps1 [-NoBuild]` does the same (it calls the xtask). The task builds the release binary (unless `-NoBuild`), runs both fetch scripts, and writes `dist\litebrisk-ide-<version>-windows-x64.zip` (about 39 MB). The version comes from `Cargo.toml`.

The zip contains:

- `litebrisk-ide.exe`
- `README.md`, `LICENSE` (GPL-3.0) and `NOTICE` (its additional term: the credit line)
- `THIRD-PARTY-NOTICES.txt`, the licenses of the Rust crates, icons and color theme palettes compiled into `litebrisk-ide.exe`
- `lib\debugpy`, the debugger, with its license files
- `lib\ty.exe` and `lib\ruff.exe` with their licenses, so code insight and inspections work without installing anything
- `portable`, a marker file that switches on portable mode

`THIRD-PARTY-NOTICES.txt` is committed to the repository. After changing dependencies, regenerate it with `scripts\third-party-notices.ps1`, which reads `cargo metadata` and the license files in the crate sources, and adds `THIRD-PARTY-THEMES.md`, the credits of the color themes.

Before a release, `cargo deny check licenses` (with [cargo-deny](https://github.com/EmbarkStudios/cargo-deny)) checks every crate compiled for Windows and Linux against the licenses allowed in `deny.toml`: permissive ones and MPL-2.0. A new dependency under GPL, LGPL or AGPL fails the check. Where a crate offers a choice (`self_cell` is Apache-2.0 OR GPL-2.0), the permissive license applies.

Unpack it anywhere (a USB stick, a folder without admin rights) and run `litebrisk-ide.exe`. Nothing is installed.

While the `portable` file sits next to the exe, settings, database consoles and saved passwords are kept in a `data` folder next to the exe instead of `%USERPROFILE%\Litebrisk IDE`. Delete `portable` to go back to `%USERPROFILE%\Litebrisk IDE`.

Saved database passwords are encrypted with DPAPI for the current Windows user. On another computer they have to be entered again.

## Linux package

```sh
cargo xtask package-portable   # on Linux: dist/litebrisk-ide-<version>-linux-x64.tar.gz
```

For a release, build it with `scripts/package-linux.sh` instead: it runs the same task in an Ubuntu 22.04 container (`scripts/linux-build.Dockerfile`, needs Docker), so the program needs glibc 2.35 and runs on Ubuntu 22.04, Debian 12 and later. Built directly on a newer system it needs that system's glibc. `objdump -T litebrisk-ide | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1` shows the newest glibc a build needs.

On Linux the same task writes `dist/litebrisk-ide-<version>-linux-x64.tar.gz` (owned by root in the archive, so it unpacks as the user's own files). It holds `litebrisk-ide`, `litebrisk-ide.png` (the menu icon), the README and licenses, `THIRD-PARTY-NOTICES.txt` and `lib/` with debugpy, ty and ruff. There is no `portable` marker: settings live in `~/.config/litebrisk-ide` (`$XDG_CONFIG_HOME`).

Unpack it anywhere and run `./litebrisk-ide`, or install it for the user, without root:

```sh
tar -xzf litebrisk-ide-<version>-linux-x64.tar.gz
litebrisk-ide-<version>-linux-x64/litebrisk-ide --install
```

`--install` copies the folder to `~/.local/share/litebrisk-ide`, writes the menu entry `~/.local/share/applications/litebrisk-ide.desktop` (with "Open with" for Python and the other code types, and for folders), puts the icon into `~/.local/share/icons/hicolor`, and links `~/.local/bin/litebrisk-ide`. A later `--install` of a newer package replaces the files and keeps the options. `litebrisk-ide --uninstall` removes all of that; the settings stay.

The in-app updater updates an installed copy, and an unpacked package in a folder the user can write to, from the `.tar.gz` of the release and its `.sig.json`. The secret update key stays on the maintainer's Windows machine: build the package on Linux, copy it there, and sign it with `update-sign sign <key file> <tar.gz> <version>` (Windows' `tar` reads `.tar.gz`).

Linux specifics, behind the same `platform` interfaces as Windows:

- A second `litebrisk-ide <file>` hands the file to the window that has its project, through a Unix socket in `$XDG_RUNTIME_DIR/litebrisk-ide`.
- Delete moves files to the freedesktop trash (`~/.local/share/Trash`, or `.Trash-<uid>` on other drives), with the `.trashinfo` file managers use to restore them.
- Run configurations, terminals and tools run in their own process groups, so Stop ends the whole tree, and all of them end with Litebrisk IDE.
- Saved database passwords go to the Secret Service keyring (GNOME Keyring, KWallet) through `secret-tool`; the settings file only holds a reference. Without `secret-tool` passwords are not saved.
- Spell checking runs Hunspell with `en_US` and the dictionary of `$LANG`.
- The Terminal offers the login shell (`$SHELL`), then bash, zsh and fish where installed.

## Windows installer

```powershell
cargo xtask package-setup   # --no-build uses the exes already in target\release
```

This builds the portable zip as above, then `crates\setup` (the installer, a small GPUI app), and writes `dist\litebrisk-ide-<version>-setup.exe` (about 43 MB). The zip rides at the end of the setup exe. The setup's manifest is swapped for `crates\setup\setup.manifest`, which asks for no elevation: without it Windows guesses from the name "setup" that it needs administrator rights.

The setup installs for the current user only, with no administrator rights:

- Files go to `%LOCALAPPDATA%\Programs\Litebrisk IDE` (Customize can pick another folder), without the `portable` marker, so settings live in `%USERPROFILE%\Litebrisk IDE`.
- Everything is registered under `HKCU`: Apps & features (with Modify and Uninstall), App Paths, "Open with" for the chosen file types, "Edit with Litebrisk IDE" and "Open Folder in Litebrisk IDE" in Explorer, PATH, and Start menu and Desktop shortcuts.
- `uninstall.exe` in the install folder is the same setup without the zip. It runs from a temporary copy so that it can delete the folder. `--modify` changes the options. `--silent` works for both (`--delete-settings` also removes `%USERPROFILE%\Litebrisk IDE`). The setup takes `--silent --dir <folder>`.

The in-app updater updates an installed copy in place from the same zip and keeps the version in Apps & features current.

A file or folder opened from Explorer goes to a running Litebrisk IDE window when one has its project open. A file goes to the deepest such project. Anything else starts a new window.

### Signing

Set `LITEBRISK_IDE_SIGN` to a signing command, with `{file}` where the path goes. The xtasks then sign `litebrisk-ide.exe` before it is zipped, and the setup after the zip is appended. For example, with a certificate in the store:

```powershell
$env:LITEBRISK_IDE_SIGN = 'signtool sign /fd sha256 /tr http://time.certum.pl /td sha256 /a {file}'
cargo xtask package-setup
```

The setup finds its zip in front of the signature, so signing does not break it. `uninstall.exe` is cut from the setup before the signature, so it is unsigned. Without `LITEBRISK_IDE_SIGN`, nothing is signed.

This Authenticode signature is for Windows (SmartScreen, "Verified publisher"). The in-app updater does not rely on it; it checks the signed update manifest below.

### Signed update manifest

The in-app updater installs a release only when it comes with `litebrisk-ide-<version>-windows-x64.zip.sig.json`, a manifest signed with Litebrisk IDE's own ed25519 key. The manifest holds the version, the SHA-256 of the zip and the SHA-256 of every file in it. The public key is compiled into Litebrisk IDE (`UPDATE_PUBLIC_KEYS` in `crates/update/src/lib.rs`); the secret key is never in the repository. An update is refused, and the dialog sends the user to the release page instead, when any of these fail: the manifest is there and its signature verifies, its version is the release's and newer than the running one, the zip matches it (and GitHub's digest), and the unpacked files are exactly the manifest's files. The format is described in `crates/update/src/manifest.rs`.

The key file is the 32-byte ed25519 seed as 64 hex digits on one line. The tool for it is an example of `update`:

```powershell
cargo run -p update --example update-sign -- keygen <key file>                 # once: a new key, prints the public key
cargo run -p update --example update-sign -- pubkey <key file>                 # the public key of a key file
cargo run -p update --example update-sign -- sign <key file> <zip> <version>   # writes <zip>.sig.json
cargo run -p update --example update-sign -- verify <zip> [<public key>]      # checks it as an update would
```

Once, before the first signed release:

1. `cargo run -p update --example update-sign -- keygen D:\keys\litebrisk-ide-update.key`, outside the repository. Keep a backup of the file (a password manager). Whoever has it can sign updates that every installed Litebrisk IDE accepts.
2. Put the printed public key into `UPDATE_PUBLIC_KEYS`, replacing the placeholder, and commit that. Until then every Litebrisk IDE built from this tree refuses in-place updates.

`scripts\set-update-key.ps1 [-KeyFile <path>]` (by default `%USERPROFILE%\.litebrisk-ide-keys\litebrisk-ide-update.key`) does both steps: it makes the key (or uses the file if it exists), writes its public key into `UPDATE_PUBLIC_KEYS` and runs the update tests. The commit is left to you.

For each release:

1. Bump the version and build the packages with the key: `$env:LITEBRISK_IDE_UPDATE_KEY_FILE = 'D:\keys\litebrisk-ide-update.key'; cargo xtask package-setup` (or `scripts\package-portable.ps1 -KeyFile D:\keys\litebrisk-ide-update.key`). `cargo xtask package-portable` and `package-setup` then write `dist\litebrisk-ide-<version>-windows-x64.zip.sig.json` next to the zip and check it. Without `LITEBRISK_IDE_UPDATE_KEY_FILE` they warn and write no manifest.
2. `cargo run -p update --example update-sign -- verify dist\litebrisk-ide-<version>-windows-x64.zip` checks it against the key compiled into this tree.
3. Upload the zip, its `.sig.json` and the setup to the GitHub release (tag `v<version>`). A release without the `.sig.json` is still offered, but only as a manual download.

To rotate the key, add the new public key to `UPDATE_PUBLIC_KEYS` next to the old one, release with the old key until most installs have that version, then sign with the new key and later drop the old one. In a GitHub Actions workflow, keep the key file's text in a repository secret (for example `LITEBRISK_IDE_UPDATE_KEY`), write it to a file in `$env:RUNNER_TEMP` in the step that packages, and point `LITEBRISK_IDE_UPDATE_KEY_FILE` at that file.

## Size, startup and memory budget

```powershell
cargo xtask budget
```

`scripts\budget.ps1` takes the same options in PowerShell form (`-Build`, `-SizeOnly`, …) and calls the xtask. Options: `--build` (build first), `--package` (rebuild the zip), `--runs 3`, `--no-membudget`, `--size-only` (sizes only, as in CI), `--out results.json`, and `--exe`, `--smoke-exe`, `--zip`, `--project` to measure something other than the defaults (`target\release\litebrisk-ide.exe`, `target\smoke\litebrisk-ide.exe`, the newest `dist\*.zip`, `examples\demo_project`).

`LITEBRISK_IDE_SMOKE_MEMBUDGET` is a smoke, so it runs on the build with the `smoke` feature; the release exe has no smokes. `-Build` builds both, the smoke one with `--profile smoke` (release without LTO, see [testing.md](testing.md#smoke-tests)).

One run takes under a minute on an already built `target\release\litebrisk-ide.exe`. It measures:

- the size of `litebrisk-ide.exe` and of the zip in `dist\`;
- the time from process start to the first drawn window frame: the median of `-Runs` launches on `examples\demo_project`, the first (cold) launch separately, and a breakdown by step (settings, GPUI init, window creation, Workspace, Git, first frame);
- the working set after 5 s of idle;
- the result of `LITEBRISK_IDE_SMOKE_MEMBUDGET` on a temporary copy of the project, and the peak memory of ty and ruff during it.

Limits are set in `$Limits` at the top of the script:

| Metric | Limit |
|---|---|
| `litebrisk-ide.exe` | 40 MB |
| zip | 44 MB |
| start to first frame (median) | 400 ms |
| working set at idle | 110 MB |
| working set at the end of `LITEBRISK_IDE_SMOKE_MEMBUDGET` | 200 MB |

The cold start, the startup breakdown, private bytes and the ty and ruff peaks are reported but not checked.

The script exits with 1 when a limit is exceeded and with 2 when something cannot be measured. Every launch gets a fresh `APPDATA` in a temporary folder, so the machine's own settings and history do not affect the result.

Inside the app, the measurements are made by `LITEBRISK_IDE_BUDGET=<report.json>`; see [testing.md](testing.md#budget-probe).

## Icon and version resource

The icon is `assets/litebrisk-ide.ico`. It and the other logo files (`assets/litebrisk-ide.png`
for the installer, `docs/images/litebrisk-ide-logo.png` for the README) are made from
`assets/logo.png`, the 1024x1024 logo, by `assets/make_icon.py`, which needs Pillow:

```sh
python assets/make_icon.py
```

Given the 2048x2048 original as an argument, the script first cuts `assets/logo.png` out of it.

On Windows, `crates/litebrisk-ide/build.rs` compiles `crates/litebrisk-ide/app.rc` into the executable with the `embed-resource` crate. The resource file holds the icon (resource ID 1, which GPUI uses as the window and taskbar icon) and the version information. The version numbers in `app.rc` are written out by hand and are not read from `Cargo.toml`.
