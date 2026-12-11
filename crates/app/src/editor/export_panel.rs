//! Export options in the editor (#63): the panel Export opens, and what
//! is offered once the file is written.
//!
//! - Export opens a panel over the editor with the export's options: a
//!   name and a folder, a format, a picture height and a frame rate no
//!   higher than the source's, a size to fit, and "Replace the original".
//!   What they mean, what the file will be and about how big, is the
//!   core's (`recorder_core::edit::export_options`); the panel shows the
//!   recipe for what is chosen and nothing of its own.
//! - When the length cannot fit the size, Export is off and "Export the
//!   last N s" is offered in its place.
//! - While the file is made the panel is away and the editor's Export
//!   button says how far along it is, and cancels.
//! - Once it is written: Share, Open folder and Done.
//! - "Replace the original" is done here, after the export is written:
//!   the preview and the player let go of the original, it goes to the
//!   Recycle Bin off the main thread, and the export takes its name. The
//!   editor's video is then gone, so Done leaves the editor.
//!
//! While the panel or what follows it is shown, the keys are the panel's:
//! see [`EditorView::export_has_the_keys`].

use gpui_kit::component::Selectable;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use recorder_core::edit::export_options::{
    self as options, Format, GIF_SECONDS, NotReplaced, Options, Recipe, SIZES, Source, Work,
};

use super::*;

/// Element ids of what the panel shows.
pub const PANEL: &str = "editor-export-panel";
pub const NAME: &str = "editor-export-name";
/// The folder the export goes to.
pub const FOLDER: &str = "editor-export-folder";
pub const CHOOSE_FOLDER: &str = "editor-export-choose-folder";
pub const REPLACE: &str = "editor-export-replace";
/// About how big the file will be.
pub const ESTIMATE: &str = "editor-export-estimate";
/// What the options chosen leave out or cannot do.
pub const NOTE: &str = "editor-export-note";
/// "Export the last N s", offered when the length cannot fit the size.
pub const LAST: &str = "editor-export-last";
pub const START: &str = "editor-export-start";
pub const CLOSE: &str = "editor-export-close";
/// What is shown once the file is written.
pub const DONE_TEXT: &str = "editor-export-done-text";
pub const SHARE: &str = "editor-export-share";
pub const OPEN_FOLDER: &str = "editor-export-open-folder";
pub const DONE: &str = "editor-export-done";

/// The ids of one row of choices: the element that says which is chosen,
/// and the button in it.
type Row = (&'static str, &'static str);
const FORMATS: Row = ("editor-export-format", "editor-export-format-button");
const HEIGHTS: Row = ("editor-export-height", "editor-export-height-button");
const RATES: Row = ("editor-export-rate", "editor-export-rate-button");
const SIZE_CHOICES: Row = ("editor-export-size", "editor-export-size-button");

fn format_number(format: Format) -> usize {
    Format::ALL
        .iter()
        .position(|one| *one == format)
        .unwrap_or(0)
}

pub fn format_id(format: Format) -> ElementId {
    (FORMATS.0, format_number(format)).into()
}

/// The choice of a picture height. `None` is the source's.
pub fn height_id(height: Option<u32>) -> ElementId {
    (HEIGHTS.0, height.unwrap_or(0) as usize).into()
}

/// The choice of a frame rate. `None` is the source's.
pub fn rate_id(rate: Option<u32>) -> ElementId {
    (RATES.0, rate.unwrap_or(0) as usize).into()
}

/// The choice of the size at `place` in the sizes offered. `None` is no
/// compression.
pub fn size_id(place: Option<usize>) -> ElementId {
    (SIZE_CHOICES.0, place.map_or(0, |place| place + 1)).into()
}

/// The buttons inside the choices above, which are what is switched off.
pub fn height_button_id(height: Option<u32>) -> ElementId {
    (HEIGHTS.1, height.unwrap_or(0) as usize).into()
}

pub fn rate_button_id(rate: Option<u32>) -> ElementId {
    (RATES.1, rate.unwrap_or(0) as usize).into()
}

pub fn size_button_id(place: Option<usize>) -> ElementId {
    (SIZE_CHOICES.1, place.map_or(0, |place| place + 1)).into()
}

