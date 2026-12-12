//! The temporary links the index remembers (#58): which part of which
//! video has a link on Streamable, and until when.
//!
//! # The table
//!
//! One row per part of a video that was uploaded for a link.
//!
//! | Column     | Holds                                                   |
//! | ---------- | ------------------------------------------------------- |
//! | `path`     | The video's full path, spelt as the items' rows are.    |
//! | `start`    | Where the part starts, in milliseconds.                 |
//! | `end`      | Where it ends.                                          |
//! | `size`     | The video's size in bytes when it was uploaded.         |
//! | `modified` | Its modified time then, in milliseconds since 1970.     |
//! | `link`     | The link.                                               |
//! | `expires`  | When the link stops working, in milliseconds since 1970.|
//!
//! A link is only ever given back for the file it was made from: `size`
//! and `modified` must still be the file's. A row that has expired is
//! deleted when the next link is kept. A link is not a secret the app
//! guards, but whoever has it can watch the video, so it is held here and
//! nowhere else: not in the settings, the log or the report.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use rusqlite::{OptionalExtension, params};

use super::super::millis;
use super::{Index, row_path};
use crate::share::Cut;
use crate::share::link::Link;

/// The table, as an entry of the index's migrations.
pub(super) const TABLE: &str = "CREATE TABLE links (
        path TEXT NOT NULL,
        start INTEGER NOT NULL,
        end INTEGER NOT NULL,
        size INTEGER NOT NULL,
        modified INTEGER NOT NULL,
        link TEXT NOT NULL,
        expires INTEGER NOT NULL,
        PRIMARY KEY (path, start, end)
    )";

/// The size and the modified time that say which file a link was made
/// from.
fn file_now(video: &Path) -> Option<(i64, i64)> {
    let facts = fs::metadata(video).ok()?;
    let modified = facts.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    Some((facts.len() as i64, millis(modified)))
}

fn part(cut: Cut) -> (i64, i64) {
    (cut.start.as_millis() as i64, cut.end.as_millis() as i64)
}

