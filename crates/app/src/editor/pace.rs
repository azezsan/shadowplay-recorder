//! Speed, reverse and hold in the editor: the Speed and Hold tiles and
//! the speed sheet that opens beside the picture.
//!
//! The rules are the core's (`recorder_core::edit::pace`). What is here
//! shows them and passes on what was asked:
//!
//! - **Speed** opens the sheet: six speeds as buttons and a slider from a
//!   quarter to four times, for the chosen parts or, with none chosen,
//!   for the whole video. With parts chosen the sheet also has "Play
//!   backwards" and "Smooth speed change". A drag of the slider is one
//!   undo step.
//! - **Hold** adds a hold at the playhead, chooses it and opens the sheet,
//!   which for a hold has the slider of how long it stays.
//! - A part's card says how it plays, and is as wide as the time it plays
//!   for.
//!
//! Escape shuts the sheet before it lets go of the chosen parts.

use gpui_kit::AnyElement;
use gpui_kit::component::switch::Switch;

use super::*;
use recorder_core::edit::Part;
use recorder_core::edit::pace::{
    FASTEST, LONGEST_HOLD, NORMAL, PRESETS, SHORTEST_HOLD, SLOWEST, longest_reverse,
};

/// Element ids of what the tiles and the sheet show.
pub const SPEED: &str = "editor-speed";
pub const HOLD: &str = "editor-hold";
pub const SHEET: &str = "editor-speed-sheet";
/// What the sheet changes: "The whole video", "1 part", "A hold".
pub const SHEET_FOR: &str = "editor-speed-for";
/// The speed the sheet shows: `2×`.
pub const SPEED_VALUE: &str = "editor-speed-value";
/// The area the speed slider is in.
pub const SPEED_SLIDER: &str = "editor-speed-slider";
pub const REVERSE: &str = "editor-reverse";
pub const SMOOTH: &str = "editor-smooth";
/// How long the chosen hold stays: `2.0 s`.
pub const HOLD_LENGTH: &str = "editor-hold-length";
/// The area the hold's slider is in.
pub const HOLD_SLIDER: &str = "editor-hold-slider";
/// Why what was asked was not done.
pub const PACE_SAID: &str = "editor-pace-said";

/// The button for the speed at `place` in the core's `PRESETS`.
pub fn preset_id(place: usize) -> ElementId {
    ("editor-speed-preset", place).into()
}

const HOLD_NOT_HERE: &str = "A hold cannot be added here.";

/// What the editor keeps about speed, reverse and hold for the video that
/// is open.
pub(super) struct Pacing {
    /// The speed sheet is open.
    sheet: bool,
    /// Why the last thing asked was not done.
    said: Option<String>,
    /// The longest part of this video, in seconds, that can be played
    /// backwards.
    longest_reverse: f64,
}

impl Pacing {
    pub(super) fn of(video: &Path) -> Self {
        let picture = recorder_media::open(video)
            .ok()
            .and_then(|media| media.facts().picture.clone());
        let longest = picture.map_or(f64::MAX, |picture| {
            longest_reverse(
                picture.width,
                picture.height,
                picture.frame_rate.per_second(),
            )
        });
        Self {
            sheet: false,
            said: None,
            longest_reverse: longest,
        }
    }
}

/// The sheet's two sliders.
pub(super) struct Sliders {
    speed: Entity<SliderState>,
    hold: Entity<SliderState>,
    /// A slider is being dragged: what it asks for goes on from what it
    /// asked for last, as one undo step, and it must not follow the edit.
    dragging: bool,
    /// The speed and the hold's length the sliders were last brought up
    /// to. They follow the edit when it differs from this, and not at
    /// every draw: a slider that has just been pressed is drawn once
    /// before the edit hears of it.
    followed: Option<(Option<f64>, Option<f64>)>,
    _subscriptions: [Subscription; 2],
}

impl Sliders {
    pub(super) fn new(cx: &mut Context<EditorView>) -> Self {
        let slider = |from: f64, to: f64, step: f32| {
            SliderState::new()
                .min(from as f32)
                .max(to as f32)
                .step(step)
        };
        let speed = cx.new(|_| slider(SLOWEST, FASTEST, 0.05).default_value(NORMAL as f32));
        let hold = cx.new(|_| slider(SHORTEST_HOLD, LONGEST_HOLD, 0.1));
        let dragged = |request: fn(f64) -> Request| {
            move |this: &mut EditorView, _, event: &SliderEvent, cx: &mut Context<EditorView>| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                // The slider's steps, without what a float adds to them.
                let value = (f64::from(value.end()) * 100.0).round() / 100.0;
                this.ask(request(value), cx);
                this.sliders.dragging = matches!(event, SliderEvent::Change(_));
                if !this.sliders.dragging {
                    // Let go: the sliders say what the edit took.
                    this.sliders.followed = None;
                }
            }
        };
        let subscriptions = [
            cx.subscribe(&speed, dragged(Request::Speed)),
            cx.subscribe(&hold, dragged(Request::HoldLength)),
        ];
        Self {
            speed,
            hold,
            dragging: false,
            followed: None,
            _subscriptions: subscriptions,
        }
    }
}

