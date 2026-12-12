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

/// The pieces `edit` plays, as the videos they are of (#70): each
/// video's parts that follow each other in the edit together, in order.
pub fn video_pieces(edit: &Edit) -> Vec<VideoPieces> {
    let videos = edit.video_runs().into_iter();
    videos
        .map(|video| (video.file, video.runs.iter().map(piece).collect()))
        .collect()
}

/// One run as the piece the media crate plays.
pub(crate) fn piece(run: &Run) -> Piece {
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// The core times a run in seconds, the media crate a piece in
    /// durations. The same maths is written in both (neither crate may use
    /// the other), so they are held to the same answers here.
    #[test]
    fn a_piece_plays_its_file_at_the_times_the_core_s_run_says() {
        let eased = |source: f64, length: f64, from: f64, to: f64| Run {
            at: 0.0,
            length,
            source,
            until: source + (from + to) / 2.0 * length,
            way: Way::Forward { from, to },
        };
        let runs = [
            eased(2.0, 4.0, 1.0, 1.0),
            eased(2.0, 4.0, 0.5, 2.0),
            eased(0.0, 3.0, 4.0, 0.25),
            eased(10.0, 1.5, 1.0, 3.0),
        ];
        for run in runs {
            let piece = piece(&run);
            for step in 0..=20 {
                let time = run.length * f64::from(step) / 20.0;
                let core = run.source_at(time);
                let media = piece.source_at(Duration::from_secs_f64(time)).as_secs_f64();
                assert!(
                    (core - media).abs() < 1e-3,
                    "{run:?} at {time}: {core} and {media}"
                );

                let back = piece.time_of(Duration::from_secs_f64(core)).as_secs_f64();
                let core_back = run.time_of(core);
                assert!(
                    (back - core_back).abs() < 1e-3,
                    "{run:?} from {core}: {core_back} and {back}"
                );
            }
        }
    }
}
