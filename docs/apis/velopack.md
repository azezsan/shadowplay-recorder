# Velopack

What the new app (`crates/app`) relies on to be installed and to update itself. Checked against the `velopack` crate's source, the `vpk` packer run on macOS for Windows, and <https://docs.velopack.io> on 2026-12-10. The Tauri app does not use Velopack; its installer and updater are Tauri's (`CLAUDE.md`, "Releasing").

## Versions

| Part       | Version    | Licence | From                                                      |
| ---------- | ---------- | ------- | --------------------------------------------------------- |
| `velopack` | `=1.2.161` | MIT     | crates.io, `velopack/velopack`                            |
| `vpk`      | `1.2.161`  | MIT     | NuGet, a .NET tool; needs the .NET 8 SDK                  |
| .NET SDK   | `8.0.x`    | MIT     | `actions/setup-dotnet` on CI; used to pack, never shipped |

The packer and the crate must be the same version: the packer puts its own `Update.exe` into every package, and the crate starts it. `crates/app/Cargo.toml` pins the crate exactly, and the workflows install the packer at whatever `node scripts/app-package.ts vpk-version` reads from that file.

**To raise the version:** change the `velopack` line in `crates/app/Cargo.toml`, run `pnpm check`, and read the Velopack release notes for a change to the package layout or to `Update.exe`'s arguments. Installed copies keep the `Update.exe` they were installed with until an update replaces it.

**Advisories ignored for it:** `velopack` 1.2.161 needs `zip` 8.6, which has eight open advisories fixed only in `zip` 9. They concern `ZipArchive::extract`, `ZipStreamReader`, AES entries and the `legacy-zip` feature. Velopack uses none of these: it reads a package with `ZipArchive::by_index` and writes each entry itself to a path of its own. `deny.toml` ignores the eight by id. The 1.3 pre-releases of Velopack are built on `zip` 9; when a stable one is out, raise the version and delete those lines.

## What a release is made of

`vpk pack` turns a folder of files into these, named after the pack id and the channel `win`:

- `<id>-win-Setup.exe`: the installer a friend downloads. One click, no questions. It installs for the current user into `%LocalAppData%\<id>` and needs no administrator rights. It adds a Start menu and a desktop shortcut and an entry in "Installed apps", then starts the app.
- `<id>-<version>-full.nupkg`: the update package. A zip of the staged folder plus Velopack's own files.
- `<id>-<version>-delta.nupkg`: the small update package, a diff from the previous full package. Made only when the previous release's full package is in the output folder before packing.
- `releases.win.json`: the release feed. It lists packages with their size, SHA-1 and SHA-256. It is the only way an installed copy finds a release.
- `<id>-win-Portable.zip`: the app with `Update.exe`, unpacked by hand. Published, not otherwise used.
- `RELEASES` and `assets.win.json`: for Squirrel migration and for `vpk upload`. Not published.

