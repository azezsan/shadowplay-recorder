# cosmic-text and the fonts

What the render area (`crates/render`) relies on to draw a text over the video. Checked against crates.io, cosmic-text's source and Google Fonts' repository on 2026-12-11.

## Version

| Part          | Version | Licence           | From                  |
| ------------- | ------- | ----------------- | --------------------- |
| `cosmic-text` | `0.19`  | MIT or Apache-2.0 | `pop-os/cosmic-text`  |
| `swash`       | `0.2`   | MIT or Apache-2.0 | `dfrg/swash`          |
| `harfrust`    | `0.5`   | MIT               | `harfbuzz/harfrust`   |
| `fontdb`      | `0.23`  | MIT               | `RazrFalcon/fontdb`   |

cosmic-text was already in `Cargo.lock` through GPUI, which uses it on Linux, so the app's text is drawn with the version GPUI brings. Built with `std` and `swash` only: without `fontconfig`, which is how it finds a PC's fonts.

## What the project relies on

- **Only the app's own fonts.** `FontSystem::new_with_locale_and_db` is given a `fontdb::Database` holding the six files in `crates/render/fonts` and a fixed locale. No font of the PC is read, so a text looks the same on every machine and in every test. A letter none of them has is drawn as the font's "missing" box.
- **A font is asked for by the family name and weight its file states** (`Database::face`), read when the file is loaded, not written in the code.
- **Layout**: `Buffer::set_size(Some(width), None)` wraps at a width, `Wrap::WordOrGlyph` breaks a word only when it is longer than a line, `Align::Center` centres each line in that width, and `Shaping::Advanced` applies the font's kerning and joins (Pacifico's letters connect). `layout_runs()` gives each line's top, height and width.
- **Letters**: `Buffer::draw` with a `SwashCache` calls back with each pixel's place and how much of it a letter covers, as the colour's alpha. Hinting is off by default, which is what keeps a text the same shape at every size.
- **Everything on the processor.** The result is one small picture per text, which the canvas puts on the graphics card and blends over the frame. The same code runs on macOS and Windows, so the stored pictures of a text over a flat colour are the same to the pixel before the graphics card blends them.

## The fonts

Each is under the SIL Open Font License 1.1, unchanged, from <https://github.com/google/fonts> at commit `d09e8d5f6625`. Its licence is the `-OFL.txt` file beside it; `THIRD-PARTY-NOTICES.md` names each font's authors.

| Name in the app  | File                         | SHA-256                                                            |
| ---------------- | ---------------------------- | ------------------------------------------------------------------ |
| Poppins          | `Poppins-Bold.ttf`           | `983676516167748b74de6f4771fb384c664fd913acb8b471122ecacf5da5ea6c` |
| Anton            | `Anton-Regular.ttf`          | `a4ba3a92350ebb031da0cb47630ac49eb265082ca1bc0450442f4a83ab947cab` |
| Bebas Neue       | `BebasNeue-Regular.ttf`      | `08e4623805102d819f58601e46e345648846075e363b2ceb23313c2d1c83ec73` |
| DM Serif Display | `DMSerifDisplay-Regular.ttf` | `8cc3643535edf039aa5d95440a8542735e9197e4f4b8d9303e980fefbf5ab616` |
| Pacifico         | `Pacifico-Regular.ttf`       | `5b6c0d5334a7bf77dea52b975c5a0c408878c0f7115ed5b6fb151f634b7bf701` |
| Space Mono       | `SpaceMono-Bold.ttf`         | `405e73d41afb7e5906efce206a326af5c956f38e255f35421c260e861e599c59` |

They are compiled into the app (`include_bytes!`), about 0.9 MB together, so nothing is installed on the PC and the installer needs no change. The licence allows bundling and embedding with software under any licence, and forbids selling a font by itself and reusing a font's reserved name for a changed version; the files are not changed.

To add a font: put the file and its licence in `crates/render/fonts`, add it to `Font` in `recorder_core::edit::text` (at the end: a font is stored in a draft by its name there) and to `file` in `crates/render/src/text.rs`, add its notice, and store its picture with `UPDATE_PICTURES=1`.

## Not verified

- Nothing here has run on Windows. The letters are filled in by the same code there, so only the blend on the graphics card can differ.
- Only Latin text was tried. The fonts have no Arabic, Hebrew or East Asian letters, and no emoji.
