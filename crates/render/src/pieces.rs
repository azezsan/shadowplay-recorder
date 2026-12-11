//! An edit's runs as the pieces the media crate decodes.
//!
//! The core says which moment of the source plays when
//! (`recorder_core::edit::pace`), and the media crate decodes pieces of a
//! file each at its own pace (`recorder_media::PacedDecoder`). Neither
//! knows the other, so this is where the one becomes the other: for the
//! frames of an edit, for an export's sound and for the editor's preview.

use recorder_core::edit::pace::{Run, Way};
use recorder_core::edit::{self, Edit};
use recorder_media::{Pace, Piece, VideoPieces};

/// The pieces `edit` plays, in order.
pub fn pieces(edit: &Edit) -> Vec<Piece> {
    edit.runs().iter().map(piece).collect()
}

/// The pieces `edit` plays, as the videos they are of (#70): each
/// video's parts that follow each other in the edit together, in order.
pub fn video_pieces(edit: &Edit) -> Vec<VideoPieces> {
    let videos = edit.video_runs().into_iter();
    videos
        .map(|video| (video.file, video.runs.iter().map(piece).collect()))
        .collect()
}

/// One run as the piece the media crate plays.
pub fn piece(run: &Run) -> Piece {
    let (from, to) = (edit::time(run.source), edit::time(run.until));
    Piece {
        source: from.min(to)..from.max(to),
        length: edit::time(run.length),
        pace: match run.way {
            Way::Forward { from, to } => Pace::Forward { from, to },
            Way::Backward { .. } => Pace::Backward,
            Way::Hold => Pace::Hold,
        },
    }
}