The installed layout is `%LocalAppData%\<id>\current\` (the staged folder: the app, FFmpeg's libraries, `LICENSE`, `THIRD-PARTY-NOTICES.md`), `Update.exe`, and a stub exe the shortcuts point at. An update replaces `current` whole, so nothing the app writes may live there. The app's data is in `%LocalAppData%\Valet`, a different folder from the pack id's on purpose: uninstalling removes the pack id's folder entirely.

**The pack id never changes** once a release is out (`PACKAGE.id` in `scripts/app-package.ts`). A copy installed under another id is another app. It is `azezsan.valet`, after the app's name (#23); confirm the name before the first tag, because after it the id is fixed for good.

Packages are not code-signed. Windows SmartScreen warns on the Setup, as it does on today's installer. An update is checked against the feed's SHA-256; the feed itself is trusted because it comes from GitHub over HTTPS. There is no separate signing key, unlike Tauri's updater.

## How releases stay hidden from the Tauri app

Both apps publish to the same repository's GitHub Releases. The Tauri app's updater reads `latest.json` from the repository's _latest_ release (`plugins.updater.endpoints` in `src-tauri/tauri.conf.json`). GitHub never treats a pre-release as the latest. So:

- The new app's releases are **pre-releases**, tagged `app-v<version>`, created as a pre-release from the start (`gh release create --prerelease --latest=false`), and carry no `latest.json`.
- The new app reads pre-releases: `GithubSource::new(repo, None, true)`.
- The tag `app-v*` does not match `v*`, so it does not start the Tauri app's release workflow, and `v*` does not start the new app's.

`pnpm app:release` checks all of this on the published release and fails loudly if any of it is not so.

What follows from sharing the repository:

- **Velopack reads the ten most recent releases** (`/releases?per_page=10`, newest first), takes `releases.win.json` from each that has one, and merges them. Releases of the Tauri app have none and are skipped. If more than ten releases of the Tauri app were published after the newest release of the new app, installed copies of the new app would stop seeing it. Until the switch-over, release the new app again before that happens.
- **Without a token GitHub allows 60 requests an hour per address.** A check costs one such request, and a download one more; the feeds and packages themselves are plain downloads. The core checks every four hours.
- **Marking a release of the Tauri app as a pre-release** (how a bad one is withdrawn) does not affect the new app: that release has no feed.
- **Withdrawing a release of the new app:** delete the release's assets or the release. Copies that have not updated yet no longer find it. Copies that have are not rolled back: Velopack only moves to a higher version unless downgrades are switched on, which they are not. Fix forward.

## What the app relies on from the crate

- **`VelopackApp::build().run()` is the first thing `main` does.** The Setup, an update and the uninstaller each start the app with `--veloapp-install`, `--veloapp-updated`, `--veloapp-obsolete` or `--veloapp-uninstall` and a version, and kill it unless it exits within 15 to 30 seconds. `run()` exits the process for those. On a normal launch it returns. In a copy that was not installed it logs an error and returns.
- **`.set_auto_apply_on_startup(false)`.** By default `run()` installs an update that was downloaded earlier and restarts. The app leaves every install to the core's rule instead; the next attempt finds the package on disk, skips the download and installs it.
- **`UpdateManager::new(source, None, None)` fails in a copy that was not installed.** It looks for `Update.exe` in the folder above the running exe. A development build, a test binary and the bare exe from CI therefore never update, with no special case in the code.
- **`check_for_updates()`** returns `UpdateAvailable(info)` only for a higher version. `info.TargetFullRelease.Version` is the version shown to the user.
- **`download_updates(&info, progress)`** downloads the deltas, or the full package if there is no usable delta, checks size and checksum, and leaves a full package in `%LocalAppData%\<id>\packages`. It takes a lock, so two downloads cannot run at once. `progress` is an optional `mpsc::Sender<i16>` of percentages, which the app does not use yet.
- **`wait_exit_then_apply_updates(&info, silent, restart, args)`** starts `Update.exe` and returns at once. `Update.exe` waits up to 60 seconds for the app to exit, swaps `current`, and starts the app with `args`. So "install" for this app means "start the updater, then quit". If the app has not exited in time the update is abandoned and the next attempt tries again. If another program holds a file in `current`, the updater may ask the user to close it.
- **Velopack logs through the `log` crate** under the target `velopack`. The app's log shows only `recorder_*` targets, so Velopack's own lines are dropped.
- **The crate builds on macOS,** where every operation reports that the app is not installed. That is what lets the app crate stay free of Windows-only code.

## What packing relies on

- `vpk pack --packId --packVersion --packDir --mainExe --packTitle --packAuthors --channel win --runtime win-x64 --outputDir`. Without `--runtime` the packer assumes a 32-bit app.
- The version is semver with three parts.
- To make the delta, the previous full package and its `releases.win.json` are copied into the output folder before packing. The packer then writes a feed that lists both versions.
- The packer runs on macOS for Windows as `vpk "[win]" pack ...`. That is how the script was tried without a Windows machine: `scripts/app-package.ts` with a stand-in exe produced the Setup, the full package, a delta against a first version, and the feed. A real build of the app has only been packed by CI.
- No icon is set yet (`--icon` needs an `.ico`; the app has none). The Setup and the shortcuts show Velopack's default icon.

## Not verified

Everything that needs Windows or a real release: the Setup installing without an administrator prompt, the installed app starting, an installed copy finding a pre-release, downloading it and restarting into it, the restart starting in the tray, the uninstaller, and the workflow run itself. The owner checks these with the first tag.
