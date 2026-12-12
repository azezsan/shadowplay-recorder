//! Text in the editor (#65): the Text tile, the chips on the timeline and
//! the panel beside the preview.
//!
//! - What a text is and every rule about it are the core's
//!   (`recorder_core::edit::text`). Here a click, a key or a drag becomes
//!   one change of the edit, through [`EditorView::change`], so undo,
//!   redo and the draft follow by themselves.
//! - The Text tile (or T) adds a text at the playhead, chooses it and
//!   puts the keyboard in its words. While words are typed the editor's
//!   keys are the field's; Escape and Enter give them back.
//! - A chip on the timeline is one text. It sits in blur's chip area
//!   (#69), in a row the core packs for both kinds (`edit::chips`). A
//!   press chooses it, a drag of its middle moves it and a drag of an
//!   edge trims it. Delete removes the chosen text. One chip is chosen at
//!   a time, a text's or a blur's.
//! - The panel sets the chosen text's words, font, size, colour, style,
//!   place and motions.
//! - What is done in many small moves (typing, a drag) is one undo step:
//!   the first move is a change, the rest amend it. See [`Gesture`].
//!
//! The preview draws texts as it draws everything an edit holds: through
//! the renderer's `EditCanvas`, told of each change by `Open::show`
//! (#66), which is also what an export draws with.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, Bounds, Focusable, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Role, canvas, rgb,
};
use recorder_core::edit::text::{
    Colour, Edge, Font, LARGEST_SIZE, Motion, Place, SMALLEST_SIZE, Style, Text,
};

use super::blur::{ROW_HEIGHT, ROWS};
use super::*;

/// Element ids of what the editor shows for texts.
pub const TEXT: &str = "editor-text";
pub const PANEL: &str = "editor-text-panel";
pub const WORDS: &str = "editor-text-words";
/// The area the size slider is in.
pub const SIZE: &str = "editor-text-size";
/// How large the chosen text is: `8%`.
pub const SIZE_SHOWN: &str = "editor-text-size-shown";

/// The chip of the text at `place`, and its two edges.
pub fn chip_id(place: usize) -> ElementId {
    ("editor-text-chip", place).into()
}
pub fn chip_start_id(place: usize) -> ElementId {
    ("editor-text-chip-start", place).into()
}
pub fn chip_end_id(place: usize) -> ElementId {
    ("editor-text-chip-end", place).into()
}

/// The panel's choices, each counted in the order it is offered.
pub fn font_id(place: usize) -> ElementId {
    ("editor-text-font", place).into()
}
pub fn colour_id(place: usize) -> ElementId {
    ("editor-text-colour", place).into()
}
pub fn style_id(place: usize) -> ElementId {
    ("editor-text-style", place).into()
}
pub fn place_id(place: usize) -> ElementId {
    ("editor-text-place", place).into()
}
pub fn motion_in_id(place: usize) -> ElementId {
    ("editor-text-in", place).into()
}
pub fn motion_out_id(place: usize) -> ElementId {
    ("editor-text-out", place).into()
}

/// What the editor keeps for texts about the video that is open.
#[derive(Default)]
pub(super) struct Texting {
    /// The place of the chosen text.
    chosen: Option<usize>,
    /// What the last change was a move of, while more of it may come.
    gesture: Option<Gesture>,
    drag: Option<Drag>,
}

/// Something done in many small moves that is one undo step. Each is of
/// the text at a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gesture {
    Words(usize),
    Size(usize),
    Drag(usize),
}

/// A chip being dragged.
struct Drag {
    place: usize,
    grab: Grab,
    /// Where the pointer took hold, and when the text showed then, in
    /// edit time.
    from: Pixels,
    span: (f64, f64),
}

/// The part of a chip the pointer took hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grab {
    Middle,
    Start,
    End,
}

