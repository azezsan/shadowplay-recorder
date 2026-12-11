//! Blur in the editor (#69): the tile, the box dragged over the picture,
//! and the chips under the parts.
//!
//! The rules are the core's (`recorder_core::edit::blur`): what box a
//! drag asks for, how long a new blur lasts, and where a chip may be
//! moved or trimmed to. This file is the drag over the preview, the row
//! of chips, and the drag of a chip or of one of its edges.
//!
//! - While a box is being drawn the preview shows the whole picture, as
//!   it does while a zoom's area is drawn, so that what is drawn over it
//!   is a place in the picture.
//! - A chip that is dragged follows the pointer without changing the
//!   edit; the edit is changed once, when it is let go, so a drag is one
//!   undo step.
//! - A click on a chip chooses it, and Delete removes the chosen chip
//!   before any part.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, ElementId, InteractiveElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Styled, Window, canvas, div, px, relative,
};
use recorder_core::edit::blur::{Edge, MOST_BLURS, drawn};
use recorder_core::edit::keys::Request;
use recorder_core::edit::{self, Area, Edit};
use recorder_core::share::time_text;

use super::zoom::picture_in;
use super::{EditorView, Open};

/// The Blur tile.
pub const TILE: &str = "editor-blur";
/// What to do, said beside the tiles while a box can be drawn.
pub const HINT: &str = "editor-blur-hint";
/// The outline of the box over the picture, while one is being drawn.
pub const DRAWN: &str = "editor-blur-drawn";
/// The rows of chips under the parts.
pub const CHIPS: &str = "editor-blur-chips";

/// The chip of the blur at `place` among the edit's blurs.
pub fn chip_id(place: usize) -> ElementId {
    ("editor-blur-chip", place).into()
}

/// The edge of that chip that is dragged to trim where it starts.
pub fn start_id(place: usize) -> ElementId {
    ("editor-blur-start", place).into()
}

/// The edge that is dragged to trim where it ends.
pub fn end_id(place: usize) -> ElementId {
    ("editor-blur-end", place).into()
}

const HINT_TEXT: &str = "Drag a box over what to hide";
/// The chips are packed into at most this many rows.
pub(super) const ROWS: usize = 3;
/// How high a row of chips is, and how wide the edge of a chip that is
/// dragged to trim it.
pub(super) const ROW_HEIGHT: f32 = 24.;
const EDGE_WIDTH: f32 = 6.;
/// A chip let go this near to where it was pressed was clicked, not
/// dragged.
const A_CLICK: f32 = 3.;

/// What blur keeps of the editor's state.
#[derive(Default)]
pub(super) struct Tool {
    /// A box can be drawn: the preview shows the whole picture and a drag
    /// over it is the box.
    drawing: bool,
    /// Where the drag in progress started and where it is, in the window.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    /// The button was just let go over the preview at the end of a drag,
    /// which is no click on it.
    drew: bool,
    /// Where the preview's area is in the window, as last drawn.
    preview: Rc<Cell<Bounds<Pixels>>>,
    /// The place of the chosen chip.
    pub(super) chosen: Option<usize>,
    /// The chip being dragged.
    held: Option<Held>,
    /// Where the rows of chips are in the window, as last drawn.
    rows: Rc<Cell<Bounds<Pixels>>>,
}

/// A chip that is pressed and maybe dragged.
#[derive(Clone, Copy)]
struct Held {
    place: usize,
    by: Grip,
    /// Where it was pressed and where the pointer is now, across the
    /// window.
    from: Pixels,
    to: Pixels,
}

/// What of a chip is held.
#[derive(Clone, Copy, PartialEq)]
enum Grip {
    /// The chip itself: a drag moves it.
    Chip,
    /// One of its edges: a drag trims it.
    Edge(Edge),
}

