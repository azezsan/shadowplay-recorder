//! The editor: one video over the whole window, with a preview of the
//! edit, its parts in one row, and the tiles that change it.
//!
//! The window holds one [`EditorView`] and draws it above its pages and
//! the player. It shows nothing until a video is asked for with [`open`],
//! from a card of the library or the player, and nothing again once it is
//! left.
//!
//! - The edit, its history and what each key asks for are the core's
//!   (`recorder_core::edit`). The view only shows the edit and passes on
//!   what was asked: everything goes through [`EditorView::ask`].
//! - The preview is a [`Playback`] over the edit's parts, so it plays
//!   what an export will hold, drawn by the same renderer. It is opened
//!   again only when a change moves footage: a cut that removes nothing
//!   changes no picture.
//! - `export` makes the file on a thread of its own.
//! - `drafts` saves the edit by itself, offers it again when the video is
//!   reopened, and asks before work is left.
//! - `text` is the Text tile, the chips of the texts under the parts and
//!   the panel beside the preview.
//!
//! What later tickets add goes here: a tile is one entry in the row of
//! tiles and one `Request`, a track is one more row under the parts, and
//! a panel is a child beside the preview.

mod export;
#[cfg(test)]
mod tests;
// Drafts (#62).
pub mod drafts;
// Speed, reverse and hold (#64).
pub mod pace;
// Export options (#63).
pub mod export_panel;
// Zoom (#66).
pub mod zoom;
// Blur (#69).
pub mod blur;
// Colours (#68).
pub mod colours;
// Transitions (#71).
pub mod transitions;
// Sound and joined videos (#70).
pub mod sound;
// Text (#65).
pub mod text;
// Vertical 9:16 (#67).
pub mod vertical;
// A screenshot's editor (#72).
pub mod picture;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Context, ElementId, Entity, EventEmitter, FocusHandle, Global, KeyDownEvent,
    MouseButton, ObjectFit, Subscription, Window, div, img, px, relative,
};
use recorder_core::edit::keys::{self, Request};
use recorder_core::edit::{self, Edit, History};
use recorder_core::library::Kind;
use recorder_core::share::time_text;
use recorder_media::Direction;
use recorder_render::{Exported, ShownEdit};

use crate::library::LibraryFiles;
use crate::player::Playback;
use crate::settings::SettingsStore;
use export::Job;

/// Element ids of what the editor shows.
pub const EDITOR: &str = "editor";
pub const BACK: &str = "editor-back";
pub const TITLE: &str = "editor-title";
/// The area the preview is drawn in: a click plays or pauses.
pub const PREVIEW: &str = "editor-preview";
pub const PICTURE: &str = "editor-picture";
pub const PLAY: &str = "editor-play";
/// Where the playhead is and how long the edit runs: `0:01.5 / 0:04.0`.
pub const TIME: &str = "editor-time";
/// The row of part cards.
pub const PARTS: &str = "editor-parts";
/// The line over the part cards where the playhead is.
pub const PLAYHEAD: &str = "editor-playhead";
pub const SPLIT: &str = "editor-split";
pub const DELETE: &str = "editor-delete";
pub const UNDO: &str = "editor-undo";
pub const REDO: &str = "editor-redo";
/// The Export button. While an export is being made a press of it
/// cancels.
pub const EXPORT: &str = "editor-export";
/// What became of the last export: the file's name, or why there is none.
pub const EXPORT_STATE: &str = "editor-export-state";
pub const ERROR: &str = "editor-error";

/// The card of the part at `place`, counted from the left.
pub fn part_id(place: usize) -> ElementId {
    ("editor-part", place).into()
}

const NO_PICTURE: &str = "This file has no picture to edit.";
/// How often the editor looks at an export being made.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// A video another part of the app asked to be edited. It waits here
/// until a window's editor exists to take it.
#[derive(Default)]
pub struct Asked(Option<PathBuf>);

struct AskedGlobal(Entity<Asked>);

impl Global for AskedGlobal {}

fn asked(cx: &mut App) -> Entity<Asked> {
    if let Some(global) = cx.try_global::<AskedGlobal>() {
        return global.0.clone();
    }
    let asked = cx.new(|_| Asked::default());
    cx.set_global(AskedGlobal(asked.clone()));
    asked
}