/// The panel's controls, which live as long as the editor.
pub(super) struct Controls {
    /// Made when first drawn: a field needs a window.
    words: Option<(Entity<InputState>, Subscription)>,
    size: Entity<SliderState>,
    _size: Subscription,
    /// Where the timeline is in the window, for turning a drag's pixels
    /// into time.
    timeline: Rc<Cell<Bounds<Pixels>>>,
    /// The words are to take the keyboard at the next draw.
    wants_words: bool,
    /// The text whose words the field was last brought up to, and those
    /// words. The field is written only when the edit's words are no
    /// longer these: never over letters typed that have not reached the
    /// edit yet.
    in_field: Option<(usize, String)>,
    /// The same for the size slider, in hundredths of the picture's
    /// height.
    on_slider: Option<(usize, i32)>,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<EditorView>) -> Self {
        let (smallest, largest) = (SMALLEST_SIZE as f32 * 100., LARGEST_SIZE as f32 * 100.);
        let size = cx.new(|_| SliderState::new().min(smallest).max(largest).step(1.));
        let sized = cx.subscribe(&size, |this, _, event: &SliderEvent, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            let size = f64::from(value.end()) / 100.;
            let place = this.chosen_text();
            this.texts.on_slider = place.map(|place| (place, value.end().round() as i32));
            this.set_text(place.map(Gesture::Size), move |text| text.size = size, cx);
            if matches!(event, SliderEvent::Release(_)) {
                this.gesture_over();
            }
        });
        Self {
            words: None,
            size,
            _size: sized,
            timeline: Rc::default(),
            wants_words: false,
            in_field: None,
            on_slider: None,
        }
    }
}

impl Open {
    /// The edit changed: a text that is no longer there is not chosen,
    /// and whatever was being done in small moves is over unless its
    /// next move says otherwise.
    pub(super) fn texted(&mut self) {
        let texts = self.history.edit().texts.len();
        self.texting.chosen = self.texting.chosen.filter(|place| *place < texts);
        self.texting.gesture = None;
    }

    /// No text is chosen any more: a blur's chip was (#69).
    pub(super) fn text_let_go(&mut self) {
        self.texting.chosen = None;
        self.texting.gesture = None;
        self.texting.drag = None;
    }

    /// Chooses the text at `place`. One sheet is open beside the picture
    /// at a time, so the zoom sheet closes.
    fn choose_text(&mut self, place: Option<usize>) {
        self.texting.chosen = place;
        self.texting.gesture = None;
        if place.is_some() {
            // One chip is chosen at a time: a blur's (#69) is let go.
            self.blur.chosen = None;
        }
        if place.is_some() {
            // Transitions (#71) and speed (#64): so do their sheets.
            self.transitions = None;
            self.close_speed_sheet();
        }
        if place.is_some() && self.zoom.take().is_some() {
            self.show();
        }
    }

    pub(super) fn text_is_chosen(&self) -> bool {
        self.texting.chosen.is_some()
    }

    /// The edit without its texts that have no words yet: a text box
    /// left empty is no work.
    pub(super) fn worded(&self) -> Edit {
        let mut edit = self.history.edit().clone();
        edit.texts.retain(Text::has_words);
        edit
    }
}

impl EditorView {
    fn chosen_text(&self) -> Option<usize> {
        self.open.as_ref()?.texting.chosen
    }

    fn gesture_over(&mut self) {
        if let Some(open) = &mut self.open {
            open.texting.gesture = None;
        }
    }

