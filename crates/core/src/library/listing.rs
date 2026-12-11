//! What a library page shows: the items under a filter, the counts beside
//! each filter, which items are new, and the rows of cards under their day
//! headings.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::{Facts, Item, Kind, title};

/// The least width of a card and the space between two, in pixels.
const CARD_WIDTH: f32 = 240.;
const CARD_GAP: f32 = 12.;

/// How many cards fit side by side in `width` pixels.
pub fn columns(width: f32) -> usize {
    (((width + CARD_GAP) / (CARD_WIDTH + CARD_GAP)) as usize).max(1)
}

/// Which kinds of item are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    All,
    Videos,
    Screenshots,
}

impl Show {
    fn takes(self, kind: Kind) -> bool {
        match self {
            Self::All => true,
            Self::Videos => kind.is_video(),
            Self::Screenshots => !kind.is_video(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Filter {
    pub show: Show,
    /// Only this game's folder. `None` shows every folder.
    pub group: Option<String>,
    /// What the search box holds (#44), as typed. See [`Filter::finds`].
    pub search: String,
}

impl Filter {
    /// Whether the search lets `item` through: every word typed is in the
    /// item's title, its game or its match id, whatever the case. An empty
    /// search finds everything.
    pub fn finds(&self, item: &Item) -> bool {
        let fields = [
            Some(&item.title),
            item.group.as_ref(),
            item.match_id.as_ref(),
        ];
        let fields: Vec<String> = fields
            .into_iter()
            .flatten()
            .map(|f| f.to_lowercase())
            .collect();
        let words = self.search.split_whitespace().map(str::to_lowercase);
        words
            .into_iter()
            .all(|word| fields.iter().any(|field| field.contains(&word)))
    }
}

/// How many items each choice of [`Show`] would list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    pub all: usize,
    pub videos: usize,
    pub screenshots: usize,
}

/// The heading an item is listed under, by how long ago it was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Heading {
    Today,
    Yesterday,
    /// Under 7 days ago.
    ThisWeek,
    /// Under 30 days ago.
    ThisMonth,
    Older,
}

impl Heading {
    pub fn of(made: SystemTime, now: SystemTime, zone: &TimeZone) -> Self {
        let date = |time: SystemTime| {
            let time = Timestamp::try_from(time).unwrap_or(Timestamp::UNIX_EPOCH);
            zone.to_datetime(time).date()
        };
        let today = date(now);
        let ago = now.duration_since(made).unwrap_or_default();
        const DAY: Duration = Duration::from_secs(24 * 60 * 60);
        if date(made) >= today {
            Self::Today
        } else if today
            .yesterday()
            .is_ok_and(|yesterday| date(made) == yesterday)
        {
            Self::Yesterday
        } else if ago < 7 * DAY {
            Self::ThisWeek
        } else if ago < 30 * DAY {
            Self::ThisMonth
        } else {
            Self::Older
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::ThisWeek => "This week",
            Self::ThisMonth => "This month",
            Self::Older => "Older",
        }
    }
}

/// One row of the page, from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Heading(Heading),
    /// The places in [`Listing::items`] of the cards side by side. All are
    /// under the heading above.
    Cards(Vec<usize>),
}

/// The library as a page shows it. It outlives each scan, so it knows what
/// arrived since the last one.
#[derive(Debug, Default)]
pub struct Listing {
    /// Newest first.
    items: Vec<Item>,
    filter: Filter,
    /// False until the first scan has been taken in.
    scanned: bool,
    new: HashSet<PathBuf>,
}

impl Listing {
    /// Takes in a scan's items, as [`super::Index::list`] returns them.
    /// Items not seen by the scan before are new, except on the first
    /// scan. A filter on a folder that no longer holds anything resets.
    pub fn scanned(&mut self, items: Vec<Item>) {
        if self.scanned {
            let known: HashSet<&PathBuf> = self.items.iter().map(|item| &item.path).collect();
            let arrived: Vec<PathBuf> = items
                .iter()
                .filter(|item| !known.contains(&item.path))
                .map(|item| item.path.clone())
                .collect();
            self.new.extend(arrived);
        }
        self.new
            .retain(|path| items.iter().any(|item| &item.path == path));
        self.items = items;
        self.scanned = true;
        if let Some(group) = &self.filter.group
            && !self
                .items
                .iter()
                .any(|item| item.group.as_ref() == Some(group))
        {
            self.filter.group = None;
        }
    }

