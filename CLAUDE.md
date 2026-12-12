# ShadowPlay Recorder

A Windows tray app that records each Deadlock match with NVIDIA ShadowPlay, names the recording after the match id, and keeps the recordings folder under a size cap. It replaces a Python script that needed a terminal and hand-edited config files to set up.

## Rewrite in progress

Spec #21 (`gh issue view 21`) rewrites the app: it will record any game by itself, on any graphics card, and keep, cut and share the video. Until the rewrite replaces today's app, both live in this repo. The rest of this file describes today's app, which stays releasable and whose rules still hold for its code. Where a section below and this one disagree about new code, this one wins.

What changes, and when:

- **Window**: a Rust-drawn GPUI window replaces the Tauri shell and the Svelte UI (`docs/adr/0001-gpui-window.md`). `src-tauri/`, `src/` and `src/lib/bindings.ts` are removed once the new window does everything they do. Build no new feature in them; fix them only to keep today's app working.
- **Recorder**: a built-in recorder replaces ShadowPlay, behind an interface and in a child process (`docs/adr/0004-built-in-recorder-only.md`). The overlay client, the overlay repair and `docs/apis/nvidia-overlay.md` stay until the rewrite replaces today's app, then go.
- **Scope**: the Brief's "Deadlock only", "NVIDIA only" and "no database" stop being true for new code. A game without a detector is recorded per play session, and the library keeps a SQLite index beside the files (`docs/adr/0005-file-system-is-the-librarys-truth.md`).
- **Licence**: the repo is GPL-3.0-or-later (`docs/adr/0002-gpl-licence.md`). A part that ships with the app gets a notice in `THIRD-PARTY-NOTICES.md`.
- **Media**: `crates/media` is the only crate that talks to FFmpeg or to the sound device. FFmpeg is pinned and fetched by `scripts/ffmpeg.ts` (`docs/apis/ffmpeg.md`).
- **Render**: `crates/render` is the only crate that talks to the graphics card through wgpu (`docs/apis/wgpu.md`). Every picture shown from a video and every exported frame is drawn by its renderer (`docs/adr/0003-one-renderer-for-preview-and-export.md`).

Rules for rewrite code:

