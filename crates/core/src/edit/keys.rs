//! What each key asks of the editor.
//!
//! The window turns a key press into a [`Request`] with [`key_request`]
//! and carries it out on the edit and its preview. A button asks for the
//! same thing with the same request.

use std::time::Duration;

use super::Area;
use super::blur::Edge as BlurEdge;
use super::colours::Colours;
// Transitions (#71).
use super::sound::Level as SoundLevel;
use super::transition::Kind;
use super::vertical::Vertical as VerticalForm;

/// How far the arrow keys move the playhead.
pub const JUMP: Duration = Duration::from_secs(1);
/// How far they move it with Shift held.
pub const SHORT_JUMP: Duration = Duration::from_millis(100);

/// Something asked of the editor by a key or a click.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// Play the preview if it is paused, pause it if it plays.
    PlayOrPause,
    Play,
    Pause,
    Back(Duration),
    Forward(Duration),
    /// One frame back, and pause.
    FrameBack,
    /// One frame forward, and pause.
    FrameForward,
    ToStart,
    ToEnd,
    /// Cut at the playhead.
    Split,
    /// Remove the chosen parts.
    Delete,
    Undo,
    Redo,
    /// Step back: out of what is open, then out of the choice of parts.
    /// It never leaves the editor.
    StepBack,

    // Speed, reverse and hold (#64). None of these has a key.
    /// Open the speed sheet, or shut it.
    SpeedSheet,
    /// Play the chosen parts, or with none chosen every part, at this
    /// many times the speed they were recorded at.
    Speed(f64),
    /// Play the chosen parts backwards, or forwards again.
    Reverse,
    /// Ease the chosen parts' speed into their neighbours', or stop.
    Smooth(bool),
    /// Add a hold of the picture at the playhead.
    Hold,
    /// Make the chosen hold stay this many seconds.
    HoldLength(f64),
    // ---- Zoom (#66) ----
    /// Open the zoom sheet, or close it when it is open.
    ZoomSheet,
    /// Zoom the chosen parts, or with none chosen the playing one, into
    /// the middle of the picture, this many times.
    ZoomBy(f64),
    /// Start drawing the area to zoom into over the picture, or stop.
    DrawZoom,
    /// Zoom the same parts into the area that was drawn.
    ZoomTo(Area),
    /// Show all of the picture in the same parts again.
    RemoveZoom,

    // ---- Blur (#69) ----
    /// Start drawing a box to blur over the picture, or stop.
    DrawBlur,
    /// Blur the box that was drawn, from the playhead on.
    BlurBox(Area),
    /// Move the blur at this place among the blurs so that it starts at
    /// this time in the edit, in seconds.
    MoveBlur(usize, f64),
    /// Move one edge of the blur at this place to this time in the edit,
    /// in seconds.
    TrimBlur(usize, BlurEdge, f64),
    // Colours (#68).
    /// Open the colours panel, or shut it.
    Colours,
    /// Give the chosen parts, or with none chosen the whole video, these
    /// colours.
    SetColours(Colours),
    /// The same while a slider is being dragged: the whole drag is one
    /// undo step.
    DragColours(Colours),
    /// Take the colours of the chosen parts, or of the whole video, back.
    ResetColours,

    // ---- Transitions (#71) ----
    /// Open the transitions sheet, or close it when it is open.
    TransitionSheet,
    /// Give the cut nearest the playhead a transition of this kind, or
    /// with `None` take its transition away.
    Transition(Option<Kind>),
    /// Make that cut's transition last this many seconds.
    TransitionLength(f64),
    /// Give every cut what that cut has.
    TransitionOnAllCuts,

    // ---- Sound (#70) ----
    /// Open the sound sheet, or close it when it is open.
    SoundSheet,
    /// Set the level of the recorded sound track at this place, for the
    /// chosen parts or, with none chosen, for the video.
    SetLevel(usize, SoundLevel),
    /// Give the chosen parts the video's levels again.
    LevelsAsVideo,
    /// Fade the whole edit in and out over these many seconds.
    Fades(f64, f64),
    /// Remove the added sound at this place among the added sounds.
    RemoveSound(usize),
    // ---- Text (#65) ----
    /// Add a text at the playhead.
    Text,
    // ---- Vertical 9:16 (#67) ----
    /// Open the 9:16 sheet, or close it when it is open.
    VerticalSheet,
    /// Make the edit vertical this way, or with `None` not vertical.
    Vertical(Option<VerticalForm>),
}

/// What a key asks for. `key` is the key's name as GPUI gives it (`space`,
/// `left`, `,`), with whether Ctrl and Shift are held. A key the editor
/// does not use is `None`.
pub fn key_request(key: &str, control: bool, shift: bool) -> Option<Request> {
    use Request::*;
    if control {
        return match (key, shift) {
            ("z", false) => Some(Undo),
            ("z", true) | ("y", false) => Some(Redo),
            ("b", false) => Some(Split),
            _ => None,
        };
    }
    let jump = if shift { SHORT_JUMP } else { JUMP };
    Some(match key {
        "space" => PlayOrPause,
        "k" => Pause,
        "l" => Play,
        "left" => Back(jump),
        "right" => Forward(jump),
        "," => FrameBack,
        "." => FrameForward,
        "home" => ToStart,
        "end" => ToEnd,
        "s" => Split,
        "delete" | "backspace" => Delete,
        "escape" => StepBack,
        // Colours (#68).
        "c" => Colours,
        // Text (#65).
        "t" => Text,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_asks_for_one_thing() {
        let plain = [
            ("space", Request::PlayOrPause),
            ("k", Request::Pause),
            ("l", Request::Play),
            ("left", Request::Back(Duration::from_secs(1))),
            ("right", Request::Forward(Duration::from_secs(1))),
            (",", Request::FrameBack),
            (".", Request::FrameForward),
            ("home", Request::ToStart),
            ("end", Request::ToEnd),
            ("s", Request::Split),
            ("delete", Request::Delete),
            ("backspace", Request::Delete),
            ("escape", Request::StepBack),
            // Colours (#68).
            ("c", Request::Colours),
        ];
        for (key, request) in plain {
            assert_eq!(key_request(key, false, false), Some(request), "{key}");
        }
        let tenth = Duration::from_millis(100);
        assert_eq!(key_request("left", false, true), Some(Request::Back(tenth)));
        assert_eq!(
            key_request("right", false, true),
            Some(Request::Forward(tenth))
        );
    }

    #[test]
    fn control_keys_undo_redo_and_split() {
        assert_eq!(key_request("z", true, false), Some(Request::Undo));
        assert_eq!(key_request("z", true, true), Some(Request::Redo));
        assert_eq!(key_request("y", true, false), Some(Request::Redo));
        assert_eq!(key_request("b", true, false), Some(Request::Split));
    }

    #[test]
    fn other_keys_ask_for_nothing() {
        assert_eq!(key_request("q", false, false), None);
        assert_eq!(key_request("s", true, false), None);
        assert_eq!(key_request("f5", false, false), None);
    }

    // ---- Text (#65) ----

    #[test]
    fn t_adds_a_text() {
        assert_eq!(key_request("t", false, false), Some(Request::Text));
        assert_eq!(key_request("t", true, false), None);
    }
}
