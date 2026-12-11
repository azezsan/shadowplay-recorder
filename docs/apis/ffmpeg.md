# FFmpeg and sound output

What the media area (`crates/media`) relies on to read, decode and play video files. Checked against crates.io, FFmpeg's and BtbN's releases and each crate's source on 2026-12-10.

## Versions

| Part          | Version                                         | Licence          | From                     |
| ------------- | ----------------------------------------------- | ---------------- | ------------------------ |
| FFmpeg        | 9.1                                             | GPL-3.0-or-later | see "Which FFmpeg" below |
| `ffmpeg-next` | `=9.1.0` (with `ffmpeg-sys-next` 9.1.1)         | WTFPL            | `zmwangx/rust-ffmpeg`    |
| `cpal`        | `0.18`                                          | Apache-2.0       | `RustAudio/cpal`         |
| `sysinfo`     | `0.40` (the app's readout, not the media crate) | MIT              | `GuillaumeGomez/sysinfo` |

`ffmpeg-next` numbers its releases after FFmpeg's: 9.1 is written for FFmpeg 9.1. It generates its bindings from FFmpeg's headers when it is built, so building needs `libclang`. macOS has it with the Xcode command line tools, and GitHub's Windows runners have it with LLVM (`LIBCLANG_PATH` in `.github/workflows/ci.yml`).

Only four of FFmpeg's libraries are linked, through `ffmpeg-next`'s features: `avformat`, `avcodec`, `swscale`, `swresample`, and `avutil`, which they all need. `avdevice` and `avfilter` are left out.

## Which FFmpeg

The pin is in `scripts/ffmpeg.ts`: the release line (`FFMPEG_VERSION`) and, for Windows, one file and its SHA-256 (`WINDOWS_BUILD`).

- **Windows** uses BtbN's shared GPL build for 64-bit Windows (`BtbN/FFmpeg-Builds`), which has the headers, the import libraries, the DLLs and `ffmpeg.exe`. The pinned file is the last build of November 2026. BtbN keeps the last build of each month for two years and deletes daily builds after two weeks, so a pin must name a month's last build.
- **macOS** uses Homebrew's `ffmpeg`. Homebrew verifies its own downloads and has no way to hold a version, so the script checks that the installed one is from the pinned release line and stops if it is not.

Both are GPL builds: they include x264 and x265. The app is GPL-3.0-or-later (`docs/adr/0002-gpl-licence.md`), so that is allowed. The app ships FFmpeg's DLLs unchanged; the installer must ship BtbN's `LICENSE.txt` with them, and `THIRD-PARTY-NOTICES.md` names the source.

## Setting it up

One command on either system:

```sh
pnpm ffmpeg
```

It makes `.ffmpeg` in the repo root a link to an FFmpeg folder with `include/`, `lib/` and `bin/`. `.cargo/config.toml` sets `FFMPEG_DIR` to that link for every cargo command, which is where `ffmpeg-sys-next` looks for headers and libraries, and where the tests look for the `ffmpeg` program.

- On Windows it downloads the pinned zip into `%LOCALAPPDATA%\shadowplay-recorder\ffmpeg`, checks the SHA-256, unpacks it and links to it. The download is shared by every checkout and is skipped when already there. CI caches that folder.
- On macOS it runs `brew install ffmpeg` if FFmpeg is missing, and links to Homebrew's folder. If Homebrew's FFmpeg is older than the pin, run `brew upgrade ffmpeg`.

`pnpm check` and `pnpm app:dev` run the script themselves, so on Windows nothing needs doing by hand, and CI needs no extra step.

**Finding the DLLs on Windows.** A Windows program loads FFmpeg's DLLs from its own folder or from the path. `pnpm check` and `pnpm app:dev` put `.ffmpeg\bin` on the path for what they run. A bare `cargo test` or `cargo run` on Windows needs the same: run it as `node scripts/ffmpeg.ts run cargo test -p recorder-media`. CI's `app` job copies the five DLLs next to `recorder-app.exe` in its artifact, and the installer must do the same. macOS needs none of this: Homebrew's libraries are found by their full path.

**To raise the version:** pick the newest release line that `ffmpeg-next` has a release for and that Homebrew ships. Change `FFMPEG_VERSION`, point `WINDOWS_BUILD` at the last build of a month for that line (`gh api repos/BtbN/FFmpeg-Builds/releases --jq '.[].tag_name'`, then the asset named `ffmpeg-n<line>-…-win64-gpl-shared-<line>.zip` and its `digest`), raise `ffmpeg-next` in `crates/media/Cargo.toml`, and run `pnpm check`. Update the table above and `THIRD-PARTY-NOTICES.md`.

## What the project relies on

- **Facts without decoding.** Opening a file and reading its streams gives the length (`AVFormatContext.duration`), the picture's size, frame rate (`avg_frame_rate`, else `r_frame_rate`) and codec, and each sound track's codec, channels and sample rate. A picture is HDR when its transfer curve is PQ (`smpte2084`) or HLG (`arib-std-b67`).
- **Decoding on the graphics card** uses FFmpeg's hardware device API, which is the same on every system: a device is created with `av_hwdevice_ctx_create` and given to the decoder before it is opened, and the decoder then returns pictures that live on the graphics card. The media crate tries Direct3D 11 (`d3d11va`), then VideoToolbox. A device type the build lacks simply fails to open, so there is no Windows-only code. `ffmpeg-next` has no safe wrapper for any of this; the calls are raw (`crates/media/src/decoder.rs`).
- **Falling back to the processor.** With a device attached, FFmpeg's H.264 and HEVC decoders fall back by themselves when the card cannot decode a file. Its own AV1 decoder does not: it only works with a card that knows AV1, and fails otherwise. FFmpeg therefore prefers `libdav1d` for AV1, which never uses the card. The media crate asks for the `av1` decoder by name when it wants the card, and when the first picture fails it reopens with the default decoder and no device.
- **Pictures in memory.** A picture on the graphics card is copied to ordinary memory with `av_hwframe_transfer_data` (as NV12, or P010 for ten-bit video), then `sws_scale` converts it to BGRA at the size the window gets. GPUI can only draw pictures from memory (`docs/apis/gpui.md`), so this copy cannot be avoided today.
- **HDR is kept for the renderer when asked** (`DecodeOptions::keep_hdr`). A picture whose transfer curve is PQ or HLG is then converted by `sws_scale` to `x2bgr10le`: red, green and blue at ten bits each in one 32-bit number, still in the HDR signal. The scaler is told the picture's own colour weights with `sws_setColorspaceDetails` (BT.2020's, from `sws_getCoefficients`); left alone it uses BT.601's. The renderer brings the brightness down (`crates/render/src/shader.wgsl`). Without `keep_hdr`, as for a thumbnail made with no renderer, the picture still comes out as eight-bit BGRA that looks washed out.
- **Normal pictures still use the scaler's default weights (BT.601)** whatever the video says, as they did before the renderer. A 1080p recording is BT.709, so its colours are a little off. Putting that right changes how every video looks and belongs in a ticket of its own.
- **Sound** is converted with `swr_convert` to 32-bit floats, interleaved, at the output device's own rate and channel count.
- **Seeking** uses `av_seek_frame` with `AVSEEK_FLAG_BACKWARD`, which lands on the key frame at or before the time asked for. The decoders are flushed and everything before the time asked for is decoded and thrown away, so a seek is exact to the picture.
- **A copy for sharing** (`crates/media/src/copy.rs`) is written as MP4 with `movflags=+faststart`, which moves the index to the front once the file is whole. A part cut out as it is copies packets from the key frame at or before its start, so it can begin a little early. A re-encoded copy opens the first H.264 encoder that works of `h264_nvenc`, `h264_amf`, `h264_mf` and `libx264`, in that order: one the build lacks or the PC cannot run fails at `avcodec_open2` and the next is tried. Each is given a bitrate, a maximum of the same and a key frame every two seconds; `libx264` also gets `preset=veryfast`. Sound is FFmpeg's own `aac` encoder at 48 kHz stereo, or the source's AAC packets copied. How closely the three hardware encoders hold the bitrate is not known from macOS, which is why a copy is measured after it is made and made once more, stricter, if it came out too big.
- **A recording is read while it is written** (`crates/media/src/growing.rs`, look back). FFmpeg's MP4 reader follows a file in pieces (`moof` then `mdat`) from front to back only, treats the end it finds as final, and cannot seek in such a file without the index that is written at the stop. So the media crate keeps its own list of whole pieces, read from the boxes (`mvhd`/`mdhd` for the time scales, `tfdt` and `trun` for each piece's times), and hands FFmpeg a reader of its own in place of the file: `StreamIo::from_read_seek` and `format::input_from_stream` (`ffmpeg-next`'s wrapper over `avio_alloc_context`). The reader shows the start of the file, one `free` box standing for the pieces passed over, then the pieces from a chosen one to the last whole one, each byte at its place in the file. A seek, and the arrival of new pieces, open a new input at a piece; the decoders are kept across that and are not sent the end, so the last few pictures of a piece stay inside a frame-threaded decoder until more is written. Relied on: a `free` box with a 64-bit size is skipped by the reader, and a piece's offsets (`default-base-is-moof` or absolute) hold because no byte moves. Tested against FFmpeg's own pieces only; OBS's hybrid MP4 is first read this way in the owner's check (#90).
- **Test videos in pieces** are made with `-movflags +frag_keyframe+empty_moov+default_base_moof` and a key frame every second (`TestVideo::in_pieces`). Their first picture is not at zero, so a piece ends about 0.02 s after the whole second.
- **Test videos** are made with the `ffmpeg` program from the same folder: `lavfi` sources (`color`, `smptehdbars`, `sine`), and the encoders `libx264`, `libx265`, `libsvtav1` and `aac`. Both builds have all four.

## Sound output

`cpal` opens the default output device in the device's own format and calls back for samples on its own thread. The media crate relies on:

- 32-bit float samples, which is what Windows's shared mode and macOS give. Any other format is refused and the video plays without sound.
- The callback's timestamp: the difference between `playback` and `callback` is how long handed-over samples take to be heard. The player takes that off its clock.
- Nothing follows a change of the default device while a video plays. That is left for the player's own ticket.