- Logic still goes in a core with no window, media or graphics dependency, and behaviour is still tested through the engine step with fakes. A fake recorder takes the place of the fake overlay.
- Windows-only code may live in the core's `platform` module, in `recorder-site-window`'s `windows.rs` (WebView2 and the site window's place) and in the capture code of the built-in recorder, and nowhere else. Everything except real capture must build, run and be tested on macOS.
- "The shell crate has no tests" and "commit the regenerated bindings" are rules for the Tauri shell. They do not carry over to the new window.
- New crates, their names and their commands are decided by the tickets that add them. Read the workspace `Cargo.toml` and each crate's own doc comment for the layout as it is now; the Layout section below lists only today's app until those tickets update it.
- `pnpm check` stays the one check, and the tickets extend it as crates arrive.
- Read the ADRs in `docs/adr/` before working in an area they cover, and use the new words in `GLOSSARY.md`.

## Brief

- **Problem**: the script needed `uv`, an admin hand-edit of the NVIDIA overlay config, a hand-edited `config.toml` and a startup shortcut. A friend could not install it.
- **Users**: the owner and a few friends.
- **Surface**: one Windows desktop app: a tray icon and one window with a setup checklist, live status, settings and activity.
- **Data**: a JSON settings file and a rotating log file in the app's data folders. Nothing sensitive, no database.
- **Integrations**: the NVIDIA overlay's debug port (`docs/apis/nvidia-overlay.md`), Deadlock's console log, the Steam install, and GitHub Releases.
- **Load**: a background loop that polls a process, a log file and a folder once a second.
- **Language**: English, left to right.
- **Tier**: tool.

## Stack

- **Shell**: Tauri 2, Windows only, NSIS installer installed per user.
- **Backend**: Rust. All logic lives in `recorder-core`, which has no Tauri dependency.
- **UI**: Svelte 5 in runes mode, Vite, Tailwind 4, shadcn-svelte.
- **Boundary**: tauri-specta generates `src/lib/bindings.ts` from the Rust commands and events. The UI imports from it and never calls `invoke` by name.
- **Storage**: one JSON settings file. No database.
- **New app**: `crates/app` is Valet, the app that replaces the Tauri one (spec #21): a GPUI window with GPUI Kit controls and a `tray-icon` tray, around the same `recorder-core`. Versions and what is relied on are in `docs/apis/gpui.md`. Velopack installs and updates it (`docs/apis/velopack.md`). Both apps are built until the new one does everything the Tauri one does.
- **Licence**: GPL-3.0-or-later (`LICENSE`), set once under `[workspace.package]` in the root `Cargo.toml` and inherited by every crate.
- **Quality**: rustfmt, Clippy with warnings as errors, cargo-deny, Rust tests, Prettier, ESLint, svelte-check, `pnpm audit`, gitleaks.
- **CI**: GitHub Actions runs `pnpm check` on a Windows runner for every PR and for `main`.

Nothing is hosted. The repo is `azezsan/valet` on GitHub, owned by the `azezsan` account. It was `azezsan/shadowplay-recorder` until 2026-12-12. GitHub redirects the old name, and installed copies of the Tauri app still fetch their updates through it, so never make a new repo with that name in the account: it would take over the redirect.

## Commands

- `pnpm check` verifies a change. It runs every generator, formatter, linter and test, and is what CI runs.
- `pnpm dev` runs the app with live reload.
- `pnpm app:dev` runs the new app, building the recorder process first. Its activity is also printed to the terminal. `pnpm app:dev --play <video>` plays a video file at start.
- `pnpm ffmpeg` sets up the pinned FFmpeg. On macOS run it once before the first build; `pnpm check` and `pnpm app:dev` run it themselves.
- `pnpm format` formats everything.
- `pnpm merge <pr>` merges a PR once its checks pass and waits for `main` to go green.
- `pnpm release` tags `main` with its app version, waits for the release build, and checks the published assets.
- `pnpm app:release` does the same for the new app, with a tag of its own.

## Rules that hold everywhere

- The app only works on Windows with an NVIDIA GPU, and agents work on macOS. Code that calls Windows goes in `recorder-core`'s `platform` module and nowhere else. Everything else must build and be tested on macOS.
- On macOS `pnpm check` also lints `recorder-core`, `recorder-process` and `recorder-site-window` for the Windows target. Neither shell crate can be cross-checked, so keep Windows-only code out of both. For the new app the reason is GPUI's build script: for Windows it embeds an app manifest with a resource compiler (`llvm-rc`), which macOS does not have.
- The Tauri shell crate has no tests, because its test binary cannot load on Windows. Put logic in `recorder-core`.
- The new app's tests drive it through its event channel and, as a person would, through clicks and typing in GPUI's test context, and read what the window shows. They cover what the window does, not the tray or the real platform window.
- Behaviour is tested through the engine step with fakes, not through the UI. Recording a real match is verified by the owner by hand.
- Media tests make their videos with FFmpeg when they run (`recorder_media::testing`). No video file is committed.
- The renderer is tested by drawing frames from videos made when the tests run and comparing them with the pictures stored in `crates/render/tests/pictures`, within a tolerance. `UPDATE_PICTURES=1` stores new ones after a change that is meant to be seen; look at them before committing.
- The library is tested over temporary folders: the core's scan, index and listing by themselves, and the page through the app's window.
- What the look-back window asks of the screen (the window in front, hiding from capture) is behind `look_back::Screen` in the app. Its tests use a fake and write the recording they read piece by piece (`recorder_media::testing::BeingWritten`).
- What a PC says about cloud folders is behind `recorder_core::cloud::Pc`. Tests use `cloud::testing::FakePc`; a test of the app never asks the real PC.
- After changing a command, an event or a type that crosses to the UI, run `pnpm check` and commit the regenerated `src/lib/bindings.ts`.
- Timings, NVIDIA command names and the recordable-map list are constants, not settings.
- Use the words in `GLOSSARY.md`.

## Layout

One line per area. Details live in each module's own doc comment.

- `crates/app/` is `recorder-app`, the new app, named Valet (#23) and built as `valet.exe`: the engine thread, the hotkeys thread, the activity's logger, the tray, the window with its sidebar and pages and its clip confirmation, the player that opens over them (`crates/app/src/player/`), the share panel that opens over both (`crates/app/src/share/`), the look-back window that opens over the game (`crates/app/src/look_back/`), the picture viewer (`crates/app/src/viewer.rs`), the editor that opens over the pages and the player, with its drafts, its zoom sheet and its text tile, chips and panel (`crates/app/src/editor/`, with the export's options in `export_panel.rs`, the speed sheet in `pace.rs`, and the Sound tile, Add sound and Add clip in `sound.rs`), the picture editor that opens over the viewer, with its tools and Save (`crates/app/src/editor/picture/`), posting to a site with its status line and the accounts page (`crates/app/src/posting/`), the making of the library's thumbnails, and the making of clips from instant replay's ring file. Start at `crates/app/src/main.rs`.
- `crates/media/` is `recorder-media`: a video file's facts, decoding (with an HDR picture's signal kept for the renderer when asked), one still picture for a thumbnail, the player and its sound clock (with speed, loop, one-picture steps and volume), the reading of a recording while it is still being written (`growing.rs`), sound output, the shutter sound, the copies made for sharing (a part cut out as it is, or re-encoded to H.264 and AAC), an edit's parts decoded and played as one video (`parts.rs`), each at its own pace (`paced.rs`, with the sound stretched to keep its pitch in `paced_sound.rs` and `stretch.rs`), what an export is written with (key frames, every sound track read, parts copied without re-encoding, and an encoder to H.264, HEVC or AV1 with AAC, to a quality or a bitrate, whose encoders are tried in the order of `encoders.rs`), a GIF (`gif.rs`), encoded packets written into an MP4 as they are (`packets`, for clips from instant replay's ring file), an edit's sound mixed with its levels, fades, added sounds and cuts that do not click, for the preview and the export alike (`edit_sound.rs`), an edit's pictures from several videos with that sound (`edit_decoder.rs`), and small test videos and sounds. Start at `crates/media/src/lib.rs`.
- `crates/render/` is `recorder-render`: the renderer, which draws a decoded picture or the frame of an edit at any size, a zoomed part as the area it shows (`edit_canvas.rs`, which the preview and the export both draw through), hides what is under a blur's box (`blur.rs`), mixes a cut's transition from the frames of its two parts (`transition.rs`), draws every picture in the edit's colours, turns an edit into pieces each at its pace (`pieces.rs`), draws a vertical edit cropped or over a mirrored blur of itself, brings HDR down to normal brightness, lays an edit's texts over it in fonts of its own (`text.rs`, `docs/apis/cosmic-text.md`), and writes an export as its options say (`export.rs`), and draws a screenshot's edit, cropped, with its marks filled in on the processor (`picture_canvas.rs`, `marks.rs`). Start at `crates/render/src/lib.rs`.
- `crates/recorder/` is `recorder-process`, the recorder process: the child exe that hosts OBS's engine, its stand-in, instant replay kept beside a recording, the keeping of its ring file (`ring`, and `ring_output` for OBS; `docs/apis/replay-ring.md`), the rules for which capture gives the picture (game capture, a chosen app or screen), the writing of a screenshot, and the build script that places the OBS runtime. Start at `crates/recorder/src/lib.rs`, and read `docs/apis/libobs.md` first.
- `crates/core/` is `recorder-core`: match detection, the match session, the recorder interface with the built-in recorder (the new app's) and the ShadowPlay recorder (today's app's) behind it, the quality settings (HDR among them) and the plan of video encoders to try, the steps that record a game lighter when its recording falls behind (`lighter`), the overlay client, the app's side of the recorder process, recordings with their names and their games' folders, the retention rules, hotkeys and the marks they make, the rules of instant replay (`instant_replay.rs`), the rules of look back (`look_back.rs`, with the engine's part in `engine/look_back.rs`), its ring file on disk (`replay_ring` for the encrypted file, `replay_disk` for where it goes, the journal and what is recovered; `docs/apis/replay-ring.md`), controller combinations (`docs/apis/windows-controllers.md`), setup checks, the activity's log file, the report, notices, the edit (plain data: one video's parts, with split, delete, the undo history, the editor's keys, the plan and name of an export, and the drafts kept for videos, and a part's zoom with its area and ease, and the blurs with their boxes and times, and a cut's transition with what a frame around it is mixed from (`edit/transition.rs`), and colours with their looks, sliders and the one matrix they come down to (`edit/colours.rs`), and each part's speed, playing backwards and holds, with the eases between (`edit/pace.rs`), and the vertical 9:16 form, cropped or over a blurred background (`edit/vertical.rs`), the texts laid over the video (`edit/text.rs`), a screenshot's edit with its crop, its marks and its saved name (`edit/picture.rs`), and an export's options with what they make of the file (`edit/export_options.rs`), and the sound tracks' levels, the fades, the added sounds and the joined videos (`edit/sound.rs`); `edit.rs` and `edit/`), the site browser (step lists, the driver that runs them, and the sites themselves, each with its step list; `docs/apis/x.md`, `docs/apis/tiktok.md`, `docs/apis/instagram.md`, `docs/apis/youtube.md`), posting's rules (the caption, the copy made for a site, the accounts, how far a post is, and a post everywhere with its files and rows), the player's rules (keys, speeds, the remembered loudness, the sound menu, the seek bar's places), pictures (a saved picture's name, the picture viewer's keys, a picture on Windows's clipboard; `docs/apis/windows-clipboard.md`), sharing's rules (the part to share, the plan for a copy of a size, the copy's name in the Shared folder, a file on the clipboard, and what a drag into another app hands over; `docs/apis/clipboard.md`, `docs/apis/drag-out.md`), the temporary link's rules (`share/link.rs`, `docs/apis/streamable.md`), and the library (the scan of the recordings folder, its SQLite index, the listing a page shows, the thumbnail cache, the folder watch, the hover preview's rule, and what is done to items: keep, rename, the Recycle Bin and deleting for good; `docs/apis/sqlite.md`, `docs/apis/folder-watching.md`, `docs/apis/recycle-bin.md`), and cloud folders (finding OneDrive, Dropbox and Google Drive, online-only files and freeing local copies; `docs/apis/cloud-folders.md`). Start at `crates/core/src/lib.rs`.
- `crates/site-window/` is `recorder-site-window`: the web page in a site window, its lockdown, and how a driver on another thread reaches it. No GPUI. Start at `crates/site-window/src/lib.rs` and `docs/apis/webview2.md`.
- `src-tauri/` is the desktop shell: the engine thread, commands and events. Start at `src-tauri/src/lib.rs`.
- `src/` is the Svelte UI. `src/lib/components/` has one component per section of the window, and `src/lib/components/ui/` is shadcn-svelte's generated code.
- `scripts/` holds the multi-step pnpm scripts, in TypeScript.
- `docs/apis/` records what the project relies on from outside systems.
- `docs/adr/` records decisions that are hard to reverse, one per file.

## Releasing

Until the switch-over there are two apps, released separately from the same repository. They share the version in the root `Cargo.toml` and differ in everything else:

|                  | Tauri app (today's)                      | New app (`crates/app`)                              |
| ---------------- | ---------------------------------------- | --------------------------------------------------- |
| Command          | `pnpm release`                           | `pnpm app:release`                                  |
| Tag              | `vX.Y.Z`                                 | `app-vX.Y.Z`                                        |
| Workflow         | `.github/workflows/release.yml`          | `.github/workflows/release-app.yml`                 |
| Installer        | NSIS, `*-setup.exe`                      | Velopack, `*-Setup.exe`                             |
| GitHub Release   | a full release, the latest               | a pre-release, never the latest                     |
| Installed copies | read `latest.json` of the latest release | read `releases.win.json` of the recent pre-releases |

The Tauri app's updater only ever reads the repository's latest release, and GitHub never makes a pre-release the latest. That is what keeps each app's copies on their own releases, so **a release of the new app must stay a pre-release**. The sections below are the Tauri app's; the new app's follow under "Releasing the new app".

Pushing a tag `vX.Y.Z` runs `.github/workflows/release.yml`: it checks the tag against the app version, builds the NSIS installer, signs the update, and publishes a GitHub Release with the installer, its `.sig` and `latest.json`. Installed copies read `latest.json` from the latest release (`plugins.updater` in `src-tauri/tauri.conf.json`).

The app version lives only in `version` under `[workspace.package]` in the root `Cargo.toml`. Tauri reads it from there; `scripts/release-tag.ts` fails the release if `tauri.conf.json` or `package.json` sets one.

A local `pnpm tauri build` needs `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` set, because the bundle signs its update.

### Cutting a release

An agent cuts a release when the owner asks for one.

1. On a branch, bump `version` in the root `Cargo.toml`, run `cargo check` to refresh `Cargo.lock`, and merge the PR with `pnpm merge <pr>`. Skip this for a version that has never been tagged.
2. Run `pnpm release`. It tags the tip of `origin/main` as `v<version>`, pushes the tag, watches `.github/workflows/release.yml`, and fails unless the release has the installer, its `.sig` and `latest.json`.

The script refuses a version that is already tagged. The workflow refuses a tag that differs from the version, a commit that is not on `main`, and the placeholder updater key.

If the build fails before anything is published, fix it in a PR, then move the tag with `git push origin :refs/tags/v<version> && git tag -d v<version>` and run `pnpm release` again. Once a release is published, never move its tag: fix forward as below.

### Undoing a bad release

Fix forward: merge the fix, bump the patch version, and tag it. The updater only moves to a newer version, so the new tag is what replaces the bad one on installed copies. A published tag stays where it is: copies may already have installed it.

To stop a bad release spreading before the fix is ready, mark it a pre-release. `latest.json` then comes from the previous release, which is older than the bad one, so nothing installs it:

```sh
gh release edit v0.2.0 --prerelease
```

### One-time setup

Already done; kept for a new repo or a lost key. The steps run in this order, because branch protection needs the repo public on a free plan.

1. Scan the full history for secrets: `gitleaks git . --no-banner --redact`. It must report no leaks.
2. Make the repo public: `gh repo edit azezsan/valet --visibility public --accept-visibility-change-consequences`.
3. Protect `main`, requiring the CI job `check` on an up-to-date branch:
   ```sh
   gh api -X PUT repos/azezsan/valet/branches/main/protection --input - <<'EOF'
   {"required_status_checks": {"strict": true, "contexts": ["check"]},
    "enforce_admins": false, "required_pull_request_reviews": null, "restrictions": null}
   EOF
   ```
4. Generate the update-signing key outside the repo, store the private key and its password in the macOS Keychain and in GitHub Actions secrets, put the public key in `plugins.updater.pubkey`, then delete the files. Losing the private key means installed copies can never update again; the Keychain copy is the backup.
   ```sh
   dir=$(mktemp -d) && pass=$(openssl rand -base64 32)
   pnpm tauri signer generate --ci -p "$pass" -w "$dir/updater.key"
   security add-generic-password -U -a azezsan -s shadowplay-recorder-updater-private-key -w "$(cat "$dir/updater.key")"
   security add-generic-password -U -a azezsan -s shadowplay-recorder-updater-key-password -w "$pass"
   gh secret set TAURI_SIGNING_PRIVATE_KEY --repo azezsan/valet < "$dir/updater.key"
   printf %s "$pass" | gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD --repo azezsan/valet
   cat "$dir/updater.key.pub"   # goes into plugins.updater.pubkey, via a PR
   rm -rf "$dir"; unset pass
   ```
   This was done on 2026-11-18. To read the key and password back: `security find-generic-password -a azezsan -s shadowplay-recorder-updater-private-key -w` and `... -s shadowplay-recorder-updater-key-password -w`.

### Releasing the new app

Pushing a tag `app-vX.Y.Z` runs `.github/workflows/release-app.yml`: it checks the tag against the app version, builds `valet.exe`, stages it with FFmpeg's libraries, `LICENSE` and `THIRD-PARTY-NOTICES.md`, packs that with Velopack into a per-user Setup and update packages (`scripts/app-package.ts`), and publishes them as a pre-release. What Velopack does and what the project relies on is in `docs/apis/velopack.md`.

To cut one, when the owner asks:

1. Bump the version as for the Tauri app, unless `app-v<version>` has never been tagged. One bump can serve both apps: each refuses only its own tag.
2. Run `pnpm app:release`. It tags the tip of `origin/main` as `app-v<version>`, pushes the tag, watches the workflow, and fails unless the release has the Setup, the update package for that version and `releases.win.json`, is a pre-release, is not the repository's latest release, and carries no `latest.json`.

If that last check fails, the Tauri app's copies may be offered the release. Run `gh release edit app-v<version> --prerelease` at once, then find out why.

If the build fails before anything is published, fix it in a PR, move the tag as for the Tauri app (`app-v<version>` in place of `v<version>`) and run `pnpm app:release` again.

To undo a bad release, fix forward with a higher version: installed copies only move up. To stop it spreading meanwhile, delete the release's assets (`gh release delete-asset app-v<version> <name>`); copies that have not updated no longer find it. Do not mark it a full release, and do not move a published tag.

The pack id in `scripts/app-package.ts` names the installed app to Windows and must never change after the first release.

There is nothing to set up once and no secret: the packages are not signed, and an update is checked against the checksums in the release feed.

## Git flow

When a task's changes are done, call the Skill tool with `land` and follow it: branch, check, PR, merge, and the follow-through after the merge. Here the check is `pnpm check` and the merge is `pnpm merge <pr>`. If the Skill tool has no `land`: open a PR from the task's own branch, then stop and merge only when the user says so.

## Agent skills

### Issue tracker

Issues and specs live in GitHub Issues on `azezsan/valet`. See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: one `GLOSSARY.md` at the repo root and ADRs in `docs/adr/`. See `docs/agents/domain.md`.
