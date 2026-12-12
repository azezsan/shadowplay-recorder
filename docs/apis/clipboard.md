# A file on the clipboard

Recorded 2026-12-11. The share panel's Copy puts the shared copy on the clipboard as a file, so it can be pasted into Discord or a folder. GPUI's clipboard cannot do this (`docs/apis/gpui.md`), so the core does it in `platform::copy_file_to_clipboard`.

## What the project relies on

- **`CF_HDROP`** is the format Explorer uses for copied files. Its data is a `DROPFILES` header (20 bytes, `pFiles` = 20, `fWide` = 1) followed by each path in UTF-16 ending in a zero, and one more zero after the last.
- **The data is a movable global block** (`GlobalAlloc(GMEM_MOVEABLE)`). After `SetClipboardData` succeeds the clipboard owns it and the app must not free it; if it fails the app frees it.
- **`OpenClipboard` fails while another program has the clipboard open.** Clipboard managers do this for a moment after every change. The core tries ten times, 20 ms apart.
- **`EmptyClipboard`** must be called before setting data, and makes the caller the owner.
- **"Preferred DropEffect"** is a registered format holding one `DWORD`. `DROPEFFECT_COPY` (1) tells Explorer a paste copies the file and does not move it.
- **The clipboard took it** when `IsClipboardFormatAvailable(CF_HDROP)` is true after the clipboard is closed. "Copied" is shown only then.
- **On macOS**, for development only, `osascript` sets the clipboard to the file.

## Not checked on a real PC

All of the above was written on macOS against Microsoft's documentation and is only cross-linted for Windows. That Discord and Explorer accept the paste is for the owner to verify.
