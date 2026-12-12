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

Both are GPL builds: they include x264 and x265. The app is GPL-3.0-or-later (`docs/adr/0002-gpl-licence.md`), so that is allowed. The app ships FFmpeg's DLLs unchanged; the installer ships BtbN's `LICENSE.txt` with them as `LICENSE-FFmpeg.txt` (`scripts/app-package.ts`), and `THIRD-PARTY-NOTICES.md` names the source.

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

- **Facts without decoding.** Opening a file and reading its streams gives the length (`AVFormatContext.duration`), the picture's size, frame rate (`avg_frame_rate`, else `r_frame_rate`) and codec, and each sound track's codec, channels and sample rate. A picture is HDR when its transfer curve is PQ (`smpte2084`) or HLG (`arib-std-b67`). A sound track's title is its `title` tag, or in an MP4 its `name` tag: FFmpeg's MP4 writer stores a stream's `title` in the track's `name` user data, and its reader reports that under `name`, not `title` (seen with FFmpeg 9.1). OBS writes a track's name the same way, so the player's sound menu should show OBS's names; no OBS file has been read here yet.
- **Decoding on the graphics card** uses FFmpeg's hardware device API, which is the same on every system: a device is created with `av_hwdevice_ctx_create` and given to the decoder before it is opened, and the decoder then returns pictures that live on the graphics card. The media crate tries Direct3D 11 (`d3d11va`), then VideoToolbox. A device type the build lacks simply fails to open, so there is no Windows-only code. `ffmpeg-next` has no safe wrapper for any of this; the calls are raw (`crates/media/src/decoder.rs`).
- **Falling back to the processor.** With a device attached, FFmpeg's H.264 and HEVC decoders fall back by themselves when the card cannot decode a file. Its own AV1 decoder does not: it only works with a card that knows AV1, and fails otherwise. FFmpeg therefore prefers `libdav1d` for AV1, which never uses the card. The media crate asks for the `av1` decoder by name when it wants the card, and when the first picture fails it reopens with the default decoder and no device.
- **Pictures in memory.** A picture on the graphics card is copied to ordinary memory with `av_hwframe_transfer_data` (as NV12, or P010 for ten-bit video), then `sws_scale` converts it to BGRA at the size the window gets. GPUI can only draw pictures from memory (`docs/apis/gpui.md`), so this copy cannot be avoided today.
- **HDR is kept for the renderer when asked** (`DecodeOptions::keep_hdr`). A picture whose transfer curve is PQ or HLG is then converted by `sws_scale` to `x2bgr10le`: red, green and blue at ten bits each in one 32-bit number, still in the HDR signal. The scaler is told the picture's own colour weights with `sws_setColorspaceDetails` (BT.2020's, from `sws_getCoefficients`); left alone it uses BT.601's. The renderer brings the brightness down (`crates/render/src/shader.wgsl`). Without `keep_hdr`, as for a thumbnail made with no renderer, the picture still comes out as eight-bit BGRA that looks washed out.
- **Normal pictures still use the scaler's default weights (BT.601)** whatever the video says, as they did before the renderer. A 1080p recording is BT.709, so its colours are a little off. Putting that right changes how every video looks and belongs in a ticket of its own.
- **Sound** is converted with `swr_convert` to 32-bit floats, interleaved, at the output device's own rate and channel count.
- **Seeking** uses `av_seek_frame` with `AVSEEK_FLAG_BACKWARD`, which lands on the key frame at or before the time asked for. The decoders are flushed and everything before the time asked for is decoded and thrown away, so a seek is exact to the picture.
- **A copy for sharing** (`crates/media/src/copy.rs`) is written as MP4 with `movflags=+faststart`, which moves the index to the front once the file is whole. A part cut out as it is copies packets from the key frame at or before its start, so it can begin a little early. A re-encoded copy opens the first H.264 encoder that works of `h264_nvenc`, `h264_amf`, `h264_mf` and `libx264`, in that order: one the build lacks or the PC cannot run fails at `avcodec_open2` and the next is tried. Each is given a bitrate, a maximum of the same and a key frame every two seconds; `libx264` also gets `preset=veryfast`. Sound is FFmpeg's own `aac` encoder at 48 kHz stereo, or the source's AAC packets copied. How closely the three hardware encoders hold the bitrate is not known from macOS, which is why a copy is measured after it is made and made once more, stricter, if it came out too big.
- **Key frames** (`crates/media/src/key_frames.rs`) are found without decoding: `av_seek_frame` with `AVSEEK_FLAG_BACKWARD` to a time, then the first packet of the picture's stream, is the key frame at or before that time.
- **An export copied without re-encoding** (`crates/media/src/copy_parts.rs`) writes the packets of each stretch into one MP4, the picture from a key frame up to the next stretch's end and each sound track by packet. A packet's times are moved in its stream's own time base so that the stretches follow one another, and a decode time that would not rise is put one tick after the last, which the MP4 writer insists on. Only an edit whose every stretch starts on a key frame, and ends on one or at the source's end, is copied (`recorder_core::edit::export::plan`), so the copy holds exactly the frames of the edit.
- **An export that is encoded** (`crates/media/src/encoder.rs`) tries the same four H.264 encoders in the same order as a copy for sharing, but asks each for a quality, not a bitrate: `h264_nvenc` `preset=p5 rc=vbr cq=19 b=0`, `h264_amf` `rc=cqp` with `qp_i=18 qp_p=20 qp_b=22`, `h264_mf` `rate_control=quality quality=80` with `hw_encoding=1`, and `libx264` `preset=veryfast crf=18`. A key frame is asked for every two seconds. Sound is FFmpeg's `aac` at 96 kbit/s per channel, one stream per sound track, mono or stereo. Only `libx264` runs on macOS: the options of the three hardware encoders are from FFmpeg's documentation and have never run.
- **An export's options** (#63, `crates/media/src/encoders.rs`, `encoder.rs`, `gif.rs`):
  - **The encoders tried**, first to last, for HEVC: `hevc_nvenc`, `hevc_amf`, `hevc_mf`, `h264_nvenc`, `h264_amf`, `h264_mf`, `libx265`, `libx264`. For AV1: `av1_nvenc`, `av1_amf`, `av1_mf`, the same three H.264 ones, `libsvtav1`, `libx264`. For H.264 the four above. One the build lacks (`avcodec_find_encoder_by_name` gives nothing) or the PC cannot run (`avcodec_open2` fails) is passed over; one that fails later makes the export start over with the rest of the list. So a file asked for as HEVC or AV1 can come out as H.264.
  - **Quality** (no size chosen): `hevc_nvenc` `cq=21`, `av1_nvenc` `cq=27` (both `preset=p5 rc=vbr b=0`), `hevc_amf` `rc=cqp qp_i=20 qp_p=22`, `av1_amf` `rc=cqp qp_i=80 qp_p=90` (AV1 counts to 255), `hevc_mf` and `av1_mf` as `h264_mf`, `libx265` `preset=fast crf=20`, `libsvtav1` `preset=8 crf=26`.
  - **To a bitrate** (a size chosen): `bit_rate`, and for all but `libsvtav1` `rc_max_rate` of the same and two seconds of `rc_buffer_size`; `*_nvenc` `preset=p5 rc=vbr`, `*_amf` `rc=vbr_peak quality=quality`, `*_mf` `hw_encoding=1`, `libx264` `preset=veryfast`, `libx265` `preset=fast`, `libsvtav1` `preset=8`. SVT-AV1 refuses a maximum beside a bitrate. No picture is asked for under 10 kbit/s: under that no encoder opens. The file is measured when written and encoded once more with fewer bits if it is over the size.
  - **HEVC in an MP4** is tagged `hvc1`, the name players outside FFmpeg know it by.
  - **A GIF** is written by FFmpeg's `gif` encoder and muxer from `PAL8` frames: the picture's bytes are palette indices and the frame's second plane is the palette, 256 entries of blue, green, red, alpha. One entry is left see-through, which lets the encoder leave out what did not change since the frame before. The palette is made in `gif.rs` (median cut over a few of the export's frames, ordered dither), because `avfilter`, whose `palettegen` and `paletteuse` usually do this, is not linked. Time is in hundredths of a second, so 30 frames a second are frames of 3 and 4 hundredths.
  - **Media Foundation's shutdown deadlocks.** The `*_mf` encoders call `MFStartup` when they open and `MFShutdown` when they close, and Media Foundation shuts down for the whole process at the last `MFShutdown`. That shutdown deadlocks with another `*_mf` encoder opening at the same moment: the shutdown (`MFDeleteMFTCache`) waits for the encoder cache the opening encoder is building (`MFTEnumEx`), which waits for the platform the shutdown holds. On the Windows CI runner, which has no graphics card, every export falls through to `h264_mf`, and four exports at once froze this way in about 2 runs of 5. The app holds one `MFStartup` of its own for its whole life (`recorder_core::platform::keep_media_foundation_started`, called at start and by every export), so FFmpeg's never reach the last one.
  - On macOS only `libx264`, `libx265`, `libsvtav1` and `gif` ran. Every option of the graphics cards' encoders is from FFmpeg's documentation and has never run; `av1_mf` exists only in recent FFmpeg and is passed over where it does not.
  - SVT-AV1 prints its settings to the terminal when it opens. A window app has no terminal; in a test run the lines are noise.