/// Opens the editor on `video`, now or when the window next opens. The
/// file must be here: an online-only one is downloaded by whoever asks.
pub fn open(video: PathBuf, cx: &mut App) {
    asked(cx).update(cx, |asked, cx| {
        asked.0 = Some(video);
        cx.notify();
    });
}

/// What the editor tells the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    /// The editor was left: what was under it has the window again.
    Closed,
    // Export options (#63).
    /// This video is about to go to the Recycle Bin, replaced by its
    /// export: whatever has its file open must let go of it now.
    Replacing(PathBuf),
}

pub struct EditorView {
    focus: FocusHandle,
    settings: Entity<SettingsStore>,
    files: LibraryFiles,
    open: Option<Open>,
    /// The editor was just opened and has not taken the keyboard yet.
    wants_focus: bool,
    /// Counts the videos opened, so that work begun for an earlier one is
    /// told apart when it comes in.
    opened: u64,
    seek: Entity<SliderState>,
    /// The seek bar is being dragged, so it must not follow the clock.
    seeking: bool,
    _subscriptions: [Subscription; 3],
    // Speed, reverse and hold (#64).
    sliders: pace::Sliders,
    // Colours (#68).
    colours: colours::Panel,
    // Text (#65).
    texts: text::Controls,
}

/// The video in the editor.
struct Open {
    video: PathBuf,
    title: String,
    history: History,
    /// Why the video cannot be edited, when it cannot.
    error: Option<String>,
    playback: Option<Playback>,
    /// The runs the preview plays: the edit's, as of when it opened.
    runs: Vec<edit::pace::Run>,
    /// The places of the chosen parts.
    chosen: BTreeSet<usize>,
    /// The export being made.
    job: Option<Job>,
    said: Option<Said>,
    // Drafts (#62).
    drafting: drafts::Drafting,
    // Speed, reverse and hold (#64).
    pacing: pace::Pacing,
    // Export options (#63).
    exporting: export_panel::Exporting,

    // ---- Zoom (#66) ----
    /// The edit as the preview draws it, shared with the preview's
    /// renderer: see `zoom`.
    shown: ShownEdit,
    /// The zoom sheet, while it is open.
    zoom: Option<zoom::Sheet>,

    // ---- Blur (#69) ----
    /// The box being drawn and the chip chosen or dragged: see `blur`.
    blur: blur::Tool,
    // ---- Transitions (#71) ----
    /// The transitions sheet, while it is open.
    transitions: Option<transitions::Sheet>,

    // ---- Sound and joined videos (#70) ----
    /// The sound sheet, and what the preview plays: see `sound`.
    sound: sound::Tool,
    // ---- Text (#65) ----
    texting: text::Texting,
    // ---- Vertical 9:16 (#67) ----
    /// The 9:16 sheet, while it is open.
    vertical: Option<vertical::Sheet>,
}

/// The sheets that open beside the picture. One is open at a time: the
/// one that opens closes whichever was open ([`EditorView::one_sheet_beside`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Beside {
    Speed,
    Zoom,
    Colours,
    Transitions,
    Sound,
    Vertical,
    /// The panel of a text being added (#65).
    Text,
}

impl Beside {
    /// The sheet `request` opens or closes, if it is one.
    fn of(request: Request) -> Option<Self> {
        Some(match request {
            Request::SpeedSheet => Self::Speed,
            Request::ZoomSheet | Request::DrawZoom => Self::Zoom,
            Request::Colours => Self::Colours,
            Request::TransitionSheet => Self::Transitions,
            Request::SoundSheet => Self::Sound,
            Request::VerticalSheet => Self::Vertical,
            Request::Text => Self::Text,
            _ => return None,
        })
    }
}

/// What became of the last export.
#[derive(Clone, Debug, PartialEq)]
enum Said {
    Saved(String),
    Failed(String),
}

impl Open {
    /// Where the playhead is, as a time in the edit.
    fn position(&self) -> Duration {
        let length = edit::time(self.history.edit().length());
        self.playback
            .as_ref()
            .map_or(Duration::ZERO, |playback| playback.player().position())
            .min(length)
    }

    /// Where a cut made now belongs: the start of the picture on show.
    fn cut_here(&self) -> Duration {
        self.playback
            .as_ref()
            .and_then(Playback::shown_from)
            .unwrap_or_else(|| self.position())
    }