/// The folder a test's folder picker answers with. The test platform has
/// no picker.
#[cfg(test)]
pub struct PickedFolder(pub PathBuf);
#[cfg(test)]
impl Global for PickedFolder {}

/// The file a test's Open folder showed. The test platform shows none.
#[cfg(test)]
pub struct Revealed(pub PathBuf);
#[cfg(test)]
impl Global for Revealed {}

/// The bytes a test's sizes stand for, in place of [`SIZES`], so that a
/// video of a few seconds can be too long for one.
#[cfg(test)]
pub struct TestSizes(pub [u64; 4]);
#[cfg(test)]
impl Global for TestSizes {}

/// The bytes of each size offered.
fn sizes(cx: &App) -> [u64; 4] {
    #[cfg(test)]
    if let Some(sizes) = cx.try_global::<TestSizes>() {
        return sizes.0;
    }
    let _ = cx;
    SIZES
}

/// What the editor keeps about exporting the video that is open.
#[derive(Default)]
pub(super) struct Exporting {
    /// The options being chosen: the panel is open.
    choosing: Option<Choosing>,
    /// The options the export being made was started with.
    started: Option<Options>,
    /// The export that was written: what to do next is offered.
    done: Option<Done>,
}

struct Choosing {
    source: Source,
    options: Options,
    /// Whether the edit only trims on key frames.
    copyable: bool,
    name: Entity<InputState>,
    _typed: Subscription,
}

struct Done {
    file: PathBuf,
    text: String,
    /// The export took the original's place: the editor's video is gone.
    replaced: bool,
}

/// What a click in the panel chooses.
#[derive(Clone, Copy)]
enum Choice {
    Format(Format),
    Height(Option<u32>),
    Rate(Option<u32>),
    Size(Option<u64>),
    Replace(bool),
}

impl Choosing {
    /// How the edit would be exported with what is chosen now.
    fn recipe(&self, edit: &Edit) -> Recipe {
        let written = options::trimmed(edit, &self.options);
        let copyable = self.copyable && written == *edit;
        // Vertical 9:16 (#67): planned at the frame's size.
        let (options, source) = edit.exported_as(&self.options, &self.source);
        options::recipe(&options, &source, written.length(), copyable)
    }
}

