# Dragging a file out of the window

Recorded 2026-12-11. A card of the library, and the handle in the share panel's Copy tile, can be dragged into Discord, Explorer or any other app, which gets the file. GPUI cannot do this on Windows: in the version the app uses, starting a drag of files out of the window does nothing (`docs/apis/gpui.md`). So the core does it in `platform::drag_file_out`, and the app calls it behind `share::drag::SystemDrag`.

## What the project relies on

- **`SHDoDragDrop`** runs a whole drag: it takes the mouse, shows the picture under the pointer, talks to the window under it, and returns when the button is let go or Esc is pressed. With no drop source given, the shell supplies its own (Windows Vista and later).
- **What is dragged is the shell's own description of the file.** `SHCreateItemFromParsingName` makes a shell item from the path, and `IShellItem::BindToHandler` with `BHID_DataObject` gives its data object: the same one Explorer drags, with `CF_HDROP` and the shell's other formats in it. Nothing is built by hand.
- **Only a copy is offered** (`DROPEFFECT_COPY`). An app that would move the file cannot, so the library keeps the video.
- **The answer is the effect that comes back.** `DROPEFFECT_NONE` means nobody took the file: the drag was given up, or dropped where nothing takes files.
- **OLE must be started on the thread** (`OleInitialize`), and it is counted. GPUI has started it on the window's thread already, for files dropped into the window. The core starts it once more and gives it back, so the call does not depend on that.
- **The call must come from the thread that owns the window, while the mouse button is down.** It reads that thread's mouse. With no button down it returns at once with nothing dropped.
- **It does not return until the drag is over, and it handles window messages meanwhile.** The app therefore calls it from a task of its own, outside any update of the app (`hand_over` in `crates/app/src/share/drag.rs`), so that GPUI can draw and answer while the drag runs.
- **The release of the button goes to the drag, not to the window.** GPUI never sees it. The app takes the next move of the mouse with no button down as the end of the press (`share::drag::Press`).
- **A file must exist before it is dragged.** Windows has a way to promise a file and write it at the drop, which not every app takes and which would hold the drop up for as long as an encode lasts. The app does not use it: a copy that has to be made is made first, and the next drag hands it over.

## When GPUI can

A pull request for outgoing file drags was opened against GPUI on 2026-12-10. Once a Kit release carries it, `SystemDrag`'s default can call GPUI in place of the core, and `platform::drag_file_out` can go.

## Off Windows

There is no drag: `drag_file_out` answers "unsupported", and the window says so. Tests give `SystemDrag` a stand-in that remembers the files it was handed.

## Not checked on a real PC

All of the above was written on macOS against Microsoft's documentation and is only cross-linted for Windows. For the owner to verify:

- That the drag starts at all from a GPUI window, and that GPUI stays alive while it runs: the window keeps drawing, and nothing panics when a message arrives in the middle of it.
- That Discord, Explorer and a browser take the drop, and that the file in the library is still there afterwards.
- That the window is not left thinking the button is down: after a drag, a click on a card plays it and hover works.
- The picture under the pointer during the drag (the shell's own; none was asked for).
- A path longer than 260 characters, and a file on a network drive.
