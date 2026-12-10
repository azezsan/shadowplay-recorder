# Third-party notices

ShadowPlay Recorder is licensed under the GNU General Public License, version 3 or later (`LICENSE`). This file credits the work of others that it builds on. A ticket that adds a third-party part which ships with the app (a library, a runtime, a font, artwork) adds its notice here.

## Kairos

- **What**: an open-source instant-replay recorder for Windows games.
- **Source**: <https://github.com/BasilForge/Kairos>, read at the commit tagged 1.2.4.
- **Licence**: GNU General Public License, version 2 or later.

Kairos is the model for this app's library, editor, sharing and built-in recorder. Their behaviour follows Kairos's except where spec #21 says otherwise, and its source may be read and its logic ported into this app. Ported logic is distributed under GPL-3.0-or-later, as Kairos's "or later" permits.

Not taken from Kairos: its name, its logo, its artwork, its sounds and its translations.

## GPUI and GPUI Kit

- **What**: the framework the new app's window is drawn with, and its ready-made controls and icons.
- **Source**: GPUI from <https://github.com/zed-industries/zed>, as the `gpui-pre` crates at 0.3.16; GPUI Kit from <https://github.com/longbridge/gpui-kit> at 0.13.0.
- **Licence**: Apache License 2.0.

## tray-icon

- **What**: the new app's tray icon and its menu.
- **Source**: <https://github.com/tauri-apps/tray-icon> at 0.25.
- **Licence**: MIT or Apache License 2.0.

## FFmpeg

- **What**: the libraries that read and decode video files, shipped beside the app as DLLs, unchanged.
- **Source**: <https://ffmpeg.org> at 9.1, as built by <https://github.com/BtbN/FFmpeg-Builds> (the shared GPL build for 64-bit Windows; the exact file and its checksum are in `scripts/ffmpeg.ts`). The build includes x264 and x265 among other libraries; its own `LICENSE.txt` lists them and ships with the DLLs.
- **Licence**: GNU General Public License, version 3 or later.

## ffmpeg-next

- **What**: the Rust bindings to FFmpeg.
- **Source**: <https://github.com/zmwangx/rust-ffmpeg> at 9.1.0.
- **Licence**: WTFPL.

## cpal

- **What**: sound output.
- **Source**: <https://github.com/RustAudio/cpal> at 0.18.
- **Licence**: Apache License 2.0.

## sysinfo

- **What**: the processor and memory figures in the player's readout.
- **Source**: <https://github.com/GuillaumeGomez/sysinfo> at 0.40.
- **Licence**: MIT.