/// A speed as the sheet and the cards write it: `2×`, `0.25×`.
pub fn speed_text(speed: f64) -> String {
    let text = format!("{speed:.2}");
    format!("{}×", text.trim_end_matches('0').trim_end_matches('.'))
}

/// What a part's card says: how long it plays for and, unless it plays as
/// it was recorded, how.
pub(super) fn card_text(part: &Part, length: f64) -> String {
    let mut text = time_text(edit::time(length));
    if part.is_hold() {
        return text + " · hold";
    }
    if part.speed != NORMAL {
        text += &format!(" · {}", speed_text(part.speed));
    }
    if part.reversed {
        text += " · backwards";
    }
    text
}

impl Open {
    /// Closes the speed sheet: another sheet takes its place.
    pub(super) fn close_speed_sheet(&mut self) {
        self.pacing.sheet = false;
        self.pacing.said = None;
    }

    /// Escape: out of the sheet, then out of the choice of parts.
    pub(super) fn step_back(&mut self) {
        if std::mem::take(&mut self.pacing.sheet) {
            self.pacing.said = None;
        } else {
            self.chosen.clear();
        }
    }

    /// The chosen parts' places, in order.
    fn places(&self) -> Vec<usize> {
        self.chosen.iter().copied().collect()
    }

    /// The parts the sheet changes: the chosen ones, or with none chosen
    /// all of them.
    fn paced(&self) -> impl Iterator<Item = &Part> {
        let parts = self.history.edit().parts.iter().enumerate();
        parts
            .filter(|(place, _)| self.chosen.is_empty() || self.chosen.contains(place))
            .map(|(_, part)| part)
    }

    /// The hold the sheet changes: the one part chosen, if it is a hold.
    fn chosen_hold(&self) -> Option<(usize, &Part)> {
        let place = *self.chosen.first().filter(|_| self.chosen.len() == 1)?;
        let part = self.history.edit().parts.get(place)?;
        part.is_hold().then_some((place, part))
    }
}

impl EditorView {
    /// Carries out a request about speed, reverse or hold.
    pub(super) fn pace(&mut self, request: Request, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if request == Request::SpeedSheet {
            open.pacing.sheet = !open.pacing.sheet;
            open.pacing.said = None;
            self.one_sheet(cx);
            return;
        }
        let chosen = open.chosen.clone();
        let places = open.places();
        let before = open.history.edit().clone();
        let here = open.cut_here().as_secs_f64();
        let playhead = open.position().as_secs_f64();
        let longest = open.pacing.longest_reverse;
        let mut said = None;
        if request == Request::Reverse && before.too_long_to_reverse(&places, longest) {
            said = Some(format!(
                "A part longer than {} cannot be played backwards.",
                time_text(edit::time(longest))
            ));
        }
        let apply = move |edit: &mut Edit| {
            _ = match request {
                Request::Speed(speed) => edit.set_speed(&places, speed),
                Request::Reverse => edit.reverse(&places, longest),
                Request::Smooth(smooth) => edit.set_smooth(&places, smooth),
                Request::Hold => edit.hold(here),
                Request::HoldLength(seconds) => match places[..] {
                    [place] => edit.set_hold(place, seconds),
                    _ => false,
                },
                _ => false,
            }
        };
        let goes_on = self.sliders.dragging;
        self.change(
            |history| match goes_on {
                true => history.change_on(apply),
                false => history.change(apply),
            },
            cx,
        );
        let Some(open) = &mut self.open else {
            return;
        };
        let after = open.history.edit();
        if *after == before {
            if request == Request::Hold {
                said = Some(HOLD_NOT_HERE.to_string());
            }
            open.pacing.said = said;
            return;
        }
        open.pacing.said = said;
        if request != Request::Hold {
            // The parts are where they were: the same ones stay chosen,
            // and the playhead stays as far through its part.
            open.chosen = chosen;
            let to = edit::time(after.time_kept(&before, playhead));
            if let Some(playback) = &open.playback {
                playback.player().seek(to);
            }
            return;
        }
        // The new hold is chosen and the playhead is where it starts, with
        // the sheet open on how long it stays.
        let added = |place: &usize| {
            after.parts[*place].is_hold() && before.parts.get(*place) != Some(&after.parts[*place])
        };
        if let Some(place) = (0..after.parts.len()).find(added) {
            let starts = edit::time(after.starts()[place]);
            open.chosen = BTreeSet::from([place]);
            open.pacing.sheet = true;
            if let Some(playback) = &open.playback {
                playback.player().seek(starts);
            }
            self.one_sheet(cx);
        }
    }

