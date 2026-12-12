# The window is drawn with GPUI

The rewrite (spec #21) needs a player, a seek bar of thumbnails and an editor timeline that show video frames smoothly, and an app that draws nothing while no window is open. We draw the window in Rust with GPUI, pinned to an exact version, and remove the Tauri shell, the Svelte window and the generated TypeScript bindings once the new window does everything they do. One language throughout means the engine and the window share types directly, with no webview boundary to cross for every frame.

## Considered options

- **Keep Tauri and Svelte.** Rejected: video frames and the editor would cross a webview boundary, and every command and event needs a generated binding.

## Consequences

- GPUI is before 1.0. The version is pinned exactly and raised deliberately.
- GPUI has no tray icon, global hotkeys, single-instance check, file-on-clipboard or file drag-out on Windows. Small crates or the core's platform module supply them.
- GPUI cannot show a graphics-card texture on Windows today, so frames reach the window as images copied from memory.
- Web pages are shown in the system webview in windows of their own, never inside the main window.