impl Held {
    /// What letting go here asks for, on an edit `length` seconds long
    /// whose timeline is `width` wide. `None` for a click.
    fn request(&self, edit: &Edit, width: Pixels) -> Option<Request> {
        let dragged = (self.to - self.from).as_f32();
        if dragged.abs() < A_CLICK || width <= px(0.) {
            return None;
        }
        let (start, end) = edit.blur_span(self.place)?;
        let by = f64::from(dragged / width.as_f32()) * edit.length();
        Some(match self.by {
            Grip::Chip => Request::MoveBlur(self.place, start + by),
            Grip::Edge(Edge::Start) => Request::TrimBlur(self.place, Edge::Start, start + by),
            Grip::Edge(Edge::End) => Request::TrimBlur(self.place, Edge::End, end + by),
        })
    }
}

/// Carries out a move or a trim of a blur on `edit`.
fn carry_out(edit: &mut Edit, request: Request) -> bool {
    match request {
        Request::MoveBlur(place, to) => edit.move_blur(place, to),
        Request::TrimBlur(place, edge, to) => edit.trim_blur(place, edge, to),
        _ => false,
    }
}

/// A time on a chip, to the nearest tenth of a second.
fn chip_time(seconds: f64) -> String {
    time_text(edit::time((seconds * 10.0).round() / 10.0 + 0.001))
}

impl Tool {
    pub(super) fn drawing(&self) -> bool {
        self.drawing
    }
}

impl Open {
    /// The box a drag between two places in the window asks for.
    fn blur_between(&self, from: Point<Pixels>, to: Point<Pixels>) -> Option<Area> {
        let place = picture_in(self.blur.preview.get(), self.picture_shape()?);
        if place.size.width <= px(0.) || place.size.height <= px(0.) {
            return None;
        }
        let share = |at: Point<Pixels>| {
            let across = (at.x - place.origin.x).as_f32() / place.size.width.as_f32();
            let down = (at.y - place.origin.y).as_f32() / place.size.height.as_f32();
            (f64::from(across), f64::from(down))
        };
        drawn(share(from), share(to))
    }

    /// The edit as the chips show it: with the chip that is dragged where
    /// the drag has it so far.
    pub(super) fn edit_with_the_drag(&self) -> Edit {
        let mut edit = self.history.edit().clone();
        if let Some(held) = &self.blur.held
            && let Some(request) = held.request(&edit, self.blur.rows.get().size.width)
        {
            carry_out(&mut edit, request);
        }
        edit
    }
}

impl EditorView {
    /// Starts drawing a box over the picture, or stops.
    pub(super) fn draw_blur(&mut self, cx: &mut Context<Self>) {
        // One thing is drawn over the picture at a time.
        if self.open.as_ref().is_some_and(Open::drawing) {
            self.draw_zoom(cx);
        }
        let Some(open) = &mut self.open else {
            return;
        };
        let full = open.history.edit().blurs.len() >= MOST_BLURS;
        open.blur.drawing = !open.blur.drawing && !full;
        open.blur.drag = None;
        if open.blur.drawing
            && let Some(playback) = &open.playback
        {
            // A box is drawn over a picture that stands still.
            playback.player().pause();
        }
        open.show();
        cx.notify();
    }

    /// Before something else is asked for: drawing a zoom's area ends
    /// drawing a box.
    pub(super) fn blur_yields_to(&mut self, request: Request) {
        if matches!(request, Request::DrawZoom | Request::ZoomSheet)
            && let Some(open) = &mut self.open
            && open.blur.drawing
        {
            open.blur.drawing = false;
            open.blur.drag = None;
            open.show();
        }
    }

    /// Blurs `area` from the picture on show on. Drawing is over, and the
    /// new blur's chip is the chosen one.
    pub(super) fn blur_box(&mut self, area: Area, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let at = open.cut_here().as_secs_f64();
        let was_drawing = std::mem::take(&mut open.blur.drawing);
        open.blur.drag = None;
        let before = open.history.edit().blurs.len();
        self.change(
            |history| history.change(|edit| _ = edit.add_blur(at, area)),
            cx,
        );
        if let Some(open) = &mut self.open {
            let blurs = open.history.edit().blurs.len();
            if blurs > before {
                open.blur.chosen = Some(blurs - 1);
                open.chosen.clear();
                // Text (#65): one chip is chosen at a time.
                open.text_let_go();
            } else if was_drawing {
                // Nothing was added, and the preview is the edit's again.
                open.show();
            }
        }
        cx.notify();
    }

