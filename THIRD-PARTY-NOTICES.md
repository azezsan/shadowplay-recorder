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

## zip

- **What**: writes the zip that "Save a report" saves.
- **Source**: <https://github.com/zip-rs/zip2> at 9.7, with `flate2` and `zlib-rs` for its compression.
- **Licence**: MIT (zip); MIT or Apache License 2.0 (flate2); Zlib (zlib-rs).

## jiff

- **What**: the local time of day shown in the new app's activity list, and the local dates behind the library's day headings.
- **Source**: <https://github.com/BurntSushi/jiff> at 1.1.
- **Licence**: MIT or Unlicense.

## SQLite and rusqlite

- **What**: the library's index, compiled into the app.
- **Source**: SQLite from <https://sqlite.org>, as bundled by `libsqlite3-sys` 0.41; rusqlite from <https://github.com/rusqlite/rusqlite> at 0.44.
- **Licence**: public domain (SQLite); MIT (rusqlite and libsqlite3-sys).

## notify

- **What**: tells the library that the recordings folder changed.
- **Source**: <https://github.com/notify-rs/notify> at 9.0.
- **Licence**: CC0 1.0.

## image

- **What**: reads screenshots and writes the library's thumbnails, and decodes the tray icon.
- **Source**: <https://github.com/image-rs/image> at 0.25, with its JPEG, PNG, WebP and BMP readers.
- **Licence**: MIT or Apache License 2.0.

## tray-icon

- **What**: the new app's tray icon and its menu.
- **Source**: <https://github.com/tauri-apps/tray-icon> at 0.25.
- **Licence**: MIT or Apache License 2.0.

## FFmpeg

- **What**: the libraries that read and decode video files, shipped beside the app as DLLs, unchanged.
- **Source**: <https://ffmpeg.org> at 9.1, as built by <https://github.com/BtbN/FFmpeg-Builds> (the shared GPL build for 64-bit Windows; the exact file and its checksum are in `scripts/ffmpeg.ts`). The build includes x264 and x265 among other libraries; its own `LICENSE.txt` lists them and ships with the DLLs, as `LICENSE-FFmpeg.txt`.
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

## OBS Studio

- **What**: the engine that captures, encodes and writes recordings (libobs), with its capture, sound, sound filter and encoder modules, and the FFmpeg and x264 builds it comes with. Its sound filter module has RNNoise and SpeexDSP built in (both BSD 3-Clause), which remove background noise from the microphone. It ships inside the app as the OBS runtime: the files of the official Windows build, unmodified.
- **Source**: <https://github.com/obsproject/obs-studio> at 32.1.0. The build is `OBS-Studio-32.1.0-Windows-x64.zip` from that release; `crates/recorder/src/obs_runtime.rs` holds its checksum and says which files ship.
- **Licence**: GNU General Public License, version 2 or later. Its text ships with the runtime at `data/obs-studio/license/gplv2.txt`.

## libobs-rs

- **What**: the Rust bindings to OBS's engine: the `libobs`, `libobs-wrapper`, `libobs-simple` and `libobs-simple-macro` crates.
- **Source**: <https://github.com/libobs-rs/libobs-rs>, at the versions in `docs/apis/libobs.md`.
- **Licence**: GNU General Public License, version 3.

## Velopack

- **What**: the new app's Setup and the updater installed beside it (`Update.exe`), and the library the app checks for updates with.
- **Source**: <https://github.com/velopack/velopack> at 1.2.161.
- **Licence**: MIT.

## wry and webview2-com

- **What**: the web page in a site window, and the binding to Microsoft's WebView2 it is driven through.
- **Source**: <https://github.com/tauri-apps/wry> at 0.57.2; <https://github.com/wravery/webview2-rs> at 0.39.
- **Licence**: wry is MIT or Apache License 2.0; webview2-com is MIT.

## png

- **What**: writes a screenshot's PNG in the recorder process.
- **Source**: <https://github.com/image-rs/image-png> at 0.18.
- **Licence**: MIT or Apache License 2.0.

## wgpu

- **What**: draws every frame the new app shows from a video on the graphics card.
- **Source**: <https://github.com/gfx-rs/wgpu> at 31.0, with `naga` for its shaders.
- **Licence**: MIT or Apache License 2.0.

## qrcode

- **What**: makes the QR code a phone scans in Send to phone.
- **Source**: <https://github.com/kennytm/qrcode-rust> at 0.15, without its picture features.
- **Licence**: MIT or Apache License 2.0.

## getrandom

- **What**: the system's random bytes for the one-time address of Send to phone.
- **Source**: <https://github.com/rust-random/getrandom> at 0.4.
- **Licence**: MIT or Apache License 2.0.

## aes-gcm

- **What**: the cipher instant replay's ring file is encrypted with, AES-256-GCM.
- **Source**: <https://github.com/RustCrypto/AEADs> at 0.10, with RustCrypto's `aes`, `ghash`, `polyval`, `ctr`, `cipher`, `aead`, `universal-hash`, `crypto-common`, `inout`, `subtle` and `zeroize` for its parts.
- **Licence**: MIT or Apache License 2.0; BSD 3-Clause (`subtle`).

## cosmic-text

- **What**: lays out the words of a text over the video and fills in its letters.
- **Source**: <https://github.com/pop-os/cosmic-text> at 0.19, with `swash` and `zeno` (letters), `harfrust` (shaping), `skrifa` and `read-fonts` (font files) and `fontdb`.
- **Licence**: MIT or Apache License 2.0 (cosmic-text, swash, zeno, skrifa, read-fonts); MIT (harfrust, fontdb).

## Fonts

The fonts a text over the video can be set in. Each is compiled into the app unchanged, from <https://github.com/google/fonts>, and is licensed under the SIL Open Font License, Version 1.1 (<https://openfontlicense.org>). The full licence of each, with its copyright notice, is the `-OFL.txt` file beside the font in `crates/render/fonts`.

- **Poppins** (Bold): Copyright 2020 The Poppins Project Authors (<https://github.com/itfoundry/Poppins>).
- **Anton** (Regular): Copyright 2020 The Anton Project Authors (<https://github.com/googlefonts/AntonFont.git>).
- **Bebas Neue** (Regular): Copyright © 2010 by Dharma Type.
- **DM Serif Display** (Regular): Copyright 2014-2018 Adobe (<http://www.adobe.com/>), with Reserved Font Name 'Source'. All Rights Reserved. Source is a trademark of Adobe in the United States and/or other countries. Copyright 2019 Google LLC.
- **Pacifico** (Regular): Copyright 2018 The Pacifico Project Authors (<https://github.com/googlefonts/Pacifico>).
- **Space Mono** (Bold): Copyright 2016 The Space Mono Project Authors (<https://github.com/googlefonts/spacemono>).