    /// Carries out `request` if it is one about texts. Returns whether
    /// it was.
    pub(super) fn ask_of_text(&mut self, request: Request, cx: &mut Context<Self>) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        let chosen = open.texting.chosen;
        match (request, chosen) {
            (Request::Text, _) => {
                if open.error.is_some() {
                    return true;
                }
                let at = open.cut_here().as_secs_f64();
                let mut added = None;
                self.change(
                    |history| history.change(|edit| added = Some(edit.add_text(at))),
                    cx,
                );
                if let Some(open) = &mut self.open {
                    open.choose_text(added);
                }
                // One panel beside the picture: the colours' (#68) shuts.
                self.colours.open &= added.is_none();
                // Ready to type.
                self.texts.wants_words = added.is_some();
            }
            (Request::Delete, Some(place)) => {
                self.change(
                    |history| history.change(|edit| _ = edit.delete_text(place)),
                    cx,
                );
                self.let_go_of_text();
            }
            (Request::StepBack, Some(_)) => self.let_go_of_text(),
            // The zoom sheet, the colours panel (#68), the transitions
            // sheet (#71), the speed sheet (#64), the sound sheet (#70)
            // and the 9:16 sheet (#67) take the text panel's place.
            (
                Request::ZoomSheet
                | Request::Colours
                | Request::TransitionSheet
                | Request::SpeedSheet
                | Request::Hold
                | Request::SoundSheet
                | Request::VerticalSheet,
                Some(_),
            ) => {
                self.let_go_of_text();
                return false;
            }
            _ => return false,
        }
        true
    }

    /// No text is chosen any more, and the editor has the keyboard.
    fn let_go_of_text(&mut self) {
        if let Some(open) = &mut self.open {
            open.texting.chosen = None;
            open.texting.gesture = None;
            open.texting.drag = None;
        }
        self.wants_focus = true;
    }

    /// Changes the edit as a move of `gesture`: one undo step with the
    /// moves of the same gesture right before it. Without a gesture it
    /// is a step of its own.
    fn change_as(
        &mut self,
        gesture: Option<Gesture>,
        change: impl FnOnce(&mut Edit),
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &self.open else {
            return;
        };
        let goes_on = gesture.is_some() && open.texting.gesture == gesture;
        let mut changed = false;
        self.change(
            |history| {
                changed = if goes_on {
                    history.amend(change)
                } else {
                    history.change(change)
                };
                changed
            },
            cx,
        );
        if let (true, Some(open)) = (changed, &mut self.open) {
            open.texting.gesture = gesture;
        }
    }

    /// Changes the chosen text.
    fn set_text(
        &mut self,
        gesture: Option<Gesture>,
        set: impl FnOnce(&mut Text),
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.chosen_text() else {
            return;
        };
        self.change_as(
            gesture,
            |edit| {
                if let Some(text) = edit.texts.get_mut(place) {
                    set(text);
                }
            },
            cx,
        );
    }

    /// The words in the field changed.
    fn typed(&mut self, words: String, cx: &mut Context<Self>) {
        let place = self.chosen_text();
        self.texts.in_field = place.map(|place| (place, words.clone()));
        self.set_text(place.map(Gesture::Words), |text| text.words = words, cx);
    }

    /// The pointer took hold of the chip at `place`.
    fn grab(&mut self, place: usize, grab: Grab, from: Pixels, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(span) = open.history.edit().text_span(place) else {
            return;
        };
        if open.texting.chosen != Some(place) {
            // The keyboard is the editor's until the words are clicked.
            self.wants_focus = true;
        }
        open.choose_text(Some(place));
        // One panel beside the picture: the colours' (#68) shuts.
        self.colours.open = false;
        open.texting.drag = Some(Drag {
            place,
            grab,
            from,
            span,
        });
        cx.notify();
    }

    /// The pointer moved: a chip held is moved or trimmed with it.
    pub(super) fn text_dragged(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(drag) = &open.texting.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            // Let go of outside the window.
            open.texting.drag = None;
            open.texting.gesture = None;
            return;
        }
        let wide = f32::from(self.texts.timeline.get().size.width);
        if wide <= 0. {
            return;
        }
        let moved = f32::from(event.position.x - drag.from) / wide;
        let by = f64::from(moved) * open.history.edit().length();
        let (place, grab, (start, end)) = (drag.place, drag.grab, drag.span);
        self.change_as(
            Some(Gesture::Drag(place)),
            |edit| {
                _ = match grab {
                    Grab::Middle => edit.move_text(place, start + by),
                    Grab::Start => edit.trim_text(place, Edge::Start, start + by),
                    Grab::End => edit.trim_text(place, Edge::End, end + by),
                };
            },
            cx,
        );
    }

    pub(super) fn text_dropped(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        if let Some(open) = &mut self.open
            && open.texting.drag.take().is_some()
        {
            open.texting.gesture = None;
        }
    }

    /// Whether the keyboard is in the words, where the editor's keys are
    /// letters.
    pub(super) fn is_typing(&self, window: &Window, cx: &App) -> bool {
        let Some((words, _)) = &self.texts.words else {
            return false;
        };
        // The words of a text that was let go are nobody's to type in.
        if !self.open.as_ref().is_some_and(Open::text_is_chosen) {
            return false;
        }
        words.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Brings the panel's controls up to the chosen text, before a draw.
    pub(super) fn ready_text_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self.open.as_ref().and_then(|open| {
            let place = open.texting.chosen?;
            let text = open.history.edit().texts.get(place)?;
            Some((place, text.words.clone(), text.size))
        });
        let Some((place, words, size)) = chosen else {
            // The field went with the panel: its keys are the editor's.
            if self.open.is_some() && self.is_typing(window, cx) {
                window.focus(&self.focus, cx);
            }
            self.texts.wants_words = false;
            self.texts.in_field = None;
            self.texts.on_slider = None;
            return;
        };
        if self.texts.words.is_none() {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("Type here"));
            let typed = cx.subscribe(&field, |this, field, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let words = field.read(cx).value().to_string();
                    this.typed(words, cx);
                }
                // Done typing: the keys are the editor's again.
                InputEvent::PressEnter { .. } => {
                    this.gesture_over();
                    this.wants_focus = true;
                    cx.notify();
                }
                InputEvent::Blur => this.gesture_over(),
                _ => {}
            });
            self.texts.words = Some((field, typed));
        }
        let (field, _) = self.texts.words.as_ref().expect("just made");
        let now = Some((place, words));
        if self.texts.in_field != now {
            // Another text was chosen, or an undo changed the words.
            let words = now.as_ref().map(|(_, words)| words.clone());
            let words = words.unwrap_or_default();
            if field.read(cx).value().as_ref() != words {
                field.update(cx, |field, cx| field.set_value(words, window, cx));
            }
            self.texts.in_field = now;
        }
        if std::mem::take(&mut self.texts.wants_words) {
            field.update(cx, |field, cx| field.focus(window, cx));
        }
        let now = Some((place, (size * 100.).round() as i32));
        if self.texts.on_slider != now {
            let percent = (size * 100.).round() as f32;
            self.texts
                .size
                .update(cx, |slider, cx| slider.set_value(percent, window, cx));
            self.texts.on_slider = now;
        }
    }

    /// The Text tile.
    pub(super) fn text_tile(&self, editable: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        Button::new(TEXT)
            .label("Text")
            .disabled(!editable)
            .on_click(cx.listener(|this, _, _, cx| this.ask(Request::Text, cx)))
    }

    /// The chips of the texts, one for each, on the parts' scale, each in
    /// its row of the chip area that blurs' chips (#69) are in too.
    pub(super) fn text_chips(
        &self,
        open: &Open,
        edit: &Edit,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let length = edit.length().max(0.001);
        let timeline = self.texts.timeline.clone();
        // Measures the timeline; takes no room and no clicks.
        let measure = canvas(move |bounds, _, _| timeline.set(bounds), |_, _, _, _| {})
            .absolute()
            .size_full();
        let mut chips = vec![measure.into_any_element()];
        for (place, row) in edit.text_rows(ROWS).into_iter().enumerate() {
            let (Some(row), Some((start, end))) = (row, edit.text_span(place)) else {
                continue;
            };
            let text = &edit.texts[place];
            let chosen = open.texting.chosen == Some(place);
            let words = text.words.trim();
            let times = format!(
                "{} to {}",
                time_text(edit::time(start)),
                time_text(edit::time(end))
            );
            let name = if words.is_empty() {
                format!("Text, {times}")
            } else {
                format!("Text {words}, {times}")
            };
            let edge = |id: ElementId, grab: Grab| {
                div()
                    .id(id)
                    .test_support()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(6.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.grab(place, grab, event.position.x, cx);
                            // Not the chip's middle as well.
                            cx.stop_propagation();
                        }),
                    )
            };
            let chip = div()
                .id(chip_id(place))
                .role(Role::Button)
                .aria_label(name)
                .aria_selected(chosen)
                .test_support()
                .absolute()
                .top(px(row as f32 * ROW_HEIGHT))
                .h(px(ROW_HEIGHT - 2.))
                .left(relative((start / length) as f32))
                .w(relative(((end - start) / length) as f32))
                .min_w(px(14.))
                .overflow_hidden()
                .rounded_sm()
                .border_1()
                .border_color(if chosen { theme.primary } else { theme.border })
                .bg(if chosen {
                    theme.accent
                } else {
                    theme.secondary
                })
                .cursor_pointer()
                .px_2()
                .child(
                    Label::new(if words.is_empty() { "Text" } else { words }.to_string()).text_xs(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.grab(place, Grab::Middle, event.position.x, cx);
                    }),
                )
                .child(edge(chip_start_id(place), Grab::Start).left_0())
                .child(edge(chip_end_id(place), Grab::End).right_0());
            chips.push(chip.into_any_element());
        }
        chips
    }

    /// The panel beside the preview, while a text is chosen.
    pub(super) fn text_panel(
        &self,
        open: &Open,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let text = open.history.edit().texts.get(open.texting.chosen?)?;
        let (words, _) = self.texts.words.as_ref()?;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let heading = |name: &'static str| Label::new(name).text_xs().text_color(muted);
        // One of a row of choices.
        let choice = |id: ElementId, name: &'static str, chosen: bool| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(name)
                .aria_selected(chosen)
                .test_support()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if chosen { theme.primary } else { theme.border })
                .bg(if chosen {
                    theme.accent
                } else {
                    theme.background
                })
                .cursor_pointer()
        };
        let named = |id, name, chosen| choice(id, name, chosen).child(Label::new(name).text_xs());
        let setter = |set: fn(&mut Text, usize)| {
            move |place: usize| {
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_text(None, move |text| set(text, place), cx);
                })
            }
        };
        let row = || h_flex().flex_wrap().gap_1();

        let font = setter(|text, place| text.font = Font::ALL[place]);
        let fonts = Font::ALL.into_iter().enumerate().map(|(place, one)| {
            named(font_id(place), one.name(), text.font == one).on_click(font(place))
        });
        let colour = setter(|text, place| text.colour = Colour::OFFERED[place].1);
        let colours = Colour::OFFERED
            .into_iter()
            .enumerate()
            .map(|(place, (name, one))| {
                let [r, g, b] = one.0.map(u32::from);
                choice(colour_id(place), name, text.colour == one)
                    .border_2()
                    .p_0()
                    .size(px(24.))
                    .bg(rgb(r << 16 | g << 8 | b))
                    .on_click(colour(place))
            });
        let style = setter(|text, place| text.style = Style::ALL[place]);
        let styles = Style::ALL.into_iter().enumerate().map(|(place, one)| {
            named(style_id(place), one.name(), text.style == one).on_click(style(place))
        });
        let put = setter(|text, place| text.place = Place::ALL[place]);
        let places = Place::ALL.into_iter().enumerate().map(|(place, one)| {
            named(place_id(place), one.name(), text.place == one).on_click(put(place))
        });
        let arrive = setter(|text, place| text.motion_in = Motion::ALL[place]);
        let arrives = Motion::ALL.into_iter().enumerate().map(|(place, one)| {
            named(motion_in_id(place), one.name(), text.motion_in == one).on_click(arrive(place))
        });
        let leave = setter(|text, place| text.motion_out = Motion::ALL[place]);
        let leaves = Motion::ALL.into_iter().enumerate().map(|(place, one)| {
            named(motion_out_id(place), one.name(), text.motion_out == one).on_click(leave(place))
        });
        let size = format!("{:.0}%", text.size * 100.);

        // A heading with what it is over beside it.
        let section = |name: &'static str, what: AnyElement| {
            h_flex()
                .gap_2()
                .items_start()
                .child(div().w(px(44.)).flex_none().pt_1().child(heading(name)))
                .child(div().flex_1().min_w_0().child(what))
        };
        let sizer = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .id(SIZE)
                    .test_support()
                    .flex_1()
                    .child(Slider::new(&self.texts.size).accessibility_label("Size")),
            )
            .child(Label::new(size).id(SIZE_SHOWN).text_xs());
        Some(
            v_flex()
                .id(PANEL)
                .test_support()
                .w(px(320.))
                .flex_none()
                .min_h_0()
                .overflow_y_scroll()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(Input::new(words).id(WORDS))
                .child(section("Font", row().children(fonts).into_any_element()))
                .child(section("Size", sizer.into_any_element()))
                .child(section(
                    "Colour",
                    row().children(colours).into_any_element(),
                ))
                .child(section("Style", row().children(styles).into_any_element()))
                .child(section("Place", row().children(places).into_any_element()))
                .child(section("In", row().children(arrives).into_any_element()))
                .child(section("Out", row().children(leaves).into_any_element())),
        )
    }
}
