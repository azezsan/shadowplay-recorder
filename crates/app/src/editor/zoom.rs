//! Zoom in the editor (#66): the tile's sheet beside the picture, and an
//! area drawn over the picture.
//!
//! The rules are the core's (`recorder_core::edit::zoom`): which parts a
//! zoom is for, what area a drag asks for, and how it eases. This file is
//! the sheet, the drag, and what the preview draws meanwhile: while an
//! area is being drawn the preview shows the whole picture, so that what
//! is drawn over it is a place in the picture.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, ElementId, InteractiveElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Styled, canvas, div, point, px, size,
};
use recorder_core::edit::keys::Request;
use recorder_core::edit::zoom::{TIMES, times_text};
use recorder_core::edit::{Area, Edit, Part};

use super::{EditorView, Open};

/// The Zoom tile.
pub const TILE: &str = "editor-zoom";
/// The sheet the tile opens beside the picture.
pub const SHEET: &str = "editor-zoom-sheet";
/// Which parts a zoom is for.
pub const WHOSE: &str = "editor-zoom-whose";
/// The zoom those parts have now.
pub const STATE: &str = "editor-zoom-state";
pub const DRAW: &str = "editor-zoom-draw";
pub const REMOVE: &str = "editor-zoom-remove";
/// The outline of the area over the picture, while one is being drawn.
pub const DRAWN: &str = "editor-zoom-drawn";

/// The button for the zoom at `pick` in [`TIMES`].
pub fn times_id(pick: usize) -> ElementId {
    ("editor-zoom-times", pick).into()
}

/// The open zoom sheet.
#[derive(Default)]
pub(super) struct Sheet {
    /// An area is being drawn: the preview shows the whole picture and a
    /// drag over it is the area.
    drawing: bool,
    /// Where the drag in progress started and where it is, in the window.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    /// The button was just let go at the end of a drag, which is no click
    /// on the preview.
    drew: bool,
    /// Where the preview's area is in the window, as last drawn.
    preview: Rc<Cell<Bounds<Pixels>>>,
}

/// What a part's card says of its zoom, after its length.
pub(super) fn card_note(part: &Part) -> String {
    part.zoom.map_or_else(String::new, |zoom| {
        format!(", zoomed {}", times_text(zoom.enlarged()))
    })
}

/// Where a picture of `shape` (its width over its height) is shown in
/// the preview's `area`: as large as fits, in the middle.
pub(super) fn picture_in(area: Bounds<Pixels>, shape: f32) -> Bounds<Pixels> {
    let (width, height) = (area.size.width.as_f32(), area.size.height.as_f32());
    let shown_width = width.min(height * shape);
    let shown_height = shown_width / shape;
    Bounds::new(
        point(
            area.origin.x + px((width - shown_width) / 2.),
            area.origin.y + px((height - shown_height) / 2.),
        ),
        size(px(shown_width), px(shown_height)),
    )
}

/// Where the window's point `at` is in a picture shown at `place`, in
/// shares of the picture's width and height.
pub(super) fn share_in(place: Bounds<Pixels>, at: Point<Pixels>) -> (f64, f64) {
    let across = (at.x - place.origin.x).as_f32() / place.size.width.as_f32();
    let down = (at.y - place.origin.y).as_f32() / place.size.height.as_f32();
    (f64::from(across), f64::from(down))
}

impl Open {
    /// Closes the zoom sheet, and stops drawing an area if one was.
    pub(super) fn close_zoom_sheet(&mut self) {
        if self.zoom.take().is_some_and(|sheet| sheet.drawing) {
            self.show();
        }
    }

    /// The parts a zoom is for: the chosen ones, or the one playing.
    fn zoom_places(&self) -> Vec<usize> {
        let chosen: Vec<usize> = self.chosen.iter().copied().collect();
        self.history
            .edit()
            .zoom_places(&chosen, self.position().as_secs_f64())
    }

    /// The zoom of those parts: `Ok` when they all have the same one or
    /// none, `Err` when they differ.
    fn zoom_now(&self) -> Result<Option<Area>, ()> {
        let edit = self.history.edit();
        let mut zooms = self.zoom_places().into_iter().map(|at| edit.parts[at].zoom);
        let first = zooms.next().flatten();
        if zooms.all(|zoom| zoom == first) {
            Ok(first)
        } else {
            Err(())
        }
    }

    pub(super) fn drawing(&self) -> bool {
        self.zoom.as_ref().is_some_and(|sheet| sheet.drawing)
    }