impl Index {
    /// Remembers that `cut` of `video` has `link`, in place of any link
    /// that part had. Links that expired before `now` are forgotten.
    pub fn keep_link(&mut self, video: &Path, cut: Cut, link: &Link, now: SystemTime) {
        let Some((size, modified)) = file_now(video) else {
            return;
        };
        let (start, end) = part(cut);
        let kept = self
            .db
            .execute("DELETE FROM links WHERE expires <= ?1", [millis(now)])
            .and_then(|_| {
                self.db.execute(
                    "INSERT OR REPLACE INTO links
                     (path, start, end, size, modified, link, expires)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        row_path(video),
                        start,
                        end,
                        size,
                        modified,
                        link.address,
                        millis(link.expires)
                    ],
                )
            });
        if let Err(e) = kept {
            log::warn!("the library's index could not be written: {e}");
        }
    }

    /// The link `cut` of `video` has, if it still works at `now` and the
    /// video is the file it was made from.
    pub fn link(&self, video: &Path, cut: Cut, now: SystemTime) -> Option<Link> {
        let (size, modified) = file_now(video)?;
        let (start, end) = part(cut);
        let (address, expires): (String, i64) = self
            .db
            .query_row(
                "SELECT link, expires FROM links
                 WHERE path = ?1 AND start = ?2 AND end = ?3 AND size = ?4 AND modified = ?5",
                params![row_path(video), start, end, size, modified],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .ok()??;
        let expires = SystemTime::UNIX_EPOCH + Duration::from_millis(expires.max(0) as u64);
        let link = Link { address, expires };
        link.left(now).is_some().then_some(link)
    }

    /// The links of the file at `from` go with it to `to`.
    pub(super) fn links_moved(&mut self, from: &Path, to: &Path) {
        let moved = self.db.execute(
            "UPDATE OR REPLACE links SET path = ?2 WHERE path = ?1",
            params![row_path(from), row_path(to)],
        );
        if let Err(e) = moved {
            log::warn!("the library's index could not be written: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;
    use crate::share::link::GOOD_FOR;

    const LINK: &str = "https://streamable.com/ab12cd";

    fn cut(start: u64, end: u64) -> Cut {
        Cut {
            start: Duration::from_secs(start),
            end: Duration::from_secs(end),
        }
    }

    fn video(folder: &TempDir, name: &str) -> PathBuf {
        let file = folder.path().join(name);
        fs::write(&file, b"a video").unwrap();
        file
    }

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
    }

    #[test]
    fn a_part_s_link_is_given_back_until_it_expires() {
        let folder = TempDir::new().unwrap();
        let video = video(&folder, "a.mp4");
        let mut index = Index::in_memory();
        let link = Link::made(LINK.into(), now());

        assert_eq!(index.link(&video, cut(5, 65), now()), None);
        index.keep_link(&video, cut(5, 65), &link, now());

        assert_eq!(index.link(&video, cut(5, 65), now()), Some(link.clone()));
        let nearly = now() + GOOD_FOR - Duration::from_secs(1);
        assert_eq!(index.link(&video, cut(5, 65), nearly), Some(link));
        assert_eq!(index.link(&video, cut(5, 65), now() + GOOD_FOR), None);
    }

    #[test]
    fn another_part_or_another_video_has_no_link() {
        let folder = TempDir::new().unwrap();
        let (a, b) = (video(&folder, "a.mp4"), video(&folder, "b.mp4"));
        let mut index = Index::in_memory();
        index.keep_link(&a, cut(5, 65), &Link::made(LINK.into(), now()), now());

        assert_eq!(index.link(&a, cut(5, 64), now()), None);
        assert_eq!(index.link(&a, cut(0, 65), now()), None);
        assert_eq!(index.link(&b, cut(5, 65), now()), None);
    }

    #[test]
    fn a_video_that_changed_since_the_upload_has_no_link() {
        let folder = TempDir::new().unwrap();
        let video = video(&folder, "a.mp4");
        let mut index = Index::in_memory();
        index.keep_link(&video, cut(5, 65), &Link::made(LINK.into(), now()), now());

        fs::write(&video, b"another video under the same name").unwrap();
        assert_eq!(index.link(&video, cut(5, 65), now()), None);

        fs::remove_file(&video).unwrap();
        assert_eq!(index.link(&video, cut(5, 65), now()), None);
    }

    #[test]
    fn a_new_link_takes_the_place_of_the_part_s_old_one() {
        let folder = TempDir::new().unwrap();
        let video = video(&folder, "a.mp4");
        let mut index = Index::in_memory();
        let later = now() + Duration::from_secs(3600);
        let new = Link::made("https://streamable.com/zz99".into(), later);
        index.keep_link(&video, cut(5, 65), &Link::made(LINK.into(), now()), now());
        index.keep_link(&video, cut(5, 65), &new, later);

        assert_eq!(index.link(&video, cut(5, 65), later), Some(new));
    }

    #[test]
    fn links_are_kept_across_launches_and_expired_ones_are_dropped() {
        let folder = TempDir::new().unwrap();
        let (a, b) = (video(&folder, "a.mp4"), video(&folder, "b.mp4"));
        let file = folder.path().join("data").join("library.db");
        let link = Link::made(LINK.into(), now());
        Index::open(&file).keep_link(&a, cut(5, 65), &link, now());

        let mut index = Index::open(&file);
        assert_eq!(index.link(&a, cut(5, 65), now()), Some(link));

        // Keeping a link three days on forgets the one that ran out.
        let later = now() + GOOD_FOR + GOOD_FOR / 2;
        index.keep_link(&b, cut(0, 9), &Link::made(LINK.into(), later), later);
        let rows: i64 = index
            .db
            .query_row("SELECT COUNT(*) FROM links", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn a_renamed_video_keeps_its_link() {
        let folder = TempDir::new().unwrap();
        let from = video(&folder, "a.mp4");
        let to = folder.path().join("best round.mp4");
        let mut index = Index::in_memory();
        let link = Link::made(LINK.into(), now());
        index.keep_link(&from, cut(5, 65), &link, now());

        fs::rename(&from, &to).unwrap();
        index.moved(&from, &to);

        assert_eq!(index.link(&to, cut(5, 65), now()), Some(link));
    }
}
