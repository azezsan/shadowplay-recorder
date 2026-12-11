# Windows's clipboard

What the picture viewer's Copy relies on to put a picture and its file on the clipboard together (`copy_picture` in `crates/core/src/platform/windows_clipboard.rs`, the bytes in `crates/core/src/pictures.rs`). Read from Microsoft's documentation of `OpenClipboard`, `SetClipboardData`, the standard clipboard formats, `BITMAPINFOHEADER` and `DROPFILES` on 2026-12-11.

## Version

| Crate     | Version | Features added                                     |
| --------- | ------- | -------------------------------------------------- |
| `windows` | `0.62`  | `Win32_System_DataExchange`, `Win32_System_Memory` |

## Why the app does this itself

GPUI 0.3's Windows clipboard writes text and pictures and skips a list of files (`ClipboardEntry::ExternalPaths` is a no-op in its `write_to_clipboard`). A copy that can be pasted both into a chat as a picture and into a folder as a file needs both on the clipboard at once, so on Windows the app writes the whole clipboard itself and does not call GPUI's. Off Windows `platform::copy_picture` answers `Unsupported` and the viewer hands GPUI a picture and a path.

## What the project relies on

- **One open clipboard holds several formats.** `OpenClipboard(NULL)`, `EmptyClipboard`, one `SetClipboardData` per format, `CloseClipboard`. A program pasting picks the format it knows.
- **`OpenClipboard` fails while another program has the clipboard open.** The app tries ten times, 20 ms apart, then says the copy failed.
- **`SetClipboardData` takes memory from `GlobalAlloc(GMEM_MOVEABLE)`** and owns it once it succeeds. The app frees it only when the call fails.
- **`CF_HDROP` (15)** is a `DROPFILES` header (20 bytes: the offset of the names, a drop point, a flag, and `fWide` set to 1) followed by each path in UTF-16 ending in a zero, and one more zero after the last. Explorer pastes it as a copy of the file.
- **`CF_DIB` (8)** is a `BITMAPINFOHEADER` (40 bytes) followed by the pixels. With 32 bits a pixel and `BI_RGB` the bytes are blue, green, red and one unused, and a positive height means the rows run from the bottom one up. Windows makes `CF_BITMAP` and `CF_DIBV5` from it for programs that ask for those.
- **`PNG`** is not a standard format: it is the name browsers, chat apps and image editors register (`RegisterClipboardFormatW("PNG")`) for a PNG file's bytes. The app adds it after the other two, and its failure does not fail the copy.

## Not verified

Nothing here has run on Windows: it type-checks and lints for the Windows target on macOS, and the two byte layouts are tested there. The owner's check (#48) must show:

1. Copy in the picture viewer, then paste into Paint: the picture, the right way up, with its colours.
2. Paste into a folder in Explorer: a copy of the file.
3. Paste into Discord or a browser: the picture (through `PNG` or `CF_DIB`).
4. Copy while a clipboard manager is running: still copied, or "Couldn't copy the picture" rather than a hang.
5. A picture at a path with non-ASCII letters pastes as a file.

`OpenClipboard(NULL)` leaves the clipboard without an owner window. Microsoft's page for `SetClipboardData` says the call fails in that case after `EmptyClipboard`; GPUI's own Windows clipboard does exactly this (`ClipboardGuard::open` in its `clipboard.rs`) and Zed copies text with it, so it is taken to work. If check 1 fails with "Couldn't copy", that is the first thing to look at: pass a window to `OpenClipboard`.