- **Encoded frames use the scaler's default weights (BT.601) too**, and the file is not tagged with a colour space. A decoded picture is BGRA made with those weights, so turning it back with the same ones gives the source's values again. The day decoding uses the video's own weights (above), encoding must change with it and tag the file.
- **A recording is read while it is written** (`crates/media/src/growing.rs`, look back). FFmpeg's MP4 reader follows a file in pieces (`moof` then `mdat`) from front to back only, treats the end it finds as final, and cannot seek in such a file without the index that is written at the stop. So the media crate keeps its own list of whole pieces, read from the boxes (`mvhd`/`mdhd` for the time scales, `tfdt` and `trun` for each piece's times), and hands FFmpeg a reader of its own in place of the file: `StreamIo::from_read_seek` and `format::input_from_stream` (`ffmpeg-next`'s wrapper over `avio_alloc_context`). The reader shows the start of the file, one `free` box standing for the pieces passed over, then the pieces from a chosen one to the last whole one, each byte at its place in the file. A seek, and the arrival of new pieces, open a new input at a piece; the decoders are kept across that and are not sent the end, so the last few pictures of a piece stay inside a frame-threaded decoder until more is written. Relied on: a `free` box with a 64-bit size is skipped by the reader, and a piece's offsets (`default-base-is-moof` or absolute) hold because no byte moves. Tested against FFmpeg's own pieces only; OBS's hybrid MP4 is first read this way in the owner's check (#90).
- **Test videos in pieces** are made with `-movflags +frag_keyframe+empty_moov+default_base_moof` and a key frame every second (`TestVideo::in_pieces`). Their first picture is not at zero, so a piece ends about 0.02 s after the whole second.
- **Test videos** are made with the `ffmpeg` program from the same folder: `lavfi` sources (`color`, `smptehdbars`, `sine`), and the encoders `libx264`, `libx265`, `libsvtav1` and `aac`. Both builds have all four.

## Sound output

`cpal` opens the default output device in the device's own format and calls back for samples on its own thread. The media crate relies on:

- 32-bit float samples, which is what Windows's shared mode and macOS give. Any other format is refused and the video plays without sound.
- The callback's timestamp: the difference between `playback` and `callback` is how long handed-over samples take to be heard. The player takes that off its clock.
- Nothing follows a change of the default device while a video plays. That is left for the player's own ticket.