impl EditorView {
    /// Export was pressed with no export under way: opens the panel.
    pub(super) fn choose_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let edit = open.history.edit();
        let source = recorder_media::open(&open.video)
            .map_err(|e| e.to_string())
            .and_then(|media| recorder_render::source_of(&media).map_err(|e| e.to_string()));
        let source = match source {
            Ok(source) => source,
            Err(e) => {
                open.said = Some(Said::Failed(format!("The export could not be made: {e}")));
                return cx.notify();
            }
        };
        let options = Options::of(&open.video, &source);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(options.name.clone()));
        let typed = cx.subscribe(&name, |this, name, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            let typed = name.read(cx).value().to_string();
            if let Some(choosing) = this.choosing() {
                choosing.options.name = typed;
            }
            cx.notify();
        });
        open.exporting.choosing = Some(Choosing {
            copyable: recorder_render::is_copyable(edit),
            source,
            options,
            name,
            _typed: typed,
        });
        open.exporting.done = None;
        open.said = None;
        cx.notify();
    }

    fn choosing(&mut self) -> Option<&mut Choosing> {
        self.open.as_mut()?.exporting.choosing.as_mut()
    }

    /// Whether the panel, or what follows an export, is shown: the keys
    /// are then its own (a letter typed in the name is no cut). Escape
    /// closes the panel.
    pub(super) fn export_has_the_keys(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        if open.exporting.choosing.is_some() && key == "escape" {
            open.exporting.choosing = None;
            self.wants_focus = true;
            cx.notify();
            return true;
        }
        open.exporting.choosing.is_some() || open.exporting.done.is_some()
    }

    fn choose_option(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let Some(choosing) = self.choosing() else {
            return;
        };
        let options = &mut choosing.options;
        match choice {
            Choice::Format(format) => options.format = format,
            Choice::Height(height) => options.height = height,
            Choice::Rate(rate) => options.frame_rate = rate,
            Choice::Size(size) => options.size = size,
            Choice::Replace(replace) => options.replace = replace,
        }
        cx.notify();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            let picked = cx
                .try_global::<PickedFolder>()
                .map(|picked| picked.0.clone());
            if let (Some(folder), Some(choosing)) = (picked, self.choosing()) {
                choosing.options.folder = folder;
            }
            cx.notify();
        }
        #[cfg(not(test))]
        {
            let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("Export here".into()),
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(folder) = paths.into_iter().next() else {
                    return;
                };
                let _ = this.update(cx, |this, cx| {
                    if let Some(choosing) = this.choosing() {
                        choosing.options.folder = folder;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Starts the export with what was chosen: all of the edit, or only
    /// its last `last` seconds.
    fn start_export(&mut self, last: Option<f64>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(choosing) = open.exporting.choosing.take() else {
            return;
        };
        let mut options = choosing.options;
        options.last = last;
        // A GIF is no video to put in a recording's place.
        options.replace &= options.format != Format::Gif;
        if options.replace {
            // The export is written beside the original and takes its
            // name once the original is in the Recycle Bin.
            let untouched = Options::of(&open.video, &choosing.source);
            options.name = untouched.name;
            options.folder = untouched.folder;
        }
        open.said = None;
        open.export_begins();
        open.job = Some(Job::start(open.history.edit().clone(), options.clone()));
        open.exporting.started = Some(options);
        self.wants_focus = true;
        self.follow_the_job(cx);
        cx.notify();
    }

    /// The export at `file` was written. Returns what the top bar says of
    /// it, or `None` when the export first has to take its original's
    /// place, which says so itself when it is done.
    pub(super) fn export_written(&mut self, file: &Path, cx: &mut Context<Self>) -> Option<String> {
        let started = self
            .open
            .as_mut()
            .and_then(|open| open.exporting.started.take());
        if started.is_some_and(|options| options.replace) {
            self.replace_the_original(file, cx);
            return None;
        }
        self.files.index(|index| index.made(file, Kind::Export));
        Some(self.export_done(file, false, None, cx))
    }

    /// Shows what to do next with the export at `file`, and returns what
    /// is said of it.
    fn export_done(
        &mut self,
        file: &Path,
        replaced: bool,
        not_replaced: Option<NotReplaced>,
        cx: &mut Context<Self>,
    ) -> String {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let text = match (replaced, not_replaced) {
            (true, _) => format!("Saved as {name}, in place of the original"),
            (false, Some(why)) => {
                format!("Saved as {name}. The original was not replaced: {why}")
            }
            (false, None) => format!("Saved as {name}"),
        };
        if let Some(open) = &mut self.open {
            open.export_made(&self.files);
            open.exporting.done = Some(Done {
                file: file.to_path_buf(),
                text: text.clone(),
                replaced,
            });
        }
        self.free_up(file, cx);
        cx.notify();
        text
    }

    /// "Replace the original", now that the export at `export` is whole.
    fn replace_the_original(&mut self, export: &Path, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        // A file that is open cannot go to the Recycle Bin on Windows:
        // the preview lets go of it here, and the player when the window
        // hears of it, which is before the bin is asked.
        let at = open.position();
        if let Some(playback) = open.playback.take() {
            playback.close(cx);
        }
        let original = open.video.clone();
        cx.emit(EditorEvent::Replacing(original.clone()));
        let (bin, export, opened) = (self.files.bin.clone(), export.to_path_buf(), self.opened);
        cx.spawn(async move |this, cx| {
            let replaced = cx
                .background_spawn({
                    let (original, export) = (original.clone(), export.clone());
                    async move { options::replace(&*bin, &original, &export) }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let still_open = this.opened == opened && this.open.is_some();
                let text = match replaced {
                    Ok(now) => {
                        // The export is the item the original was: it keeps
                        // what the library knows of it.
                        if now == export {
                            this.files.index(|index| index.made(&now, Kind::Export));
                        } else if now != original {
                            this.files.index(|index| index.moved(&original, &now));
                        }
                        log::info!("the export took the place of {original:?}");
                        // The original is gone either way, whatever the
                        // export is called.
                        still_open.then(|| this.export_done(&now, true, None, cx))
                    }
                    Err(why) => {
                        log::warn!("the original was not replaced: {why}");
                        this.files.index(|index| index.made(&export, Kind::Export));
                        if let Some(open) = this.open.as_mut().filter(|_| still_open) {
                            // The original is still the editor's video.
                            open.preview(at, cx);
                        }
                        still_open.then(|| this.export_done(&export, false, Some(why), cx))
                    }
                };
                if let (Some(text), Some(open)) = (text, &mut this.open) {
                    open.said = Some(Said::Saved(text));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Done: back to the edit, or out of the editor when its video was
    /// replaced.
    fn done_with_the_export(&mut self, cx: &mut Context<Self>) {
        let Some(done) = self
            .open
            .as_mut()
            .and_then(|open| open.exporting.done.take())
        else {
            return;
        };
        if done.replaced {
            return self.close(cx);
        }
        self.wants_focus = true;
        cx.notify();
    }

    /// Share: the export goes to the share panel, and the editor is left.
    fn share_the_export(&mut self, cx: &mut Context<Self>) {
        let Some(done) = self
            .open
            .as_mut()
            .and_then(|open| open.exporting.done.take())
        else {
            return;
        };
        self.close(cx);
        crate::share::open(done.file, cx);
    }

    fn show_the_export_in_its_folder(&mut self, cx: &mut Context<Self>) {
        let Some(done) = self
            .open
            .as_ref()
            .and_then(|open| open.exporting.done.as_ref())
        else {
            return;
        };
        // GPUI's test platform cannot do it and keeps no record of the
        // call, so a test reads the file from here.
        #[cfg(not(test))]
        cx.reveal_path(&done.file);
        #[cfg(test)]
        cx.set_global(Revealed(done.file.clone()));
    }

    /// The panel, or what follows an export, over everything else in the
    /// editor.
    pub(super) fn export_panel(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let open = self.open.as_ref()?;
        let theme = cx.theme();
        let content = if let Some(done) = &open.exporting.done {
            self.done_content(done, cx)
        } else {
            self.choosing_content(open, open.exporting.choosing.as_ref()?, cx)
        };
        Some(
            div()
                .id(PANEL)
                .test_support()
                .absolute()
                .inset_0()
                // Nothing under the panel is clicked.
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.6))
                .child(
                    v_flex()
                        .gap_3()
                        .p_4()
                        .w(px(560.))
                        .max_w(relative(0.95))
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .child(content),
                ),
        )
    }

    fn done_content(&self, done: &Done, cx: &Context<Self>) -> gpui_kit::AnyElement {
        // The share panel takes videos.
        let is_video = done.file.extension().is_none_or(|ending| ending != "gif");
        v_flex()
            .gap_3()
            .child(Label::new(done.text.clone()).id(DONE_TEXT))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new(SHARE)
                            .label("Share")
                            .disabled(!is_video)
                            .on_click(cx.listener(|this, _, _, cx| this.share_the_export(cx))),
                    )
                    .child(Button::new(OPEN_FOLDER).label("Open folder").on_click(
                        cx.listener(|this, _, _, cx| this.show_the_export_in_its_folder(cx)),
                    ))
                    .child(
                        Button::new(DONE)
                            .primary()
                            .label("Done")
                            .on_click(cx.listener(|this, _, _, cx| this.done_with_the_export(cx))),
                    ),
            )
            .into_any_element()
    }

    fn choosing_content(
        &self,
        open: &Open,
        choosing: &Choosing,
        cx: &Context<Self>,
    ) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (options, source) = (&choosing.options, &choosing.source);
        let edit = open.history.edit();
        let recipe = choosing.recipe(edit);
        let gif = options.format == Format::Gif;
        let replace = options.replace && !gif;

        let row = |name: &'static str| {
            h_flex().gap_2().items_center().child(
                div()
                    .w(px(96.))
                    .flex_none()
                    .child(Label::new(name).text_sm().text_color(muted)),
            )
        };
        let choice = |ids: (ElementId, ElementId),
                      label: String,
                      chosen: bool,
                      off: bool,
                      choice: Choice| {
            // The button draws the choice; the element around it says it,
            // because a button's selected look is not told to a screen
            // reader.
            div()
                .id(ids.0)
                .role(gpui_kit::Role::RadioButton)
                .aria_label(label.clone())
                .aria_selected(chosen)
                .test_support()
                .child(
                    Button::new(ids.1)
                        .label(label)
                        .selected(chosen)
                        .disabled(off)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.choose_option(choice, cx)),
                        ),
                )
        };

        let formats = Format::ALL.map(|format| {
            choice(
                (format_id(format), (FORMATS.1, format_number(format)).into()),
                format.label().to_string(),
                options.format == format,
                false,
                Choice::Format(format),
            )
        });
        // The source's own, then what is under it.
        let heights = std::iter::once(None)
            .chain(source.lower_heights().into_iter().map(Some))
            .map(|height| {
                let label = height.map_or("Source".to_string(), |height| format!("{height}p"));
                choice(
                    (height_id(height), height_button_id(height)),
                    label,
                    options.height == height,
                    // Vertical 9:16 (#67): its frame's size is its own.
                    gif || edit.vertical.is_some(),
                    Choice::Height(height),
                )
            });
        let rates = std::iter::once(None)
            .chain(source.lower_frame_rates().into_iter().map(Some))
            .map(|rate| {
                let label = rate.map_or("Source".to_string(), |rate| format!("{rate} fps"));
                choice(
                    (rate_id(rate), rate_button_id(rate)),
                    label,
                    options.frame_rate == rate,
                    gif,
                    Choice::Rate(rate),
                )
            });
        let bytes = sizes(cx);
        let sizes = std::iter::once((None, "No compression".to_string(), None)).chain(
            (0..SIZES.len()).map(|place| {
                (
                    Some(place),
                    options::size_text(SIZES[place]),
                    Some(bytes[place]),
                )
            }),
        );
        let sizes = sizes.map(|(place, label, size)| {
            choice(
                (size_id(place), size_button_id(place)),
                label,
                options.size == size,
                gif,
                Choice::Size(size),
            )
        });

        let estimate = format!(
            "About {}{}",
            options::size_text(recipe.estimate),
            if recipe.work == Work::Copy {
                ", copied without re-encoding"
            } else {
                ""
            }
        );
        let length = time_text(edit::time(edit.length()));
        let note = if gif {
            Some(format!(
                "A GIF has no sound and holds the last {GIF_SECONDS:.0} s at most."
            ))
        } else {
            recipe.fits_the_last.map(|_| {
                format!(
                    "{length} does not fit in {} at this picture. Choose a smaller picture or \
                     fewer frames, or export the end.",
                    options::size_text(options.size.unwrap_or_default())
                )
            })
        };
        let last = recipe.fits_the_last.filter(|_| !gif);

        v_flex()
            .gap_3()
            .child(Label::new("Export"))
            .child(
                row("Name").child(
                    div()
                        .flex_1()
                        .child(Input::new(&choosing.name).id(NAME).disabled(replace)),
                ),
            )
            .child(
                row("Folder")
                    .child(
                        Label::new(options.folder.to_string_lossy().into_owned())
                            .id(FOLDER)
                            .text_sm()
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .child(
                        Button::new(CHOOSE_FOLDER)
                            .label("Choose")
                            .disabled(replace)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                    ),
            )
            .child(row("Format").children(formats))
            .child(row("Resolution").child(h_flex().gap_2().flex_wrap().children(heights)))
            .child(row("Frame rate").child(h_flex().gap_2().flex_wrap().children(rates)))
            .child(row("Size").child(h_flex().gap_2().flex_wrap().children(sizes)))
            .child(
                Checkbox::new(REPLACE)
                    .label("Replace the original (it goes to the Recycle Bin)")
                    .checked(replace)
                    .disabled(gif)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.choose_option(Choice::Replace(*checked), cx);
                    })),
            )
            .child(
                Label::new(estimate)
                    .id(ESTIMATE)
                    .text_sm()
                    .text_color(muted),
            )
            .children(note.map(|note| Label::new(note).id(NOTE).text_sm().text_color(muted)))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new(CLOSE)
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.export_has_the_keys("escape", cx);
                            })),
                    )
                    .children(last.map(|last| {
                        Button::new(LAST)
                            .label(format!("Export the last {last:.0} s"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_export(Some(last), cx);
                            }))
                    }))
                    .child(
                        Button::new(START)
                            .primary()
                            .label("Export")
                            .disabled(last.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.start_export(None, cx))),
                    ),
            )
            .into_any_element()
    }
}
