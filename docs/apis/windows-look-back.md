# Windows: a window over a game

What `recorder-core` relies on from Windows for the look-back window. The calls are in `crates/core/src/platform/windows.rs` (`exclusive_full_screen`, `window_in_front`, `bring_to_front`, and `hide_window_from_capture`, which send to phone shares); the rules are in `crates/core/src/look_back.rs`, and the window is the app's (`crates/app/src/look_back/`, `docs/apis/gpui.md`).

The Win32 calls are documented by Microsoft. **None of this has run on Windows**: it type-checks and lints for the Windows target on macOS. The owner's check of the recorder (#90) is its first real run.

## Exclusive full screen

- **`SHQueryUserNotificationState`** answers `QUNS_RUNNING_D3D_FULL_SCREEN` while a Direct3D app holds the screen in exclusive full screen. That is the state in which no other window can show over the game, and the one the engine refuses to open the look-back window in.
- A borderless or windowed full-screen game answers `QUNS_BUSY` or `QUNS_ACCEPTS_NOTIFICATIONS`, and a topmost window shows over it.
- **Not known from macOS**: what a game answers that asks for exclusive full screen and is given "full-screen optimizations" by Windows 10 and 11, which present it like a borderless window. If such a game answers `QUNS_RUNNING_D3D_FULL_SCREEN` although a window could show over it, look back is refused where it would have worked. #90 checks this with a real game.
- Windows holds back its own notifications in this state, so a toast would not be seen either. The app says why in the activity and in the window's confirmation line.

## Kept out of captures

- **`SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE)`** leaves a window on the screen and out of everything that captures the screen: the recorder's screen capture, other recorders, screenshots. Windows 10 version 2004 and later; on an older Windows the call fails, the app warns in the activity, and the window can show in a recording made by screen capture.
- Game capture reads the game's own frames, which never hold another app's window.
- The site window does the same for itself (`crates/site-window/src/windows.rs`).

## Keyboard and mouse

- **`GetForegroundWindow`** names the window that has the keyboard before the look-back window opens: the game.
- GPUI activates the look-back window as it opens. Windows lets a process take the foreground when it received the last input event; a hotkey heard through `RegisterHotKey` counts, a press seen only by `GetAsyncKeyState` may not. **Not known from macOS** whether the window always gets the keyboard over a game; if it does not, it still shows, and a click on it gives it the keyboard.
- **Closing** hands the keyboard back with the steps `focus_process` uses: `AttachThreadInput` to the thread that has the foreground, `BringWindowToTop`, `SetForegroundWindow`, then detach. A minimized window is restored first (`ShowWindow(SW_RESTORE)`), since some games minimize when they lose the keyboard.
- Whether a game minimizes or pauses when the look-back window takes the keyboard is the game's own doing and differs per game.

## The recording's file

- The window reads the recording in progress with a plain read-only open, which on Windows shares reading, writing and deleting, so the recorder's writes and the rename at the stop are not held up by the reader.
- **Not known from macOS**: whether OBS opens the file it writes in a way that lets another process read it. If it does not, the open fails and the window waits with "Waiting for the recording's first second…" for as long as it is open. #90 checks this.
