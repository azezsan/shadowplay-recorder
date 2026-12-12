# Windows: hearing a hotkey while a game is in front

What `recorder-core` relies on from Windows to hear the hotkeys. The calls are in `crates/core/src/platform/windows.rs` (`key_is_down`, `register_hotkey`, `unregister_hotkey`, `pressed_hotkeys`); the rules that use them are in `crates/core/src/hotkeys.rs`. The hotkeys thread of the app (`crates/app/src/hotkeys.rs`) makes every call. Controller buttons are heard on the same thread; see `windows-controllers.md`.

The Win32 calls are documented by Microsoft. **None of this has run on Windows**: it type-checks and lints for the Windows target on macOS. The owner's check of the recorder (#90) is its first real run.

## Two ways to hear a key, and why both

- **Watching the keys: `GetAsyncKeyState(virtual key)`**, 40 times a second. The top bit of the result says the key or mouse button is down, whichever program has the keyboard. It works when a full-screen game reads the keyboard in a way that keeps hotkeys from other programs. It does **not** work while a program run as administrator is in front: Windows hides the keys from a program that is not (User Interface Privilege Isolation), and the call says "up".
- **A registered hotkey: `RegisterHotKey(no window, id, held keys, virtual key)`**. Windows itself watches for the combination and posts `WM_HOTKEY` to the registering thread, whoever is in front, a game run as administrator included. `MOD_NOREPEAT` makes a key held down count once.

A press usually arrives both ways. The core counts the same action heard again within 250 ms once.

## What is relied on

- **A registered hotkey belongs to the thread that registered it.** With no window, `WM_HOTKEY` goes to that thread's message queue; `PeekMessageW` with a window of `-1` reads only such thread messages, `WM_HOTKEY` to `WM_HOTKEY`, and never blocks. So one thread registers, unregisters and reads. The message's first parameter is the id given when registering.
- **Windows takes a registered key away from every other program.** That is why a key without Ctrl, Alt or Win is never registered (it is heard by watching only), and why every key is unregistered while a hotkey box on the Hotkeys page has focus: otherwise the box would never see a key that is already a hotkey.
- **`RegisterHotKey` fails when another program holds the combination.** The activity then says so; the key is still heard by watching, except over a game run as administrator.
- **It cannot register a mouse button.** The middle and side buttons are heard by watching only, so they do not work over a game run as administrator.
- **Virtual-key codes** are Microsoft's table: letters and digits are their ASCII codes, F1 is `0x70`, the middle button `0x04`, the side buttons `0x05` (back) and `0x06` (forward). The table is in `hotkeys.rs` (`Code::virtual_key`), tested against the published values.
- **What is held is read as `VK_CONTROL`, `VK_MENU`, `VK_SHIFT`, `VK_LWIN` and `VK_RWIN`**, either side of the keyboard. A hotkey is heard only when exactly its held keys are down, so Alt+F7 is not heard inside Alt+Shift+F7.
- **`GetLocalTime`** gives the PC's own date and time of day, which names a recording started by hand.

## What the owner's check (#90) must show

1. Over a full-screen game, Alt+F7 starts a recording and Alt+F7 again stops it; the activity says "starting a recording, by hand" once per press, not twice.
2. The same over a game run as administrator (start the game's exe with "Run as administrator"), with the app itself not run as administrator.
3. A key set to a side mouse button works over a normal game. Over a game run as administrator it is not expected to.
4. On the Hotkeys page, clicking the box of "Start or stop recording" and pressing Alt+F8 (another action's key) shows "Already used for…" and saves no clip: the hotkeys are off while the box has focus.
5. Holding the record key for two seconds starts one recording and does not stop it.
6. With another program holding Alt+F8 (OBS, for one), the activity says Windows would not give the app the key, and the key still works over a normal game.

## Not known yet

- Whether a game that uses raw input or an anti-cheat driver hides key state from `GetAsyncKeyState`. The registered hotkey is the fallback for those.
- Whether GPUI on Windows reports every key the Hotkeys page can name (the number pad, Pause, Print Screen) to the box. A key it does not report cannot be set in the window; it can still be written into the settings file.