    /// Opens the preview on the edit as it is now, paused at `at`.
    fn preview(&mut self, at: Duration, cx: &mut App) {
        if let Some(old) = self.playback.take() {
            old.close(cx);
        }
        self.runs = self.history.edit().runs();
        self.shown.set(self.edit_to_show());
        // Sound and joined videos (#70): the edit's pictures, each at its
        // pace (#64) and from every video it holds, with its sound mixed.
        self.sound_previewed();
        match Playback::open_edit(self.history.edit(), &self.shown, cx) {
            Ok(playback) => {
                if !at.is_zero() {
                    playback.player().seek(at);
                }
                self.playback = Some(playback);
            }
            Err(e) => {
                log::warn!("{e}");
                self.error = Some(e.to_string());
            }
        }
    }
}

impl EventEmitter<EditorEvent> for EditorView {}

impl EditorView {
    pub fn new(
        settings: Entity<SettingsStore>,
        files: LibraryFiles,
        cx: &mut Context<Self>,
    ) -> Self {
        let asked = asked(cx);
        let seek = cx.new(|_| SliderState::new().min(0.).max(1.).step(0.001));
        let subscriptions = [
            cx.observe(&asked, |this, asked, cx| this.take_asked(&asked, cx)),
            cx.subscribe(&seek, |this, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                this.seeking = matches!(event, SliderEvent::Change(_));
                if let Some(player) = this.player() {
                    let length = player.facts().length;
                    player.seek(length.mul_f32(value.end().clamp(0., 1.)));
                }
                cx.notify();
            }),
            // A window closed on an open editor must leave nothing behind.
            cx.on_release(|this, cx| this.shut(cx)),
        ];
        let mut view = Self {
            focus: cx.focus_handle(),
            settings,
            files,
            open: None,
            wants_focus: false,
            opened: 0,
            seek,
            seeking: false,
            _subscriptions: subscriptions,
            sliders: pace::Sliders::new(cx),
            colours: colours::Panel::new(cx),
            texts: text::Controls::new(cx),
        };
        #[cfg(test)]
        zoom::note_editor(cx);
        view.take_asked(&asked, cx);
        view
    }

    fn take_asked(&mut self, asked: &Entity<Asked>, cx: &mut Context<Self>) {
        if let Some(video) = asked.update(cx, |asked, _| asked.0.take()) {
            self.open(video, cx);
        }
    }

    fn player(&self) -> Option<&recorder_media::Player> {
        let playback = self.open.as_ref()?.playback.as_ref()?;
        Some(playback.player())
    }

    /// Starts an edit of `video` in place of the current one.
    fn open(&mut self, video: PathBuf, cx: &mut Context<Self>) {
        self.shut(cx);
        self.opened += 1;
        let title = video
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (length, error) = match read_length(&video) {
            Ok(length) => (length, None),
            Err(e) => {
                log::warn!("{e}");
                (Duration::ZERO, Some(e))
            }
        };
        let untouched = Edit::of(&video, length);
        let draft = self.files.drafts.of(&video, length);
        let mut open = Open {
            drafting: drafts::Drafting::of(&untouched, draft),
            pacing: pace::Pacing::of(&video),
            exporting: export_panel::Exporting::default(),
            shown: ShownEdit::new(untouched.clone()),
            zoom: None,
            blur: blur::Tool::default(),
            // Transitions (#71).
            transitions: None,
            sound: sound::Tool::default(),
            texting: text::Texting::default(),
            // Vertical 9:16 (#67).
            vertical: None,
            history: History::new(untouched),
            video,
            title,
            error,
            playback: None,
            runs: Vec::new(),
            chosen: BTreeSet::new(),
            job: None,
            said: None,
        };
        if open.error.is_none() {
            open.preview(Duration::ZERO, cx);
        }
        self.open = Some(open);
        self.seeking = false;
        self.wants_focus = true;
        cx.notify();
    }

    /// Lets go of the video, if one is open: its export in the making and
    /// its preview.
    fn shut(&mut self, cx: &mut App) {
        let Some(open) = self.open.take() else {
            return;
        };
        open.keep_draft(&self.files);
        // Dropping the job cancels it.
        drop(open.job);
        if let Some(playback) = open.playback {
            playback.close(cx);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        self.shut(cx);
        cx.emit(EditorEvent::Closed);
        cx.notify();
    }

    /// Carries out what a key or a click asked for. This is the one way
    /// anything is done in the editor.
    pub fn ask(&mut self, request: Request, cx: &mut Context<Self>) {
        cx.notify();
        if self.asked_a_question(request, cx) {
            return;
        }
        // Blur (#69).
        self.blur_yields_to(request);
        // One sheet beside the picture at a time.
        if let Some(sheet) = Beside::of(request) {
            self.one_sheet_beside(sheet);
        }
        // Text (#65).
        if self.ask_of_text(request, cx) {
            return;
        }
        // Colours (#68).
        if self.asked_of_colours(request, cx) {
            return;
        }
        let Some(open) = &mut self.open else {
            return;
        };
        match request {
            Request::Split => {
                let at = open.cut_here().as_secs_f64();
                return self.change(|history| history.change(|edit| _ = edit.split(at)), cx);
            }
            Request::Delete => {
                // Blur (#69): a chosen chip goes before any part.
                if let Some(place) = open.blur.chosen.take() {
                    return self.change(
                        |history| history.change(|edit| _ = edit.delete_blur(place)),
                        cx,
                    );
                }
                let places: Vec<usize> = open.chosen.iter().copied().collect();
                return self.change(
                    |history| history.change(|edit| _ = edit.delete(&places)),
                    cx,
                );
            }
            Request::Undo => return self.change(History::undo, cx),
            Request::Redo => return self.change(History::redo, cx),
            Request::StepBack => {
                // Out of the zoom sheet first (#66), then out of the speed
                // sheet (#64), then out of the choice.
                // Blur (#69): and before either, out of drawing a box and
                // out of the choice of a chip.
                // Vertical 9:16 (#67): out of its sheet with the others.
                if !self.blur_steps_back(cx)
                    && !self.sound_steps_back(cx)
                    && !self.zoom_steps_back(cx)
                    // Then out of the transitions sheet (#71).
                    && !self.transitions_step_back(cx)
                    && !self.vertical_steps_back(cx)
                    && let Some(open) = &mut self.open
                {
                    open.step_back();
                }
                return;
            }
            // Speed, reverse and hold (#64).
            Request::SpeedSheet
            | Request::Speed(_)
            | Request::Reverse
            | Request::Smooth(_)
            | Request::Hold
            | Request::HoldLength(_) => return self.pace(request, cx),
            // Zoom (#66).
            Request::ZoomSheet => return self.zoom_sheet(cx),
            Request::DrawZoom => return self.draw_zoom(cx),
            Request::ZoomBy(times) => return self.zoom_to(Some(edit::Area::times(times)), cx),
            Request::ZoomTo(area) => return self.zoom_to(Some(area), cx),
            Request::RemoveZoom => return self.zoom_to(None, cx),
            // Blur (#69).
            Request::DrawBlur => return self.draw_blur(cx),
            Request::BlurBox(area) => return self.blur_box(area, cx),
            Request::MoveBlur(place, to) => {
                return self.change(
                    |history| history.change(|edit| _ = edit.move_blur(place, to)),
                    cx,
                );
            }
            Request::TrimBlur(place, edge, to) => {
                return self.change(
                    |history| history.change(|edit| _ = edit.trim_blur(place, edge, to)),
                    cx,
                );
            }
            // Transitions (#71).
            Request::TransitionSheet => return self.transition_sheet(cx),
            Request::Transition(kind) => return self.transition_to(kind, cx),
            Request::TransitionLength(length) => return self.transition_lasting(length, cx),
            Request::TransitionOnAllCuts => return self.transition_on_all_cuts(cx),
            // Sound (#70).
            Request::SoundSheet
            | Request::SetLevel(..)
            | Request::LevelsAsVideo
            | Request::Fades(..)
            | Request::RemoveSound(_) => {
                self.sound_asked(request, None, cx);
                return;
            }
            // Vertical 9:16 (#67).
            Request::VerticalSheet => return self.vertical_sheet(cx),
            Request::Vertical(vertical) => return self.make_vertical(vertical, cx),
            _ => {}
        }
        let Some(playback) = &open.playback else {
            return;
        };
        let player = playback.player();
        let length = player.facts().length;
        // Play at the end starts over.
        let play = || {
            if player.ended() {
                player.seek(Duration::ZERO);
            }
            player.play();
        };
        match request {
            Request::PlayOrPause if player.is_playing() => player.pause(),
            Request::PlayOrPause | Request::Play => play(),
            Request::Pause => player.pause(),
            Request::Back(by) => player.seek(player.position().saturating_sub(by)),
            Request::Forward(by) => player.seek((player.position() + by).min(length)),
            Request::FrameBack => player.step(Direction::Back),
            Request::FrameForward => player.step(Direction::Forward),
            Request::ToStart => player.seek(Duration::ZERO),
            Request::ToEnd => player.seek(length),
            Request::Split
            | Request::Delete
            | Request::Undo
            | Request::Redo
            | Request::StepBack
            // Text (#65).
            | Request::Text => {}
            // Speed, reverse and hold (#64).
            Request::SpeedSheet
            | Request::Speed(_)
            | Request::Reverse
            | Request::Smooth(_)
            | Request::Hold
            | Request::HoldLength(_) => {}
            // Zoom (#66).
            Request::ZoomSheet
            | Request::ZoomBy(_)
            | Request::DrawZoom
            | Request::ZoomTo(_)
            | Request::RemoveZoom => {}
            // Blur (#69).
            Request::DrawBlur
            | Request::BlurBox(_)
            | Request::MoveBlur(..)
            | Request::TrimBlur(..) => {}
            // Colours (#68): carried out by `asked_of_colours`.
            Request::Colours
            | Request::SetColours(_)
            | Request::DragColours(_)
            | Request::ResetColours => {}
            // Transitions (#71).
            Request::TransitionSheet
            | Request::Transition(_)
            | Request::TransitionLength(_)
            | Request::TransitionOnAllCuts => {}
            // Sound (#70).
            Request::SoundSheet
            | Request::SetLevel(..)
            | Request::LevelsAsVideo
            | Request::Fades(..)
            | Request::RemoveSound(_) => {}
            // Vertical 9:16 (#67).
            Request::VerticalSheet | Request::Vertical(_) => {}
        }
    }

    /// Closes every sheet beside the picture but `keep`, which is opening
    /// or closing.
    fn one_sheet_beside(&mut self, keep: Beside) {
        if keep != Beside::Colours {
            self.colours.close();
        }
        let Some(open) = &mut self.open else {
            return;
        };
        if keep != Beside::Speed {
            open.close_speed_sheet();
        }
        if keep != Beside::Zoom {
            open.close_zoom_sheet();
        }
        if keep != Beside::Transitions {
            open.transitions = None;
        }
        if keep != Beside::Sound {
            open.close_sound_sheet();
        }
        if keep != Beside::Vertical {
            open.vertical = None;
        }
    }

    /// Changes the edit through its history. When that moved footage the
    /// preview opens again, paused on the picture the playhead was on, or
    /// on the next one kept if that one went.
    fn change(&mut self, change: impl FnOnce(&mut History) -> bool, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let before = open.history.edit().clone();
        let at = open.position().as_secs_f64();
        if !change(&mut open.history) {
            return;
        }
        let after = open.history.edit().clone();
        if after.parts.len() != before.parts.len() {
            // The places are those of other parts now.
            open.chosen.clear();
        }
        // Blur (#69): and so are those of other blurs.
        if after.blurs.len() != before.blurs.len() {
            open.blur.chosen = None;
        }
        open.said = None;
        // Text (#65).
        open.texted();
        if after.runs() != open.runs {
            // Joined videos (#70): a place is followed into the video it is
            // of.
            let to = after.moved_from(&before, at);
            open.preview(edit::time(to), cx);
        } else if open.sound_differs(&after) {
            // Sound (#70): the same pictures, heard another way. The
            // preview goes on as it was.
            let playing = open
                .playback
                .as_ref()
                .is_some_and(|playback| playback.player().is_playing());
            open.preview(edit::time(at), cx);
            if playing && let Some(playback) = &open.playback {
                playback.player().play();
            }
        } else if after != before {
            // Zoom (#66): the same footage, drawn another way.
            open.show();
        }
        self.save_soon(cx);
        cx.notify();
    }

    /// A click on a part card chooses that part alone, or lets go of it
    /// when it was the one chosen. With Ctrl or Shift held it joins or
    /// leaves the parts already chosen.
    fn choose(&mut self, place: usize, with_others: bool, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if with_others {
            if !open.chosen.remove(&place) {
                open.chosen.insert(place);
            }
        } else if open.chosen.len() == 1 && open.chosen.contains(&place) {
            open.chosen.clear();
        } else {
            open.chosen = BTreeSet::from([place]);
        }
        cx.notify();
    }

    /// Export was pressed: opens the export's options (#63,
    /// `export_panel`), which start it, or cancels the export being made.
    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if let Some(job) = &open.job {
            job.cancel();
            return;
        }
        self.choose_export(window, cx);
    }

    /// Looks at the export being made until it is done. The job's thread
    /// never wakes the window; the window looks.
    fn follow_the_job(&mut self, cx: &mut Context<Self>) {
        let opened = self.opened;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_EVERY).await;
                let going = this.update(cx, |this, cx| {
                    let Some(open) = this.open.as_mut().filter(|_| this.opened == opened) else {
                        return false;
                    };
                    let Some(job) = &open.job else {
                        return false;
                    };
                    cx.notify();
                    match job.take_result() {
                        Some(result) => {
                            open.job = None;
                            this.exported(result, cx);
                            false
                        }
                        None => true,
                    }
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn exported(&mut self, result: Result<Exported, String>, cx: &mut Context<Self>) {
        let said = match result {
            Ok(Exported::Whole { file, copied }) => {
                let how = if copied { "copied" } else { "encoded" };
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                log::info!("exported {name:?}, {how}");
                // What follows a written export is `export_panel`'s (#63).
                match self.export_written(&file, cx) {
                    Some(text) => Said::Saved(text),
                    None => return,
                }
            }
            Ok(Exported::Cancelled) => return,
            Err(e) => {
                log::warn!("an export could not be made: {e}");
                Said::Failed(format!("The export could not be made: {e}"))
            }
        };
        if let Some(open) = &mut self.open {
            open.said = Some(said);
        }
        cx.notify();
    }

    /// "Free up space" for the export, where the recordings folder is a
    /// cloud provider's (#47).
    fn free_up(&self, file: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.settings.read(cx).recordings_folder() else {
            return;
        };
        let (files, file) = (self.files.clone(), file.to_path_buf());
        cx.background_spawn(async move {
            crate::library::free_up_saved(&files, &root, &file);
        })
        .detach();
    }

    fn key_pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // While words are typed only Escape is the editor's (#65).
        if self.is_typing(window, cx) && keystroke.key != "escape" {
            return;
        }
        let modifiers = keystroke.modifiers;
        if modifiers.alt || modifiers.platform || modifiers.function {
            return;
        }
        // Export options (#63).
        if self.export_has_the_keys(keystroke.key.as_str(), cx) {
            return;
        }
        let Some(request) =
            keys::key_request(keystroke.key.as_str(), modifiers.control, modifiers.shift)
        else {
            return;
        };
        self.ask(request, cx);
        // Before the control that has the keyboard sees the key: Space
        // must not also press the button last clicked.
        cx.stop_propagation();
    }

    /// Brings the preview and the seek bar up to the preview's clock.
    fn follow_the_clock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(playback) = &mut open.playback else {
            return;
        };
        playback.follow_the_clock(window);
        if !self.seeking {
            let length = playback.player().facts().length.as_secs_f32();
            let at = open.position().as_secs_f32() / length.max(0.001);
            self.seek
                .update(cx, |seek, cx| seek.set_value(at.min(1.), window, cx));
        }
    }

    /// The parts in one row, each as wide as its share of the edit, with
    /// the playhead over them.
    fn parts(&self, open: &Open, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let edit = open.history.edit();
        let length = edit.length().max(0.001);
        let count = edit.parts.len();
        // Each part is as wide as the time it plays for (#64).
        let lengths = edit.lengths();
        let cards = edit.parts.iter().enumerate().map(|(place, part)| {
            let chosen = open.chosen.contains(&place);
            let text = pace::card_text(part, lengths[place]);
            // Zoom (#66).
            let zoomed = zoom::card_note(part);
            // Transitions (#71): said after it, in the same places.
            let zoomed = format!("{zoomed}{}", transitions::card_note(edit, place));
            // Sound and joined videos (#70).
            let zoomed = zoomed + &sound::card_note(edit, part);
            div()
                .id(part_id(place))
                .role(gpui_kit::Role::Button)
                .aria_label(format!("Part {} of {count}, {text}{zoomed}", place + 1))
                .aria_selected(chosen)
                .test_support()
                .w(relative((lengths[place] / length) as f32))
                .min_w(px(6.))
                .h_full()
                .overflow_hidden()
                .rounded_md()
                .border_2()
                .border_color(if chosen { theme.primary } else { theme.border })
                .bg(if chosen { theme.accent } else { theme.muted })
                .cursor_pointer()
                .p_1()
                .child(Label::new(text).text_xs())
                .children(
                    (!zoomed.is_empty())
                        .then(|| Label::new(zoomed.trim_start_matches(", ").to_string()).text_xs()),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    let modifiers = event.modifiers();
                    this.choose(place, modifiers.control || modifiers.shift, cx);
                }))
        });
        let at = (open.position().as_secs_f64() / length).clamp(0., 1.) as f32;
        div()
            .relative()
            .w_full()
            .h(px(64.))
            .child(
                h_flex()
                    .id(PARTS)
                    .test_support()
                    .size_full()
                    .gap_1()
                    .children(cards),
            )
            .child(
                div()
                    .id(PLAYHEAD)
                    .test_support()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(at))
                    .w(px(2.))
                    .bg(theme.danger),
            )
    }
}