    /// One sheet is beside the picture at a time: the zoom sheet (#66),
    /// the colours panel (#68) and the transitions sheet (#71) close when
    /// the speed sheet has opened.
    fn one_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut().filter(|open| open.pacing.sheet) else {
            return;
        };
        open.transitions = None;
        self.colours.close();
        if self.open.as_ref().is_some_and(|open| open.zoom.is_some()) {
            self.zoom_sheet(cx);
        }
    }

    /// Brings the sheet's sliders up to the edit, unless one is in hand.
    pub(super) fn follow_the_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_ref().filter(|open| open.pacing.sheet) else {
            return;
        };
        if self.sliders.dragging {
            return;
        }
        let speed = open
            .paced()
            .find(|part| !part.is_hold())
            .map(|part| part.speed);
        let hold = open.chosen_hold().map(|(_, part)| part.hold);
        if self.sliders.followed == Some((speed, hold)) {
            return;
        }
        self.sliders.followed = Some((speed, hold));
        if let Some(speed) = speed {
            self.sliders
                .speed
                .update(cx, |slider, cx| slider.set_value(speed as f32, window, cx));
        }
        if let Some(hold) = hold {
            self.sliders
                .hold
                .update(cx, |slider, cx| slider.set_value(hold as f32, window, cx));
        }
    }

    /// The Speed and Hold tiles.
    pub(super) fn pace_tiles(&self, open: &Open, cx: &Context<Self>) -> [Button; 2] {
        let editable = open.error.is_none();
        let ask = |request: Request| cx.listener(move |this, _, _, cx| this.ask(request, cx));
        [
            Button::new(SPEED)
                .icon(IconName::Gauge)
                .label("Speed")
                .disabled(!editable)
                .on_click(ask(Request::SpeedSheet)),
            Button::new(HOLD)
                .icon(IconName::Pause)
                .label("Hold")
                .disabled(!editable)
                .on_click(ask(Request::Hold)),
        ]
    }

    /// The speed sheet, when it is open.
    pub(super) fn speed_sheet(&self, open: &Open, cx: &Context<Self>) -> Option<AnyElement> {
        if !open.pacing.sheet || open.error.is_some() {
            return None;
        }
        let theme = cx.theme();
        let ask = |request: Request| cx.listener(move |this, _, _, cx| this.ask(request, cx));
        let hold = open.chosen_hold();
        let playing: Vec<&Part> = open.paced().filter(|part| !part.is_hold()).collect();
        let whom = match (hold.is_some(), open.chosen.len()) {
            (true, _) => "A hold".to_string(),
            (_, 0) => "The whole video".to_string(),
            (_, 1) => "1 part".to_string(),
            (_, count) => format!("{count} parts"),
        };
        let mut sheet = v_flex()
            .id(SHEET)
            .test_support()
            .flex_none()
            .w(px(280.))
            .gap_3()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            // A click in the sheet is not a click on the picture.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Label::new("Speed").flex_1())
                    .child(
                        Label::new(whom)
                            .id(SHEET_FOR)
                            .text_sm()
                            .text_color(theme.muted_foreground),
                    ),
            );
        if let Some((_, part)) = hold {
            sheet = sheet
                .child(
                    h_flex()
                        .gap_2()
                        .child(Label::new("Stays for").text_sm().flex_1())
                        .child(
                            Label::new(format!("{:.1} s", part.hold))
                                .id(HOLD_LENGTH)
                                .text_sm(),
                        ),
                )
                .child(div().id(HOLD_SLIDER).test_support().child(
                    Slider::new(&self.sliders.hold).accessibility_label("How long it stays"),
                ));
        } else if let Some(first) = playing.first() {
            let speed = first.speed;
            let presets = PRESETS.iter().enumerate().map(|(place, preset)| {
                let button = Button::new(preset_id(place))
                    .label(speed_text(*preset))
                    .compact()
                    .on_click(ask(Request::Speed(*preset)));
                match *preset == speed {
                    true => button.primary(),
                    false => button,
                }
            });
            sheet =
                sheet
                    .child(h_flex().gap_1().flex_wrap().children(presets))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().id(SPEED_SLIDER).test_support().flex_1().child(
                                Slider::new(&self.sliders.speed).accessibility_label("Speed"),
                            ))
                            // As wide as its widest, so that the slider does not
                            // move under the pointer that drags it.
                            .child(
                                h_flex()
                                    .flex_none()
                                    .w(px(44.))
                                    .justify_end()
                                    .child(Label::new(speed_text(speed)).id(SPEED_VALUE).text_sm()),
                            ),
                    );
            // What only a chosen part has: a direction, and neighbours
            // to ease into.
            if !open.chosen.is_empty() {
                let reversed = playing.iter().all(|part| part.reversed);
                let smooth = playing.iter().all(|part| part.smooth);
                sheet = sheet
                    .child(
                        Switch::new(REVERSE)
                            .label("Play backwards")
                            .checked(reversed)
                            .on_change(cx.listener(|this, _: &bool, _, cx| {
                                this.ask(Request::Reverse, cx);
                            })),
                    )
                    .child(
                        Switch::new(SMOOTH)
                            .label("Smooth speed change")
                            .checked(smooth)
                            .on_change(cx.listener(|this, smooth: &bool, _, cx| {
                                this.ask(Request::Smooth(*smooth), cx);
                            })),
                    );
            }
        }
        let said = open.pacing.said.clone().map(|said| {
            Label::new(said)
                .id(PACE_SAID)
                .text_sm()
                .text_color(theme.danger)
        });
        Some(sheet.children(said).into_any_element())
    }
}
