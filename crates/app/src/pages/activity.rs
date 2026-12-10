//! The activity page: what the recorder did, newest first and live, and
//! the button that saves a report to the Desktop.

use std::path::PathBuf;
use std::time::SystemTime;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Subscription, Window};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use recorder_core::activity::{Entry, Level, Recent};
use recorder_core::report::ReportSource;

/// The name on the page's tab.
pub const PAGE: &str = "Activity";
/// The element id of the list of entries. An entry's message is the
/// element at its place in the list, counted from the newest at 0.
pub const ENTRIES: &str = "activity-entries";
/// The element id of the text shown while there are no entries.
pub const NO_ACTIVITY: &str = "no-activity";
/// The element id of the "Save a report" button.
pub const SAVE_REPORT: &str = "save-report";
/// The element id of the line that says how the last save went.
pub const REPORT_OUTCOME: &str = "report-outcome";

/// What a report is made from, where it goes, and how the last one went.
/// It lives outside the window, so a save finishes with the window closed.
pub struct Report {
    pub source: ReportSource,
    /// The Desktop. `None` if the system has none.
    pub folder: Option<PathBuf>,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    NotSaved,
    Saving,
    /// The zip's file name.
    Saved(String),
    Failed(String),
}

impl Report {
    pub fn new(source: ReportSource, folder: Option<PathBuf>) -> Self {
        Self {
            source,
            folder,
            outcome: Outcome::NotSaved,
        }
    }

    /// Writes the report on a background thread and records the outcome.
    fn save(report: &Entity<Self>, cx: &mut App) {
        let (source, folder) = {
            let report = report.read(cx);
            if report.outcome == Outcome::Saving {
                return;
            }
            (report.source.clone(), report.folder.clone())
        };
        let saving = cx.background_spawn(async move {
            let folder = folder.ok_or("This computer has no Desktop folder.")?;
            let path = source
                .save(&folder, SystemTime::now())
                .map_err(|e| format!("The report could not be saved: {e}"))?;
            let name = path.file_name().unwrap_or_default();
            Ok(name.to_string_lossy().into_owned())
        });
        let report = report.clone();
        report.update(cx, |report, cx| {
            report.outcome = Outcome::Saving;
            cx.notify();
        });
        cx.spawn(async move |cx| {
            let outcome = match saving.await {
                Ok(name) => {
                    log::info!("saved a report to the Desktop");
                    Outcome::Saved(name)
                }
                Err(message) => {
                    let message: String = message;
                    log::warn!("could not save a report");
                    Outcome::Failed(message)
                }
            };
            report.update(cx, |report, cx| {
                report.outcome = outcome;
                cx.notify();
            });
        })
        .detach();
    }
}

pub struct ActivityPage {
    activity: Entity<Recent>,
    report: Entity<Report>,
    _changed: [Subscription; 2],
}

impl ActivityPage {
    pub fn new(activity: Entity<Recent>, report: Entity<Report>, cx: &mut Context<Self>) -> Self {
        let _changed = [
            cx.observe(&activity, |_, _, cx| cx.notify()),
            cx.observe(&report, |_, _, cx| cx.notify()),
        ];
        Self {
            activity,
            report,
            _changed,
        }
    }

    fn entry(&self, index: usize, entry: &Entry, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (level, colour) = match entry.level {
            Level::Info => ("Info", theme.muted_foreground),
            Level::Warning => ("Warning", theme.warning),
            Level::Error => ("Error", theme.danger),
        };
        h_flex()
            .items_start()
            .gap_2()
            .child(
                Label::new(time_of_day(entry.time))
                    .id(("activity-time", index))
                    .text_sm()
                    .text_color(theme.muted_foreground),
            )
            .child(
                Label::new(level)
                    .id(("activity-level", index))
                    .text_sm()
                    .text_color(colour),
            )
            .child(
                Label::new(entry.message.clone())
                    .id(index)
                    .text_sm()
                    .flex_1(),
            )
    }
}

/// The local time of day, with the date unless it is today.
fn time_of_day(time: SystemTime) -> String {
    let Ok(time) = Timestamp::try_from(time) else {
        return String::new();
    };
    let here = TimeZone::system();
    let time = here.to_datetime(time);
    let format = if time.date() == here.to_datetime(Timestamp::now()).date() {
        "%H:%M:%S"
    } else {
        "%b %-d %H:%M:%S"
    };
    time.strftime(format).to_string()
}

impl Render for ActivityPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outcome = self.report.read(cx).outcome.clone();
        let (outcome_text, failed) = match &outcome {
            Outcome::NotSaved => (
                "A report holds the activity and your settings, with the paths to your \
                 files removed. Send it when you ask for help."
                    .to_string(),
                false,
            ),
            Outcome::Saving => ("Saving the report…".to_string(), false),
            Outcome::Saved(name) => (format!("Saved {name} to the Desktop."), false),
            Outcome::Failed(message) => (message.clone(), true),
        };
        let outcome_colour = if failed {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        let report = self.report.clone();

        let activity = self.activity.read(cx);
        let entries = v_flex().id(ENTRIES).gap_1().children(
            activity
                .entries()
                .rev()
                .enumerate()
                .map(|(index, entry)| self.entry(index, entry, cx)),
        );
        let nothing_yet = (activity.entries().len() == 0).then(|| {
            Label::new("Nothing has happened yet.")
                .id(NO_ACTIVITY)
                .text_sm()
                .text_color(cx.theme().muted_foreground)
        });

        v_flex()
            .size_full()
            .gap_4()
            .p_6()
            .child(
                v_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        Button::new(SAVE_REPORT)
                            .label("Save a report")
                            .primary()
                            .loading(outcome == Outcome::Saving)
                            .on_click(move |_, _, cx| Report::save(&report, cx)),
                    )
                    .child(
                        Label::new(outcome_text)
                            .id(REPORT_OUTCOME)
                            .text_sm()
                            .text_color(outcome_colour),
                    ),
            )
            .children(nothing_yet)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(entries),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn todays_entries_show_the_time_and_older_ones_the_date_too() {
        let today = time_of_day(SystemTime::now());
        // Two days back is another date in every time zone.
        let earlier = time_of_day(SystemTime::now() - Duration::from_secs(2 * 86_400));

        assert_eq!(today.len(), "14:03:22".len(), "{today}");
        assert!(earlier.len() > today.len(), "{earlier}");
        assert!(earlier.ends_with(|c: char| c.is_ascii_digit()), "{earlier}");
    }
}