/// How long `video` runs, read from the file.
fn read_length(video: &Path) -> Result<Duration, String> {
    let media = recorder_media::open(video).map_err(|e| e.to_string())?;
    let facts = media.facts();
    facts.picture.as_ref().ok_or(NO_PICTURE)?;
    Ok(facts.length)
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_the_clock(window, cx);
        self.follow_the_edit(window, cx);
        // Colours (#68).
        self.follow_the_colours(window, cx);
        // Sound (#70).
        self.sound_follows_the_edit(window, cx);
        if self.open.is_none() {
            return div().into_any_element();
        }
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        // Text (#65).
        self.ready_text_controls(window, cx);
        let open = self.open.as_ref().expect("checked above");
        let muted = cx.theme().muted_foreground;
        let ask = |request: Request| cx.listener(move |this, _, _, cx| this.ask(request, cx));
        let editable = open.error.is_none();

        let export_label = match &open.job {
            Some(job) => format!("Cancel ({}%)", job.percent()),
            None => "Export".to_string(),
        };
        let export_state = open.said.as_ref().map(|said| {
            let (text, colour) = match said {
                Said::Saved(text) => (text.clone(), cx.theme().success),
                Said::Failed(text) => (text.clone(), cx.theme().danger),
            };
            Label::new(text)
                .id(EXPORT_STATE)
                .text_sm()
                .text_color(colour)
        });
        let top_bar = h_flex()
            .gap_2()
            .p_2()
            .items_center()
            .child(
                Button::new(BACK)
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .accessibility_label("Back")
                    .on_click(cx.listener(|this, _, _, cx| this.leave(cx))),
            )
            .child(
                Label::new(format!("Edit {}", open.title))
                    .id(TITLE)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .children(export_state)
            .child(
                Button::new(UNDO)
                    .ghost()
                    .label("Undo")
                    .disabled(!open.history.can_undo())
                    .on_click(ask(Request::Undo)),
            )
            .child(
                Button::new(REDO)
                    .ghost()
                    .label("Redo")
                    .disabled(!open.history.can_redo())
                    .on_click(ask(Request::Redo)),
            )
            .child(
                Button::new(EXPORT)
                    .primary()
                    .label(export_label)
                    .disabled(!editable)
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            );

        let picture = open
            .playback
            .as_ref()
            .and_then(Playback::picture)
            .map(|picture| {
                img(picture)
                    .id(PICTURE)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .test_support()
            });
        let error = open.error.clone().map(|error| {
            div()
                .p_4()
                .child(Label::new(error).id(ERROR).text_color(cx.theme().danger))
        });
        let preview = div()
            .id(PREVIEW)
            .test_support()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded_md()
            .overflow_hidden()
            .bg(gpui_kit::black())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                // Zoom (#66): the end of a drag that drew an area.
                // Blur (#69): or a box.
                if this.zoom_took_the_click() | this.blur_took_the_click() {
                    return;
                }
                this.ask(Request::PlayOrPause, cx);
            }))
            .children(picture)
            .children(error);
        // Zoom (#66): an area drawn over the picture, and the sheet
        // beside it.
        let preview = self.zoom_over(preview, open, cx);
        // Blur (#69): a box drawn over the picture.
        let preview = self.blur_over(preview, open, cx);
        let preview = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(preview.min_w_0())
            .children(self.zoom_sheet_shown(open, cx))
            // The speed sheet opens beside the picture too (#64).
            .children(self.speed_sheet(open, cx))
            // Colours (#68).
            .children(self.colours_panel(cx))
            // Sound (#70).
            .children(self.sound_sheet_shown(open, cx))
            // Text (#65): the panel of the chosen text.
            .children(self.text_panel(open, cx));
        // Transitions (#71): its sheet, in the same place.
        let preview = preview.children(self.transition_sheet_shown(open, cx));
        // Vertical 9:16 (#67): its sheet, in the same place.
        let preview = preview.children(self.vertical_sheet_shown(open, cx));

        let playing = self.player().is_some_and(|player| player.is_playing());
        let (play_icon, play_name) = if playing {
            (IconName::Pause, "Pause")
        } else {
            (IconName::Play, "Play")
        };
        let time = format!(
            "{} / {}",
            time_text(open.position()),
            time_text(edit::time(open.history.edit().length()))
        );
        let transport = h_flex()
            .gap_3()
            .items_center()
            .child(
                Button::new(PLAY)
                    .ghost()
                    .icon(play_icon)
                    .accessibility_label(play_name)
                    .disabled(!editable)
                    .on_click(ask(Request::PlayOrPause)),
            )
            .child(Label::new(time).id(TIME).text_sm().text_color(muted))
            .child(
                div()
                    .flex_1()
                    .child(Slider::new(&self.seek).accessibility_label("Seek")),
            );

        // The tiles: one for each thing that can be done to the edit, in
        // as many rows as the window's width needs.
        let tiles = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new(SPLIT)
                    .icon(IconName::Scissors)
                    .label("Split")
                    .disabled(!editable)
                    .on_click(ask(Request::Split)),
            )
            .child(
                Button::new(DELETE)
                    .icon(IconName::Trash)
                    .label("Delete")
                    // One part always remains.
                    // Blur (#69): or a chosen chip goes.
                    .disabled(
                        // A chosen text can always go (#65).
                        !open.text_is_chosen()
                            && open.blur.chosen.is_none()
                            && (open.chosen.is_empty()
                                || open.chosen.len() >= open.history.edit().parts.len()),
                    )
                    .on_click(ask(Request::Delete)),
            )
            // Speed, reverse and hold (#64).
            .children(self.pace_tiles(open, cx))
            // Zoom (#66).
            .child(self.zoom_tile(open, cx))
            // Blur (#69).
            .child(self.blur_tile(open, cx))
            .children(self.blur_hint(open, cx))
            // Colours (#68).
            .child(self.colours_tile(editable, cx))
            // Sound and joined videos (#70).
            .child(self.sound_tile(open, cx))
            .child(self.add_media(open, cx))
            // Text (#65).
            .child(self.text_tile(editable, cx));
        // Transitions (#71).
        let tiles = tiles.child(self.transition_tile(open, cx));
        // Vertical 9:16 (#67).
        let tiles = tiles.child(self.vertical_tile(open, cx));
        let timeline = editable.then(|| self.parts(open, cx));
        // Blur (#69): the chips, in rows under the parts. A text's
        // (#65) are among them.
        let chips = editable.then(|| self.blur_chips(open, cx)).flatten();
        // Sound (#70): the added sounds' chips, under those.
        let sound_chips = editable.then(|| self.sound_chips(open, cx)).flatten();

        v_flex()
            .id(EDITOR)
            .test_support()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key_pressed))
            // Blur (#69): a chip that is dragged follows the pointer
            // wherever it goes.
            .on_mouse_move(cx.listener(Self::blur_pointer_moved))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::blur_pointer_let_go))
            // A chip of a text being dragged (#65).
            .on_mouse_move(cx.listener(Self::text_dragged))
            .on_mouse_up(gpui_kit::MouseButton::Left, cx.listener(Self::text_dropped))
            .absolute()
            .inset_0()
            // Nothing under the editor is hovered, clicked or scrolled.
            .occlude()
            .bg(cx.theme().background)
            .child(top_bar)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .px_4()
                    .pb_4()
                    .child(preview)
                    .child(transport)
                    .child(tiles)
                    .children(timeline)
                    .children(chips)
                    .children(sound_chips),
            )
            .children(self.question(cx))
            // Export options (#63).
            .children(self.export_panel(cx))
            .into_any_element()
    }
}
