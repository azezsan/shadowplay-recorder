# libobs and its Rust bindings

What the built-in recorder relies on from OBS Studio's engine (libobs) and from the Rust crates that bind it. Checked against crates.io, the crates' published source and OBS's GitHub releases on 2026-12-10. Only `crates/recorder/src/capture.rs` uses the bindings; everything else talks to the recorder process in the project's own messages.

None of this has run on Windows yet. Each claim below is marked **read** (taken from the crates' or OBS's source) or **checked** (done on the development Mac). The first run of CI's `recorder` job, and then the owner's PC (#77), are what prove the rest.

## Versions

| Part                  | Version        | Licence          | From                                          |
| --------------------- | -------------- | ---------------- | --------------------------------------------- |
| `libobs`              | `6.0.1+32.1.0` | GPL-3.0          | `libobs-rs/libobs-rs`, raw bindings           |
| `libobs-wrapper`      | `=10.0.2`      | GPL-3.0          | same repository, the safe layer               |
| `libobs-simple`       | `=9.0.1`       | GPL-3.0          | same repository, ready-made sources           |
| `libobs-simple-macro` | `8.0.0`        | GPL-3.0          | same repository                               |
| `getters0`            | `0.1.1`        | GPL-2.0          | a derive macro `libobs-wrapper` is built with |
| OBS Studio            | `32.1.0`       | GPL-2.0-or-later | `obsproject/obs-studio`, the official build   |

- **One main author** writes the bindings, and several of each crate's earlier releases were yanked. That is why the recorder sits behind an interface and in its own process (`docs/adr/0004-built-in-recorder-only.md`).
- **The bindings follow OBS 32.1.0**, the part after the plus in each version, while OBS stable is 33.0.3. The Windows bindings are a generated file checked into the `libobs` crate, so the OBS runtime must be 32.1.0 exactly. `libobs-wrapper` only checks the major version at start.
- **`getters0` is GPL-2.0 without "or later"**, which GPL-3.0 code may not be combined with. It is a derive macro that runs while `libobs-wrapper` is compiled and none of its code is in the app. `deny.toml` allows it by name for that reason. The owner should know it is there.
- **`cargo-obs-build` and `libobs-bootstrapper` are not used.** They fetch OBS, but check the download against whatever checksum GitHub reports at that moment, and by default take the newest 32.1.x. The project pins its own checksum instead (below).

**To raise a version:** the three `libobs` crates move together. Change both lines in `crates/recorder/Cargo.toml`, then `VERSION`, `URL` and `SHA256` in `crates/recorder/src/obs_runtime.rs` to the OBS release named after the plus, run `pnpm check`, and read the `recorder` job's summary in CI.

## The OBS runtime

- **Pinned** in `crates/recorder/src/obs_runtime.rs`: OBS Studio 32.1.0, `OBS-Studio-32.1.0-Windows-x64.zip` from OBS's GitHub release, SHA-256 `7c742f250dc1355ca4a7ccfbcd07a1b63f53ea46f4e052bce2426d8d324ee90d`. **Checked**: the file was downloaded and hashed, and the hash is the one GitHub publishes for the release asset.
- **Fetched at build time** by `crates/recorder/build.rs`, for Windows builds on Windows. It downloads with `curl`, refuses a file whose hash differs, unpacks with `tar` (both from `System32`), and copies the files that ship beside the recorder process's exe. The unpacked build is cached in `OBS_RUNTIME_CACHE`, or `obs-runtime` in Cargo's target folder. **Checked** on macOS by setting `OBS_RUNTIME_STAGE`: 512 files, about 60 MB.
- **Shipped in the package.** The build script lists what it placed in `obs-runtime.txt` beside the exe, and `scripts/app-package.ts` puts the recorder process and exactly those files into the Setup, in the same layout.
- **Unmodified.** Files are copied as OBS published them. Anti-cheat acceptance rests on OBS's signature on `graphics-hook64.dll` and its helpers, so nothing is rebuilt, patched or re-signed.
- **A subset ships.** `obs_runtime::placement` decides: everything from OBS's `bin/64bit` except OBS Studio's own window (Qt, `obs64.exe`, scripting) goes beside the exe; seven modules keep OBS's layout under `obs-plugins/64bit` and `data/obs-plugins`; `data/libobs` and OBS's licence text come along. Debug symbols do not.
- **The modules**: `win-capture` (screen, window and game capture, and the hook), `win-wasapi` (sound), `obs-nvenc`, `obs-qsv11`, `obs-x264`, `obs-ffmpeg` (AMD's encoder, AAC, the muxer) and `obs-outputs` (the MP4 writer).
- **Linking needs no runtime.** The `libobs` crate carries `obs.lib` and links it; `obs.dll` is only needed to run. **Checked**: the crate and the capture code compile and lint for `x86_64-pc-windows-msvc` from macOS, which is why `pnpm check` lints the recorder process for Windows there.
- **The exe will not start without `obs.dll` beside it**, even with `--stand-in`, because Windows loads it before `main` runs.

## What the project relies on

All **read**, unless marked.

- **Paths are relative to the exe.** `StartupInfo::default()` looks for `data/libobs`, `obs-plugins/64bit` and `data/obs-plugins/%module%` beside the running exe, which is the layout the build script makes. OBS starts its helper programs (`obs-ffmpeg-mux.exe`, the three encoder test programs) from the exe's folder too.
- **`StartupInfo::start()`** makes the `ObsContext`: it starts OBS on a thread of its own, loads every module in the plugin folder, and resets video and sound. Every call afterwards is sent to that thread.
- **`ObsVideoInfoBuilder::new()`** takes the main screen's size in real pixels (from `display-info`, which reads the display mode) and Direct3D 11. The recorder sets 60 frames a second on it.
- **The log** arrives through an `ObsLogger`. The default one prints to standard output, which is the recorder process's event pipe, so the recorder sets its own.
- **The crash handler** with `default-features = false` prints to standard error. The default feature shows a dialog, which a background process must not.
- **Sources**: `MonitorCaptureSourceBuilder` (from `libobs-simple`) for the screen, with `set_monitor` and `add_to_scene`. Any other source by OBS's id: `ObsContext::source_type(id)`, `default_settings_mut()`, `create_source`, then `ObsSceneRef::add`. Sound sources in the scene are mixed into track 1.
- **OBS's ids** the recorder uses: `wasapi_output_capture` and `wasapi_input_capture` with `device_id` = `default`; `mp4_output`; and the video encoders in the table under "Video encoders" below.
- **Encoders are discovered, not assumed.** `ObsContext::capabilities()` lists what the loaded modules registered. A module registers its encoder only when its test program says the card can do it, so the list is the PC's cards. `select_video_encoder().matches()` leaves out the encoders OBS marks internal or deprecated, which are each maker's fallbacks and old versions. The bindings sort by name; the app sorts and chooses (`recorder_core::encoders`).
- **Encoder settings** are set through `EncoderTypeInfo::settings_schema_for`, which knows the encoder's own setting names and refuses a value it does not list. The recorder logs each setting it applied, each one the encoder does not have and each one it refused. The names and values are under "Video encoders" below.
- **The picture's size and frame rate** are OBS's, not the encoder's: `ObsVideoInfoBuilder` with `output_width`, `output_height` and `fps_num`, applied with `ObsContext::reset_video`, which refuses while an output is active. The recorder resets only when an attempt's size or rate differs from the last, always before starting. The scene stays at the screen's size (`base_width`, `base_height`); OBS scales it down (Lanczos, the bindings' default).
- **A failed start is reported at once.** `ObsOutputTrait::start` returns OBS's last error when the output or its encoder would not begin, which is what lets the recorder try the next attempt.
- **Encoded pictures are counted.** `ObsOutputStatisticsExt::status_snapshot` gives `total_output_frames`, which is libobs's `obs_output_get_total_frames`: the video packets the output took from its encoder. The recorder process reports it when asked (`Command::Progress`), and the app counts a recording as started only once it is above zero, and as stalled when it stops growing for 10 s. **Not run against a real output yet.** If the count stays at zero on a recording that plays back, no recording will ever count as started: the activity then says "the engine started but encoded no picture for 10 s" at every start. `Engine::frames` returning `None` makes the app take the engine at its word instead.
- **The encoders found are told at the start.** The `ready` event lists the video encoders OBS has, of every codec. The app keeps the ones it uses; none of those is what the setup checklist calls "found no video encoder".
- **`stop_with_timeout`** waits for OBS's stop and deactivate signals, so the file is complete when it returns.
- **Outputs are never released.** The context keeps every output it made until it is dropped. The recorder therefore builds one output and encoder pair per encoder kind and reuses it, changing its `path` and the encoder's settings.
- **`mp4_output` is OBS's hybrid MP4**: fragments while recording, and a normal MP4's index written at a clean stop. The crates call it `OutputFormat::HybridMP4` and make it their default.

## Video encoders

Read from OBS 32.1.0's source (`plugins/obs-nvenc`, `plugins/obs-ffmpeg/texture-amf.cpp`, `plugins/obs-qsv11`, `plugins/obs-x264`) on 2026-12-10. **None of it has met a real card.** `crates/recorder/src/encoder.rs` holds the names; `recorder_core::encoders` tells an encoder's card and codec from its id.

| Card      | H.264                | HEVC                 | AV1                 |
| --------- | -------------------- | -------------------- | ------------------- |
| NVIDIA    | `obs_nvenc_h264_tex` | `obs_nvenc_hevc_tex` | `obs_nvenc_av1_tex` |
| AMD       | `h264_texture_amf`   | `h265_texture_amf`   | `av1_texture_amf`   |
| Intel     | `obs_qsv11_v2`       | `obs_qsv11_hevc`     | `obs_qsv11_av1`     |
| Processor | `obs_x264`           | not used             | not used            |

- **Not used**: each maker's fallback that takes frames from memory (`obs_nvenc_*_soft`, `*_fallback_amf`, `obs_qsv11_*soft*`), which OBS marks internal, the old `obs_qsv11`, and OBS's processor encoders for AV1 (`ffmpeg_svt_av1`, `ffmpeg_aom_av1`).
- **Every encoder is asked for a quality under a top bitrate**, in its maker's way:

| Card      | `rate_control` | The quality's name | The top bitrate's name                    | B-frames  |
| --------- | -------------- | ------------------ | ----------------------------------------- | --------- |
| NVIDIA    | `CQVBR`        | `target_quality`   | `max_bitrate`                             | `bf`      |
| AMD       | `QVBR`         | `cqp`              | none: OBS sets no peak in this mode       | `bf`      |
| Intel     | `ICQ`          | `icq_quality`      | none: the mode has none                   | `bframes` |
| Processor | `VBR`          | `crf`              | `bitrate` (x264's "VBR" is a capped CRF)  | `bf`      |

- **`bitrate` is set on all four** to the top bitrate. NVIDIA ignores it under `CQVBR` (OBS sets the average to 0), and AMD and Intel ignore it in their quality modes. It is what an encoder falls back on if it refuses the rate control.
- **NVIDIA**: `preset` = `p5`, `multipass` = `disabled`, `lookahead` = `false`. OBS turns look-ahead on when the setting says so **or the preset's own configuration has it**, which is the case for `p6` and `p7`; so those two are never used. OBS's default for `lookahead` is whatever the card supports, so it is always set.
- **AMD**: `pre_analysis` = `false`. `cqp` is passed to AMF as the QVBR quality level; for AV1 OBS divides it by 4. **Which way AMF's quality level runs was not confirmed**: the app sends the same number as to the others, where lower is sharper.
- **Intel**: OBS stores bitrates as 16-bit numbers of kilobits, so the recorder never sends more than 65,000. `ICQ` is not offered before Haswell; the schema then refuses it and the encoder stays on its default (`CBR` at `bitrate`). In `CBR` and `VBR` OBS's default latency (`normal`) turns Intel's look-ahead on; `ICQ` does not.
- **B-frames**: an encoder without the setting (AMD's AV1) gets it reported in the log as a name it does not have, and both of its attempts are then the same.
- **Two quality scales.** OBS lets NVIDIA's `target_quality` and the `cqp` settings run from 1 to 63 for AV1 and 1 to 51 for H.264 and HEVC; Intel's `icq_quality` and x264's `crf` stop at 51 for every codec. The levels' quality values (22 to 34) and Custom's (12 to 45) are on AV1's scale, as the reference's table is for AV1. For an encoder that counts to 51 the recorder sends the value × 51 ÷ 63, rounded: Balanced's 30 is 24 for H.264. **This conversion is the project's own reading**, not something the reference states; a recorded match shows whether it lands where the comparison did.

## What a first run must show

CI's `recorder` job runs `crates/recorder/tests/record.rs` on a Windows runner and puts each step's outcome in the job summary. No step can fail the job yet.

1. **OBS's engine comes up**: the process answers `ready`. If it does not, the reason is in the `engine_failed` event the test prints. A runner has no graphics card, so Direct3D 11 may refuse.
2. **Three seconds become a normal MP4**: one video track, a picture size, a stated length of 2 to 6 s, and no fragments at the top level. On a runner the encoder should be `obs_x264`, and the log should say recording goes on without the PC's sound and the microphone.
3. **A recorder process killed while recording** leaves a file whose header and tracks can still be read.

If step 2 or 3 fails on `fragmented`, OBS's hybrid MP4 does not look the way `recorder_core::mp4` expects, and that module's test files need correcting from a real file.

## Not known yet

- Whether `total_output_frames` grows as described above on `mp4_output`.
- How long a real stop takes. The app waits 40 s for the answer, then ends the recorder process and keeps the fragments.
- Whether GitHub's Windows runner can start Direct3D 11 for OBS, record its desktop, or encode.
- Whether the setting names and values under "Video encoders" are accepted by real encoders. The recorder's log says for each: `<encoder>: <name> = <value>` when taken, `has no setting` or `refused` when not.
- What a quality level averages in real play. The top bitrate is a ceiling; the comparison's 16 Mbps at 1080p60 should fall under Balanced's 24 Mbps, and only a recorded match can say where.
- Whether `reset_video` to a smaller output size or another frame rate between recordings works with the scene and the encoders already made.
- How long OBS takes to come up on a real PC. The app waits 30 s.
- Real capture, on any card: #77.
