# Folder watching

What the library relies on to hear that the recordings folder changed (`crates/core/src/library/watch.rs`). Checked against crates.io on 2026-12-10.

## Version

| Crate    | Version | Licence | From               |
| -------- | ------- | ------- | ------------------ |
| `notify` | `9`     | CC0-1.0 | `notify-rs/notify` |

It was already in `Cargo.lock` through GPUI.

## What the project relies on

- **`notify::recommended_watcher`** picks the system's own service: `ReadDirectoryChangesW` on Windows, FSEvents on macOS. `watch(folder, RecursiveMode::Recursive)` covers every folder under the recordings folder.
- **Events arrive on a thread of the watcher's own.** The handler only forwards them.
- **Dropping the watcher ends the watch.**
- **One change to a file is many events,** and a save is many changes. The project never reads what an event says beyond "not a read": it waits for 500 ms of quiet and rescans the folder (`library::QUIET`).
- **Watching fails for a folder that is not there** and may fail for a network folder. The library then refreshes only when its page is shown.

## Not verified

Anything on Windows, and cloud-synced folders (OneDrive, Dropbox), where the sync program also changes files. Tests run against FSEvents on macOS.