    /// The edit as the preview draws it: the edit itself, or without its
    /// zooms while an area is being drawn.
    pub(super) fn edit_to_show(&self) -> Edit {
        let mut edit = self.history.edit().clone();
        // Blur (#69): nor while a box to blur is.
        if self.drawing() || self.blur.drawing() {
            for part in &mut edit.parts {
                part.zoom = None;
            }
            // Vertical 9:16 (#67): and in its own shape.
            edit.vertical = None;
        }
        edit
    }

    /// Makes the preview draw the edit as it is now. A paused preview is
    /// sent to the picture it is on, which draws it again; a playing one
    /// draws its next pictures the new way by itself.
    pub(super) fn show(&mut self) {
        self.shown.set(self.edit_to_show());
        let at = self.cut_here();
        if let Some(playback) = &self.playback {
            let player = playback.player();
            if !player.is_playing() {
                player.seek(at);
            }
        }
    }

    /// The width over the height of the video's picture.
    pub(super) fn picture_shape(&self) -> Option<f32> {
        let facts = self.playback.as_ref()?.player().facts();
        let picture = facts.picture.as_ref()?;
        (picture.width > 0 && picture.height > 0)
            .then(|| picture.width as f32 / picture.height as f32)
    }

    /// Where the picture is in the window.
    fn picture_place(&self) -> Option<Bounds<Pixels>> {
        let preview = self.zoom.as_ref()?.preview.get();
        let place = picture_in(preview, self.picture_shape()?);
        (place.size.width > px(0.) && place.size.height > px(0.)).then_some(place)
    }

    /// The area a drag between two places in the window asks for.
    fn area_between(&self, from: Point<Pixels>, to: Point<Pixels>) -> Option<Area> {
        let place = self.picture_place()?;
        Some(Area::drawn(share_in(place, from), share_in(place, to)))
    }
}