    /// Escape, as far as blur takes it: out of drawing, then out of the
    /// choice of a chip. Returns whether it took the step.
    pub(super) fn blur_steps_back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        if open.blur.drawing {
            self.draw_blur(cx);
            return true;
        }
        open.blur.chosen.take().is_some()
    }

    /// Whether the click on the preview that is being handled was the end
    /// of a drag that drew a box, and so asks for nothing.
    pub(super) fn blur_took_the_click(&mut self) -> bool {
        self.open
            .as_mut()
            .is_some_and(|open| std::mem::take(&mut open.blur.drew) || open.blur.drawing)
    }

    fn blur_pressed(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open
            && open.blur.drawing
        {
            open.blur.drew = false;
            open.blur.drag = Some((at, at));
            cx.notify();
        }
    }

    fn blur_drawn_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some((from, _)) = open.blur.drag.take() else {
            return;
        };
        match open.blur_between(from, at) {
            Some(area) => {
                open.blur.drew = open.blur.preview.get().contains(&at);
                self.ask(Request::BlurBox(area), cx);
            }
            // A click: the box is still to be drawn.
            None => cx.notify(),
        }
    }

    /// A chip, or one of its edges, was pressed.
    fn blur_held(&mut self, place: usize, by: Grip, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.open {
            open.blur.held = Some(Held {
                place,
                by,
                from: at.x,
                to: at.x,
            });
            cx.notify();
        }
    }

    /// The pointer moved anywhere over the editor.
    pub(super) fn blur_pointer_moved(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.open else {
            return;
        };
        let pressed = event.pressed_button == Some(MouseButton::Left);
        if let Some(held) = &mut open.blur.held {
            if pressed {
                held.to = event.position.x;
            } else {
                // The button was let go where the editor did not see it.
                open.blur.held = None;
            }
            cx.notify();
        }
    }

    /// The button was let go anywhere over the editor: a held chip is
    /// moved or trimmed to where it was dragged, or chosen if it was only
    /// clicked.
    pub(super) fn blur_pointer_let_go(
        &mut self,
        event: &MouseUpEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(mut held) = open.blur.held.take() else {
            return;
        };
        held.to = event.position.x;
        let width = open.blur.rows.get().size.width;
        match held.request(open.history.edit(), width) {
            Some(request) => {
                open.blur.chosen = Some(held.place);
                open.chosen.clear();
                // Text (#65): one chip is chosen at a time.
                open.text_let_go();
                self.ask(request, cx);
            }
            None => {
                // A click chooses the chip, or lets go of it.
                let chosen = open.blur.chosen == Some(held.place);
                open.blur.chosen = (!chosen).then_some(held.place);
                if !chosen {
                    open.chosen.clear();
                    // Text (#65): one chip is chosen at a time.
                    open.text_let_go();
                }
                cx.notify();
            }
        }
    }

    /// The preview with what blur adds to it: while a box can be drawn it
    /// notes where it is, takes the drag and shows the box so far.
    pub(super) fn blur_over<E>(&self, preview: E, open: &Open, cx: &Context<Self>) -> E
    where
        E: Styled + ParentElement + InteractiveElement,
    {
        let tool = &open.blur;
        if !tool.drawing {
            return preview;
        }
        let place = tool.preview.clone();
        let outline = tool
            .drag
            .and_then(|(from, to)| open.blur_between(from, to))
            .zip(open.picture_shape())
            .map(|(area, shape)| {
                let preview = tool.preview.get();
                let picture = picture_in(preview, shape);
                let (width, height) = (picture.size.width, picture.size.height);
                div()
                    .id(DRAWN)
                    .test_support()
                    .absolute()
                    .left(picture.origin.x - preview.origin.x + width * area.left as f32)
                    .top(picture.origin.y - preview.origin.y + height * area.top as f32)
                    .w(width * area.width as f32)
                    .h(height * area.height as f32)
                    .border_2()
                    .border_color(cx.theme().primary)
            });
        let let_go = || {
            cx.listener(|this: &mut Self, event: &MouseUpEvent, _, cx| {
                this.blur_drawn_to(event.position, cx);
            })
        };
        preview
            .relative()
            .cursor_crosshair()
            .child(
                canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.blur_pressed(event.position, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left)
                    && let Some(open) = &mut this.open
                    && let Some((_, end)) = &mut open.blur.drag
                {
                    *end = event.position;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, let_go())
            .on_mouse_up_out(MouseButton::Left, let_go())
            .children(outline)
    }

    /// The Blur tile.
    pub(super) fn blur_tile(&self, open: &Open, cx: &Context<Self>) -> Button {
        let full = open.history.edit().blurs.len() >= MOST_BLURS;
        let tile = Button::new(TILE)
            .icon(IconName::EyeOff)
            .label("Blur")
            .disabled(open.error.is_some() || (full && !open.blur.drawing))
            .on_click(cx.listener(|this, _, _, cx| this.ask(Request::DrawBlur, cx)));
        if open.blur.drawing {
            tile.primary()
        } else {
            tile
        }
    }

    /// What to do, while a box can be drawn.
    pub(super) fn blur_hint(&self, open: &Open, cx: &Context<Self>) -> Option<impl IntoElement> {
        open.blur.drawing.then(|| {
            Label::new(HINT_TEXT)
                .id(HINT)
                .text_sm()
                .text_color(cx.theme().muted_foreground)
        })
    }

    /// The chips of the edit's blurs, in rows under the parts, each as
    /// wide as its share of the edit. Nothing when no blur hides
    /// anything.
    pub(super) fn blur_chips(
        &self,
        open: &Open,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let theme = cx.theme();
        let edit = open.edit_with_the_drag();
        let length = edit.length().max(0.001);
        let rows = edit.blur_rows(ROWS);
        // Text (#65): its chips share the rows.
        let used = edit.chip_rows(ROWS).iter().map(|(_, row)| row).max()? + 1;
        let count = edit.blurs.len();
        let chips = rows.iter().enumerate().filter_map(|(place, row)| {
            let (row, (start, end)) = ((*row)?, edit.blur_span(place)?);
            let chosen = open.blur.chosen == Some(place);
            let said = format!("{} to {}", chip_time(start), chip_time(end));
            let edge = |id: ElementId, edge: Edge| {
                div()
                    .id(id)
                    .test_support()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(px(EDGE_WIDTH))
                    .cursor_col_resize()
                    .bg(theme.primary.opacity(0.6))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.blur_held(place, Grip::Edge(edge), event.position, cx);
                            // Not also a press on the chip itself.
                            cx.stop_propagation();
                        }),
                    )
            };
            Some(
                div()
                    .id(chip_id(place))
                    .role(gpui_kit::Role::Button)
                    .aria_label(format!("Blur {} of {count}, {said}", place + 1))
                    .aria_selected(chosen)
                    .test_support()
                    .absolute()
                    .left(relative((start / length) as f32))
                    .w(relative(((end - start) / length) as f32))
                    .min_w(px(EDGE_WIDTH * 2.))
                    .top(px(row as f32 * ROW_HEIGHT))
                    .h(px(ROW_HEIGHT - 2.))
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(if chosen { theme.primary } else { theme.border })
                    .bg(if chosen { theme.accent } else { theme.muted })
                    .cursor_pointer()
                    .px(px(EDGE_WIDTH + 2.))
                    .child(Label::new(format!("Blur {said}")).text_xs())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.blur_held(place, Grip::Chip, event.position, cx);
                        }),
                    )
                    .child(edge(start_id(place), Edge::Start).left_0())
                    .child(edge(end_id(place), Edge::End).right_0()),
            )
        });
        let place = open.blur.rows.clone();
        Some(
            div()
                .id(CHIPS)
                .test_support()
                .relative()
                .w_full()
                .flex_shrink_0()
                .h(px(used as f32 * ROW_HEIGHT))
                .child(
                    canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
                .children(chips.collect::<Vec<_>>())
                // Text (#65).
                .children(self.text_chips(open, &edit, cx)),
        )
    }
}