    /// The page was opened again: nothing is new any more.
    pub fn opened(&mut self) {
        self.new.clear();
    }

    /// True once the first scan has been taken in. Until then an empty
    /// listing means "not known yet", not "nothing there".
    pub fn is_scanned(&self) -> bool {
        self.scanned
    }

    /// Every item, newest first, whatever the filter.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn is_new(&self, item: &Item) -> bool {
        self.new.contains(&item.path)
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    pub fn show(&mut self, show: Show) {
        self.filter.show = show;
    }

    /// Shows one game's folder, or every folder with `None`.
    pub fn show_group(&mut self, group: Option<String>) {
        self.filter.group = group;
    }

    /// Shows only what the text of the search box finds (#44), within the
    /// kinds and the folder shown.
    pub fn search(&mut self, text: &str) {
        self.filter.search = text.to_string();
    }

    /// Puts what was read from one item's file on its card, so that a
    /// card's length does not wait for the next scan.
    pub fn remembered(&mut self, key: &str, facts: Facts) {
        if let Some(item) = self.items.iter_mut().find(|item| item.key() == key) {
            item.facts = Some(facts);
        }
    }

    /// Shows the item at `path` as kept or not, ahead of the next scan.
    pub fn set_kept(&mut self, path: &Path, kept: bool) {
        if let Some(item) = self.items.iter_mut().find(|item| item.path == path) {
            item.kept = kept;
        }
    }