impl EditorView {
    /// Opens the zoom sheet, or closes it.
    pub(super) fn zoom_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        match open.zoom.take() {
            Some(sheet) if sheet.drawing => open.show(),
            Some(_) => {}
            None => open.zoom = Some(Sheet::default()),
        }
        cx.notify();
    }

    /// Starts drawing an area over the picture, or stops.
    pub(super) fn draw_zoom(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let sheet = open.zoom.get_or_insert_with(Sheet::default);
        sheet.drawing = !sheet.drawing;
        sheet.drag = None;
        if sheet.drawing
            && let Some(playback) = &open.playback
        {
            // An area is drawn over a picture that stands still.
            playback.player().pause();
        }
        open.show();
        cx.notify();
    }

    /// Zooms the parts a zoom is for into `area`, or with `None` out
    /// again. Drawing, if an area was being drawn, is over.
    pub(super) fn zoom_to(&mut self, area: Option<Area>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let places = open.zoom_places();
        let was_drawing = open.drawing();
        if let Some(sheet) = &mut open.zoom {
            sheet.drawing = false;
            sheet.drag = None;
        }
        self.change(
            |history| history.change(|edit| _ = edit.zoom(&places, area)),
            cx,
        );
        if was_drawing && let Some(open) = &mut self.open {
            // Whether or not the edit changed, the preview is the edit's
            // again.
            open.show();
        }
        cx.notify();
    }

    /// Escape, as far as zoom takes it: out of drawing, then out of the
    /// sheet. Returns whether it took the step.
    pub(super) fn zoom_steps_back(&mut self, cx: &mut Context<Self>) -> bool {
        match self.open.as_ref().and_then(|open| open.zoom.as_ref()) {
            Some(sheet) if sheet.drawing => self.draw_zoom(cx),
            Some(_) => self.zoom_sheet(cx),
            None => return false,
        }
        true
    }

    /// Whether the click on the preview that is being handled was the end
    /// of a drag that drew an area, and so asks for nothing.
    pub(super) fn zoom_took_the_click(&mut self) -> bool {
        let sheet = self.open.as_mut().and_then(|open| open.zoom.as_mut());
        sheet.is_some_and(|sheet| std::mem::take(&mut sheet.drew) || sheet.drawing)
    }

    fn zoom_pressed(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(sheet) = self.open.as_mut().and_then(|open| open.zoom.as_mut()) else {
            return;
        };
        sheet.drew = false;
        if sheet.drawing {
            sheet.drag = Some((at, at));
            cx.notify();
        }
    }

    fn zoom_dragged(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let sheet = self.open.as_mut().and_then(|open| open.zoom.as_mut());
        if let Some((_, end)) = sheet.and_then(|sheet| sheet.drag.as_mut()) {
            *end = to;
            cx.notify();
        }
    }

    fn zoom_let_go(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some((from, _)) = open.zoom.as_mut().and_then(|sheet| sheet.drag.take()) else {
            return;
        };
        if let Some(sheet) = &mut open.zoom {
            sheet.drew = true;
        }
        match open.area_between(from, at) {
            Some(area) => self.ask(Request::ZoomTo(area), cx),
            None => cx.notify(),
        }
    }

    /// The preview with what zoom adds to it: while the sheet is open it
    /// notes where it is, and while an area is drawn it takes the drag
    /// and shows the area.
    pub(super) fn zoom_over<E>(&self, preview: E, open: &Open, cx: &Context<Self>) -> E
    where
        E: Styled + ParentElement + InteractiveElement,
    {
        let Some(sheet) = &open.zoom else {
            return preview;
        };
        let place = sheet.preview.clone();
        let preview = preview
            .relative()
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
                    this.zoom_pressed(event.position, cx);
                }),
            );
        if !sheet.drawing {
            return preview;
        }
        // The area the drag asks for so far, or the one zoomed into now.
        let area = match sheet.drag {
            Some((from, to)) => open.area_between(from, to),
            None => open.zoom_now().ok().flatten(),
        };
        let outline = area.zip(open.picture_place()).map(|(area, picture)| {
            let corner = sheet.preview.get().origin;
            let (width, height) = (picture.size.width, picture.size.height);
            div()
                .id(DRAWN)
                .test_support()
                .absolute()
                .left(picture.origin.x - corner.x + width * area.left as f32)
                .top(picture.origin.y - corner.y + height * area.top as f32)
                .w(width * area.width as f32)
                .h(height * area.height as f32)
                .border_2()
                .border_color(cx.theme().primary)
        });
        let let_go = || {
            cx.listener(|this: &mut Self, event: &MouseUpEvent, _, cx| {
                this.zoom_let_go(event.position, cx);
            })
        };
        preview
            .cursor_crosshair()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.zoom_dragged(event.position, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, let_go())
            .on_mouse_up_out(MouseButton::Left, let_go())
            .children(outline)
    }

    /// The Zoom tile.
    pub(super) fn zoom_tile(&self, open: &Open, cx: &Context<Self>) -> Button {
        let tile = Button::new(TILE)
            .icon(IconName::Search)
            .label("Zoom")
            .disabled(open.error.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.ask(Request::ZoomSheet, cx)));
        if open.zoom.is_some() {
            tile.primary()
        } else {
            tile
        }
    }

    /// The zoom sheet, when it is open.
    pub(super) fn zoom_sheet_shown(
        &self,
        open: &Open,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let sheet = open.zoom.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let ask = |request: Request| cx.listener(move |this, _, _, cx| this.ask(request, cx));
        let whose = match open.chosen.len() {
            0 => "For the part that is playing".to_string(),
            1 => "For the chosen part".to_string(),
            chosen => format!("For the {chosen} chosen parts"),
        };
        let now = open.zoom_now();
        let state = match now {
            Ok(None) => "No zoom".to_string(),
            Ok(Some(zoom)) => format!("Zoomed {}", times_text(zoom.enlarged())),
            Err(()) => "Different zooms".to_string(),
        };
        let picks = TIMES.iter().enumerate().map(|(pick, times)| {
            Button::new(times_id(pick))
                .label(times_text(*times))
                .on_click(ask(Request::ZoomBy(*times)))
        });
        let draw = Button::new(DRAW)
            .label(if sheet.drawing {
                "Drag over the picture"
            } else {
                "Draw an area"
            })
            .on_click(ask(Request::DrawZoom));
        let draw = if sheet.drawing { draw.primary() } else { draw };
        Some(
            v_flex()
                .id(SHEET)
                .test_support()
                .w(px(220.))
                .flex_shrink_0()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(Label::new("Zoom"))
                .child(Label::new(whose).id(WHOSE).text_sm().text_color(muted))
                .child(h_flex().gap_2().children(picks))
                .child(draw)
                .child(
                    Button::new(REMOVE)
                        .ghost()
                        .label("Remove zoom")
                        .disabled(now == Ok(None))
                        .on_click(ask(Request::RemoveZoom)),
                )
                .child(Label::new(state).id(STATE).text_sm().text_color(muted)),
        )
    }
}

/// The editor of the window under test, for a test that must read what
/// its preview shows.
#[cfg(test)]
struct ShownEditor(gpui_kit::WeakEntity<EditorView>);

#[cfg(test)]
impl gpui_kit::Global for ShownEditor {}

#[cfg(test)]
pub(super) fn note_editor(cx: &mut Context<EditorView>) {
    let editor = cx.weak_entity();
    cx.set_global(ShownEditor(editor));
}

#[cfg(test)]
pub(super) fn shown_editor(cx: &gpui_kit::App) -> Option<gpui_kit::Entity<EditorView>> {
    cx.try_global::<ShownEditor>()?.0.upgrade()
}