    /// The item at `from` was renamed to `to` by the app: it is the same
    /// item under its new title, not one that arrived.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        if let Some(item) = self.items.iter_mut().find(|item| item.path == from) {
            item.path = to.to_path_buf();
            item.title = title(to);
        }
        if self.new.remove(from) {
            self.new.insert(to.to_path_buf());
        }
    }

    /// The counts beside All, Videos and Screenshots, in the folder shown
    /// and of what the search finds.
    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for item in self.in_group() {
            counts.all += 1;
            if item.kind.is_video() {
                counts.videos += 1;
            } else {
                counts.screenshots += 1;
            }
        }
        counts
    }

    /// Each game's folder with how many of the kinds shown it holds, in
    /// the order of the alphabet. A folder is listed even when the kinds
    /// shown leave it empty, so the menu does not change under the pointer.
    pub fn groups(&self) -> Vec<(String, usize)> {
        let mut groups: BTreeMap<(String, &str), usize> = BTreeMap::new();
        for item in &self.items {
            if let Some(group) = &item.group {
                let shown = self.filter.show.takes(item.kind) && self.filter.finds(item);
                *groups.entry((group.to_lowercase(), group)).or_default() += usize::from(shown);
            }
        }
        groups
            .into_iter()
            .map(|((_, group), count)| (group.to_string(), count))
            .collect()
    }

    /// How many of the kinds shown there are in every folder together: the
    /// count beside "All folders".
    pub fn count_in_all_folders(&self) -> usize {
        let shown = |item: &&Item| self.filter.show.takes(item.kind) && self.filter.finds(item);
        self.items.iter().filter(shown).count()
    }

    fn in_group(&self) -> impl Iterator<Item = &Item> {
        let group = self.filter.group.as_ref();
        self.items
            .iter()
            .filter(move |item| group.is_none() || item.group.as_ref() == group)
            .filter(|item| self.filter.finds(item))
    }

    /// The places in [`Self::items`] of the items the filter lets through,
    /// newest first.
    pub fn shown(&self) -> Vec<usize> {
        let filter = &self.filter;
        let takes = |item: &Item| {
            filter.show.takes(item.kind)
                && (filter.group.is_none() || item.group == filter.group)
                && filter.finds(item)
        };
        let places = self.items.iter().enumerate();
        places
            .filter(|(_, item)| takes(item))
            .map(|(place, _)| place)
            .collect()
    }

    /// The page from the top: each heading that has items, then its cards
    /// `columns` to a row. A row never holds cards of two headings.
    pub fn rows(&self, columns: usize, now: SystemTime, zone: &TimeZone) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut under = None;
        for place in self.shown() {
            let heading = Heading::of(self.items[place].modified, now, zone);
            if under != Some(heading) {
                under = Some(heading);
                rows.push(Row::Heading(heading));
                rows.push(Row::Cards(Vec::new()));
            }
            match rows.last_mut() {
                Some(Row::Cards(cards)) if cards.len() < columns.max(1) => cards.push(place),
                _ => rows.push(Row::Cards(vec![place])),
            }
        }
        rows
    }

    // Cloud folders (#47).
    /// The online-only item at `path` was downloaded: its content is here,
    /// ahead of the next scan.
    pub fn downloaded(&mut self, path: &Path) {
        if let Some(item) = self.items.iter_mut().find(|item| item.path == path) {
            item.presence = crate::cloud::Presence::Here;
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::DateTime;

    use super::*;

    /// A Thursday evening, in a zone two hours ahead of UTC.
    const NOW: &str = "2026-12-10T21:00:00";

    fn zone() -> TimeZone {
        TimeZone::fixed(jiff::tz::offset(2))
    }

    /// The moment a clock in the test's zone shows `local`.
    fn at(local: &str) -> SystemTime {
        let local: DateTime = local.parse().unwrap();
        let since_1970 = zone().to_timestamp(local).unwrap().as_millisecond();
        SystemTime::UNIX_EPOCH + Duration::from_millis(since_1970 as u64)
    }

    fn item(path: &str, made: &str) -> Item {
        let path = PathBuf::from(path);
        let picture = path.extension().unwrap() == "png";
        let mut folders = path.parent().unwrap().iter();
        Item {
            kind: if picture {
                Kind::Screenshot
            } else {
                Kind::Recording
            },
            group: folders.next().map(|g| g.to_string_lossy().into_owned()),
            title: path.file_stem().unwrap().to_string_lossy().into_owned(),
            modified: at(made),
            size: 1,
            facts: None,
            made_by_the_app: false,
            kept: false,
            match_id: None,
            presence: crate::cloud::Presence::Here,
            path,
        }
    }

    /// A listing that has taken in `items`, sorted newest first as the
    /// index returns them.
    fn listing(mut items: Vec<Item>) -> Listing {
        items.sort_by_key(|item| std::cmp::Reverse(item.modified));
        let mut listing = Listing::default();
        listing.scanned(items);
        listing
    }

    fn heading(made: &str) -> Heading {
        Heading::of(at(made), at(NOW), &zone())
    }

    /// The rows with each card's title in place of its place.
    fn page(listing: &Listing, columns: usize) -> Vec<String> {
        let rows = listing.rows(columns, at(NOW), &zone());
        let titles = |cards: &Vec<usize>| {
            let title = |place: &usize| listing.items()[*place].title.clone();
            cards.iter().map(title).collect::<Vec<_>>().join(" ")
        };
        rows.iter()
            .map(|row| match row {
                Row::Heading(heading) => format!("# {}", heading.label()),
                Row::Cards(cards) => titles(cards),
            })
            .collect()
    }

    #[test]
    fn headings_go_by_the_local_day_then_by_days_passed() {
        assert_eq!(heading("2026-12-10T20:59:00"), Heading::Today);
        assert_eq!(heading("2026-12-10T00:00:00"), Heading::Today);
        assert_eq!(heading("2026-12-09T23:59:59"), Heading::Yesterday);
        assert_eq!(heading("2026-12-09T00:00:00"), Heading::Yesterday);
        assert_eq!(heading("2026-12-08T23:59:59"), Heading::ThisWeek);
        assert_eq!(heading("2026-12-03T21:00:01"), Heading::ThisWeek);
        assert_eq!(heading("2026-12-03T21:00:00"), Heading::ThisMonth);
        assert_eq!(heading("2026-11-10T21:00:01"), Heading::ThisMonth);
        assert_eq!(heading("2026-11-10T21:00:00"), Heading::Older);
        assert_eq!(heading("2019-01-01T00:00:00"), Heading::Older);
    }

    #[test]
    fn a_file_from_the_future_is_listed_under_today() {
        assert_eq!(heading("2026-12-12T08:00:00"), Heading::Today);
    }

    #[test]
    fn the_day_is_the_zone_s_day_not_utc_s() {
        // 01:00 local on the 10th is still the 9th in UTC.
        let made = at("2026-12-10T01:00:00");

        assert_eq!(Heading::of(made, at(NOW), &zone()), Heading::Today);
        assert_eq!(
            Heading::of(made, at(NOW), &TimeZone::UTC),
            Heading::Yesterday
        );
    }

    #[test]
    fn rows_run_newest_first_under_their_headings_and_never_mix_two() {
        let listing = listing(vec![
            item("Deadlock/a.mp4", "2026-12-10T20:00:00"),
            item("Deadlock/b.mp4", "2026-12-10T19:00:00"),
            item("Deadlock/c.mp4", "2026-12-10T18:00:00"),
            item("Deadlock/d.mp4", "2026-12-09T18:00:00"),
            item("Deadlock/e.mp4", "2026-12-01T18:00:00"),
            item("Deadlock/f.mp4", "2026-11-30T18:00:00"),
            item("Deadlock/g.mp4", "2025-01-01T18:00:00"),
        ]);

        assert_eq!(
            page(&listing, 2),
            [
                "# Today",
                "a b",
                "c",
                "# Yesterday",
                "d",
                "# This month",
                "e f",
                "# Older",
                "g"
            ]
        );
    }

    #[test]
    fn an_item_the_app_renamed_is_the_same_item_and_not_a_new_one() {
        let mut listing = listing(vec![item("Deadlock/a.mp4", "2026-12-10T20:00:00")]);
        let arrived = item("Deadlock/b 2026-12-10 20-30-00.mp4", "2026-12-10T20:30:00");
        listing.scanned(vec![arrived.clone(), listing.items()[0].clone()]);
        assert!(listing.is_new(&arrived));
        let renamed = Path::new("Deadlock/ace 2026-12-10 20-30-00.mp4");

        listing.renamed(&arrived.path, renamed);
        listing.set_kept(renamed, true);

        let shown = &listing.items()[0];
        assert_eq!((shown.title.as_str(), shown.kept), ("ace", true));
        assert!(listing.is_new(shown));
        // The scan that follows finds nothing it did not know.
        let mut rescanned = listing.items().to_vec();
        rescanned[1].kept = false;
        listing.opened();
        listing.scanned(rescanned);
        assert!(!listing.is_new(&listing.items()[0]));
    }

    #[test]
    fn an_empty_listing_has_no_rows() {
        assert_eq!(page(&listing(vec![]), 3), [] as [&str; 0]);
    }

    #[test]
    fn cards_are_at_least_240_wide_with_12_between() {
        assert_eq!(columns(100.), 1);
        assert_eq!(columns(491.), 1);
        assert_eq!(columns(492.), 2);
        assert_eq!(columns(743.), 2);
        assert_eq!(columns(744.), 3);
    }

    fn mixed() -> Listing {
        listing(vec![
            item("Deadlock/a.mp4", "2026-12-10T20:00:00"),
            item("Deadlock/b.png", "2026-12-10T19:00:00"),
            item("Hades II/c.mp4", "2026-12-10T18:00:00"),
            item("Hades II/d.mp4", "2026-12-10T17:00:00"),
            item("loose.png", "2026-12-10T16:00:00"),
        ])
    }

    #[test]
    fn the_bar_counts_all_videos_and_screenshots() {
        let mut listing = mixed();
        let all = Counts {
            all: 5,
            videos: 3,
            screenshots: 2,
        };
        assert_eq!(listing.counts(), all);

        // The counts do not move when one of them is chosen.
        listing.show(Show::Videos);

        assert_eq!(listing.counts(), all);
        assert_eq!(page(&listing, 4), ["# Today", "a c d"]);

        listing.show(Show::Screenshots);

        assert_eq!(page(&listing, 4), ["# Today", "b loose"]);
    }

    #[test]
    fn the_menu_lists_each_game_with_its_count_in_alphabetical_order() {
        let mut listing = mixed();
        let games = |listing: &Listing| {
            let pair = |(game, count): (String, usize)| format!("{game} {count}");
            listing.groups().into_iter().map(pair).collect::<Vec<_>>()
        };

        assert_eq!(games(&listing), ["Deadlock 2", "Hades II 2"]);
        assert_eq!(listing.count_in_all_folders(), 5);

        listing.show(Show::Screenshots);

        assert_eq!(games(&listing), ["Deadlock 1", "Hades II 0"]);
        assert_eq!(listing.count_in_all_folders(), 2);
    }

    #[test]
    fn choosing_a_game_narrows_the_list_and_the_bar_s_counts() {
        let mut listing = mixed();

        listing.show_group(Some("Deadlock".into()));

        assert_eq!(page(&listing, 4), ["# Today", "a b"]);
        assert_eq!(
            listing.counts(),
            Counts {
                all: 2,
                videos: 1,
                screenshots: 1
            }
        );

        listing.show(Show::Videos);

        assert_eq!(page(&listing, 4), ["# Today", "a"]);
    }

    #[test]
    fn a_filter_whose_folder_vanished_resets_to_every_folder() {
        let mut listing = mixed();
        listing.show(Show::Videos);
        listing.show_group(Some("Hades II".into()));

        let without_hades = mixed()
            .items()
            .iter()
            .filter(|item| item.group.as_deref() != Some("Hades II"))
            .cloned()
            .collect();
        listing.scanned(without_hades);

        assert_eq!(listing.filter().group, None);
        // The kinds shown are not the folder's business.
        assert_eq!(listing.filter().show, Show::Videos);
        assert_eq!(page(&listing, 4), ["# Today", "a"]);
    }

    #[test]
    fn items_that_arrive_after_the_first_scan_are_new_until_the_page_is_opened_again() {
        let mut listing = mixed();
        let news = |listing: &Listing| {
            let new = |item: &&Item| listing.is_new(item);
            let title = |item: &Item| item.title.clone();
            listing
                .items()
                .iter()
                .filter(new)
                .map(title)
                .collect::<Vec<_>>()
        };
        assert_eq!(news(&listing), [] as [&str; 0], "nothing is new at first");

        let mut items = listing.items().to_vec();
        items.insert(0, item("Deadlock/just-saved.mp4", "2026-12-10T20:30:00"));
        listing.scanned(items.clone());

        assert_eq!(news(&listing), ["just-saved"]);

        // Another scan does not wear the mark off.
        listing.scanned(items);

        assert_eq!(news(&listing), ["just-saved"]);

        listing.opened();

        assert_eq!(news(&listing), [] as [&str; 0]);
    }

    #[test]
    fn nothing_is_known_until_the_first_scan() {
        let mut listing = Listing::default();
        assert!(!listing.is_scanned());

        listing.scanned(vec![]);

        assert!(listing.is_scanned());
    }

    #[test]
    fn a_length_read_for_a_card_shows_without_another_scan() {
        let mut listing = mixed();
        let key = listing.items()[0].key();
        let facts = Facts {
            length: Some(Duration::from_secs(65)),
            picture: None,
        };

        listing.remembered(&key, facts);

        assert_eq!(listing.items()[0].length(), Some(Duration::from_secs(65)));
        assert_eq!(listing.items()[1].length(), None);
    }

    // #44: the search.

    /// Three games' items, two of them recordings of a match.
    fn searched() -> Listing {
        let of_match = |path: &str, made: &str, title: &str, id: &str| Item {
            title: title.into(),
            match_id: Some(id.into()),
            ..item(path, made)
        };
        listing(vec![
            of_match(
                "Deadlock/81038409.mp4",
                "2026-12-10T20:00:00",
                "Deadlock",
                "81038409",
            ),
            of_match(
                "Deadlock/the pentakill.mp4",
                "2026-12-10T19:00:00",
                "the pentakill",
                "81040000",
            ),
            item("Hades II/first run.mp4", "2026-12-10T18:00:00"),
            item("Hades II/shot.png", "2026-12-10T17:00:00"),
            item("loose.mp4", "2026-12-10T16:00:00"),
        ])
    }

    fn found(listing: &mut Listing, text: &str) -> Vec<String> {
        listing.search(text);
        let title = |place: usize| listing.items()[place].title.clone();
        listing.shown().into_iter().map(title).collect()
    }

    #[test]
    fn a_search_finds_items_by_title_game_and_match_id() {
        let mut listing = searched();

        assert_eq!(found(&mut listing, "penta"), ["the pentakill"]);
        assert_eq!(found(&mut listing, "hades"), ["first run", "shot"]);
        assert_eq!(found(&mut listing, "81038409"), ["Deadlock"]);
        // Part of an id is enough, as the user types it.
        assert_eq!(found(&mut listing, "810"), ["Deadlock", "the pentakill"]);
        assert_eq!(found(&mut listing, "no such thing"), [] as [&str; 0]);
    }

    #[test]
    fn a_search_ignores_case_and_the_space_around_it() {
        let mut listing = searched();

        assert_eq!(found(&mut listing, "  PENTAkill "), ["the pentakill"]);
        assert_eq!(found(&mut listing, "   ").len(), 5);
        assert_eq!(found(&mut listing, "").len(), 5);
    }

    #[test]
    fn every_word_of_a_search_must_be_found_in_any_of_the_three() {
        let mut listing = searched();

        // The game and a match id, the game and a title.
        assert_eq!(found(&mut listing, "deadlock 8104"), ["the pentakill"]);
        assert_eq!(found(&mut listing, "run hades"), ["first run"]);
        assert_eq!(found(&mut listing, "hades penta"), [] as [&str; 0]);
    }

    #[test]
    fn a_search_narrows_within_the_kinds_and_the_game_shown_and_the_counts_follow() {
        let mut listing = searched();
        listing.search("hades");

        assert_eq!(
            listing.counts(),
            Counts {
                all: 2,
                videos: 1,
                screenshots: 1
            }
        );
        assert_eq!(listing.count_in_all_folders(), 2);
        // Every game stays in the menu, with what the search finds in it.
        assert_eq!(
            listing.groups(),
            [("Deadlock".to_string(), 0), ("Hades II".to_string(), 2)]
        );

        listing.show(Show::Videos);

        assert_eq!(page(&listing, 4), ["# Today", "first run"]);

        listing.show_group(Some("Deadlock".into()));

        assert_eq!(page(&listing, 4), [] as [&str; 0]);
    }

    #[test]
    fn a_search_outlives_a_scan() {
        let mut listing = searched();
        listing.search("penta");

        listing.scanned(searched().items().to_vec());

        assert_eq!(listing.filter().search, "penta");
        assert_eq!(page(&listing, 4), ["# Today", "the pentakill"]);
    }

    // Cloud folders (#47).

    #[test]
    fn a_downloaded_item_is_here_ahead_of_the_next_scan() {
        let online = Item {
            presence: crate::cloud::Presence::OnlineOnly,
            ..item("Deadlock/a.mp4", "2026-12-10T20:00:00")
        };
        let mut listing = listing(vec![online]);
        assert!(listing.items()[0].is_online_only());

        listing.downloaded(Path::new("Deadlock/a.mp4"));

        assert!(!listing.items()[0].is_online_only());
    }
}
