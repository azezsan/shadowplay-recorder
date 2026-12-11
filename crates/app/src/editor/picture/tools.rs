//! The picture editor's tools: a tile for each, the panel it opens beside
//! the picture, and what a drag over the picture does while it is chosen.
//!
//! - **Crop** shows the whole picture with the crop outlined. A shape
//!   (16:9, 9:16, 1:1) crops to the largest area of it at once; a drag
//!   draws the crop, in the chosen shape or freely.
//! - **Text** adds texts in the middle and changes the chosen one: its
//!   words, font, size, colour, style and place, as on a video.
//! - **Draw** is a pen: a drag is a line. **Shapes** draws an arrow, a
//!   circle or a rectangle from one corner of a drag to the other. Both
//!   draw in the colour chosen.
//! - **Blur** hides what a drag puts a box over.
//! - **Colours** is a video's colours panel: 13 looks with a strength and
//!   the manual sliders, for the whole picture.
//!
//! One tool is chosen at a time. Every change goes through the history,
//! so it is undone like any other; typing, and the drag of a slider, are
//! one step each.

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::slider::{Slider as SliderBar, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Focusable, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Point, Role, px, rgb,
};
use recorder_core::edit::Area;
use recorder_core::edit::colours::{Colours, LOOKS, Look, SLIDERS, Slider};
use recorder_core::edit::picture::{MARK_COLOUR, Shape, ShapeMark, pen_line};
use recorder_core::edit::text::{Colour, Font, LARGEST_SIZE, Place, SMALLEST_SIZE, Style, Text};

use super::*;
use crate::editor::zoom::picture_in;

/// The tiles.
pub const CROP: &str = "picture-editor-crop";
pub const TEXT: &str = "picture-editor-text";
pub const DRAW: &str = "picture-editor-draw";
pub const SHAPES: &str = "picture-editor-shapes";
pub const BLUR: &str = "picture-editor-blur";
pub const COLOURS: &str = "picture-editor-colours";

/// The panel beside the picture, whichever tool's it is.
pub const PANEL: &str = "picture-editor-panel";
/// What the panel says a drag over the picture does.
pub const HINT: &str = "picture-editor-hint";
/// The outline of the crop, or of what a drag is drawing.
pub const OUTLINE: &str = "picture-editor-outline";

// Crop.
pub const WHOLE: &str = "picture-editor-whole";
pub fn shape_id(shape: Shape) -> ElementId {
    (
        "picture-editor-shape",
        Shape::ALL.iter().position(|s| *s == shape).unwrap_or(0),
    )
        .into()
}

// Text.
pub const ADD_TEXT: &str = "picture-editor-add-text";
pub const DELETE_TEXT: &str = "picture-editor-delete-text";
pub const WORDS: &str = "picture-editor-words";
pub const SIZE: &str = "picture-editor-size";
pub fn text_id(place: usize) -> ElementId {
    ("picture-editor-text-chip", place).into()
}
pub fn font_id(place: usize) -> ElementId {
    ("picture-editor-font", place).into()
}
pub fn style_id(place: usize) -> ElementId {
    ("picture-editor-style", place).into()
}
pub fn place_id(place: usize) -> ElementId {
    ("picture-editor-place", place).into()
}
/// A colour of the chosen text, or of the pen and the shapes.
pub fn colour_id(place: usize) -> ElementId {
    ("picture-editor-colour", place).into()
}

// Shapes.
pub fn mark_shape_id(shape: ShapeMark) -> ElementId {
    let place = ShapeMark::ALL.iter().position(|s| *s == shape).unwrap_or(0);
    ("picture-editor-mark-shape", place).into()
}

// Blur.
pub const REMOVE_BLURS: &str = "picture-editor-remove-blurs";

// Colours.
pub const RESET: &str = "picture-editor-colours-reset";
pub const STRENGTH: &str = "picture-editor-strength";
pub fn look_id(look: Option<Look>) -> ElementId {
    let place = look.map_or(0, |look| {
        1 + LOOKS.iter().position(|l| *l == look).unwrap_or(0)
    });
    ("picture-editor-look", place).into()
}
pub fn slider_id(slider: Slider) -> ElementId {
    ("picture-editor-slider", slider as usize).into()
}

/// The tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Crop,
    Text,
    Draw,
    Shapes,
    Blur,
    Colours,
}

impl Tool {
    const ALL: [Tool; 6] = [
        Tool::Crop,
        Tool::Text,
        Tool::Draw,
        Tool::Shapes,
        Tool::Blur,
        Tool::Colours,
    ];

    fn id(self) -> &'static str {
        match self {
            Tool::Crop => CROP,
            Tool::Text => TEXT,
            Tool::Draw => DRAW,
            Tool::Shapes => SHAPES,
            Tool::Blur => BLUR,
            Tool::Colours => COLOURS,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Tool::Crop => "Crop",
            Tool::Text => "Text",
            Tool::Draw => "Draw",
            Tool::Shapes => "Shapes",
            Tool::Blur => "Blur",
            Tool::Colours => "Colours",
        }
    }

    /// Whether a drag over the picture does something with this tool.
    fn drags(self) -> bool {
        matches!(self, Tool::Crop | Tool::Draw | Tool::Shapes | Tool::Blur)
    }

    fn hint(self) -> Option<&'static str> {
        Some(match self {
            Tool::Crop => "Drag over the picture to crop it",
            Tool::Draw => "Drag over the picture to draw",
            Tool::Shapes => "Drag over the picture from one corner to the other",
            Tool::Blur => "Drag a box over what to hide",
            Tool::Text | Tool::Colours => return None,
        })
    }
}

/// Something done in many small moves that is one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gesture {
    Words(usize),
    Size(usize),
    Colours(Slid),
}

/// Which slider of the colours panel moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slid {
    Strength,
    Manual(Slider),
}

/// A drag over the picture: every place it went, as shares of the whole
/// picture.
struct Drag {
    path: Vec<(f64, f64)>,
}

/// What the editor keeps about the tools for the picture that is open.
pub(super) struct Tools {
    tool: Option<Tool>,
    crop_shape: Shape,
    mark_shape: ShapeMark,
    mark_colour: Colour,
    /// The place of the chosen text.
    chosen_text: Option<usize>,
    gesture: Option<Gesture>,
    drag: Option<Drag>,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            tool: None,
            crop_shape: Shape::Free,
            mark_shape: ShapeMark::Arrow,
            mark_colour: MARK_COLOUR,
            chosen_text: None,
            gesture: None,
            drag: None,
        }
    }
}

impl Tools {
    pub(super) fn is_cropping(&self) -> bool {
        self.tool == Some(Tool::Crop)
    }

    /// The edit changed: a text that is no longer there is not chosen.
    pub(super) fn edited(&mut self, edit: &PictureEdit) {
        self.chosen_text = self.chosen_text.filter(|place| *place < edit.texts.len());
        self.gesture = None;
    }

    /// Escape: out of a drag, then out of the chosen text, then out of
    /// the tool. Returns whether the preview is to be drawn again.
    pub(super) fn step_back(&mut self) -> bool {
        if self.drag.take().is_some() {
            return false;
        }
        if self.chosen_text.take().is_some() {
            return false;
        }
        let was_cropping = self.is_cropping();
        self.tool = None;
        was_cropping
    }
}

/// The controls of the panels that live as long as the editor.
pub(super) struct Controls {
    /// Made when first drawn: a field needs a window.
    words: Option<(Entity<InputState>, Subscription)>,
    /// The words are to take the keyboard at the next draw.
    wants_words: bool,
    /// The text whose words the field was last brought up to, and those
    /// words: the field is written only when the edit's are no longer
    /// these, never over letters typed that have not reached the edit.
    in_field: Option<(usize, String)>,
    size: Entity<SliderState>,
    on_size: Option<(usize, i32)>,
    strength: Entity<SliderState>,
    manual: [Entity<SliderState>; 5],
    /// Where the colours' sliders were last put, in hundredths.
    stands: Option<[i32; 6]>,
    _subscriptions: Vec<Subscription>,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<PictureEditor>) -> Self {
        let mut subscriptions = Vec::new();
        let (smallest, largest) = (SMALLEST_SIZE as f32 * 100., LARGEST_SIZE as f32 * 100.);
        let size = cx.new(|_| SliderState::new().min(smallest).max(largest).step(1.));
        subscriptions.push(cx.subscribe(&size, |this, _, event: &SliderEvent, cx| {
            let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
            let Some(place) = this.open.as_ref().and_then(|open| open.tools.chosen_text) else {
                return;
            };
            this.controls.on_size = Some((place, value.end().round() as i32));
            let size = f64::from(value.end()) / 100.;
            this.change_text(Some(Gesture::Size(place)), move |text| text.size = size, cx);
            if matches!(event, SliderEvent::Release(_)) {
                this.gesture_over();
            }
        }));
        let mut slider = |slid: Slid, lowest: f32, cx: &mut Context<PictureEditor>| {
            let state = cx.new(|_| SliderState::new().min(lowest).max(100.).step(1.));
            subscriptions.push(cx.subscribe(&state, move |this, _, event, cx| {
                let (value, done) = match event {
                    SliderEvent::Change(value) => (value.end(), false),
                    SliderEvent::Release(value) => (value.end(), true),
                };
                this.slid(slid, f64::from(value) / 100., cx);
                if done {
                    this.gesture_over();
                    this.controls.stands = None;
                }
            }));
            state
        };
        let strength = slider(Slid::Strength, 0., cx);
        let manual = SLIDERS.map(|which| slider(Slid::Manual(which), -100., cx));
        Self {
            words: None,
            wants_words: false,
            in_field: None,
            size,
            on_size: None,
            strength,
            manual,
            stands: None,
            _subscriptions: subscriptions,
        }
    }
}

impl PictureEditor {
    /// Changes the edit as part of `gesture`: while the same gesture goes
    /// on, every change is one undo step.
    fn change_as(
        &mut self,
        gesture: Option<Gesture>,
        change: impl FnOnce(&mut PictureEdit) -> bool,
        cx: &mut Context<Self>,
    ) {
        let going_on = gesture.is_some()
            && self
                .open
                .as_ref()
                .is_some_and(|open| open.tools.gesture == gesture);
        self.change(
            |history| match going_on {
                true => history.amend(|edit| _ = change(edit)),
                false => history.change(|edit| _ = change(edit)),
            },
            cx,
        );
        if let Some(open) = &mut self.open {
            open.tools.gesture = gesture;
        }
    }

    fn gesture_over(&mut self) {
        if let Some(open) = &mut self.open {
            open.tools.gesture = None;
        }
    }

    /// Changes the chosen text with `change`.
    fn change_text(
        &mut self,
        gesture: Option<Gesture>,
        change: impl FnOnce(&mut Text),
        cx: &mut Context<Self>,
    ) {
        let Some(place) = self.open.as_ref().and_then(|open| open.tools.chosen_text) else {
            return;
        };
        self.change_as(
            gesture,
            move |edit| {
                let Some(mut text) = edit.texts.get(place).cloned() else {
                    return false;
                };
                change(&mut text);
                edit.put_text(place, text)
            },
            cx,
        );
    }

    /// Chooses `tool`, or with the one chosen lets go of it.
    fn choose_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        open.tools.tool = (open.tools.tool != Some(tool)).then_some(tool);
        open.tools.drag = None;
        open.tools.gesture = None;
        if open.tools.tool != Some(Tool::Text) {
            open.tools.chosen_text = None;
        }
        // The crop is worked on over the whole picture.
        self.redraw(cx);
        cx.notify();
    }

    /// Takes away the chosen text.
    pub(super) fn delete_chosen(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.open.as_ref().and_then(|open| open.tools.chosen_text) else {
            return;
        };
        self.change(
            |history| history.change(|edit| _ = edit.delete_text(place)),
            cx,
        );
        if let Some(open) = &mut self.open {
            open.tools.chosen_text = None;
        }
    }

    /// Whether the keyboard is in the words, where keys are letters.
    pub(super) fn is_typing(&self, window: &Window, cx: &App) -> bool {
        let chosen = self
            .open
            .as_ref()
            .is_some_and(|open| open.tools.chosen_text.is_some());
        let Some((words, _)) = &self.controls.words else {
            return false;
        };
        chosen && words.read(cx).focus_handle(cx).is_focused(window)
    }

    /// A slider of the colours panel moved to `value`.
    fn slid(&mut self, slid: Slid, value: f64, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let colours = open.history.edit().colours;
        let colours = match slid {
            Slid::Strength => colours.with_strength(value),
            Slid::Manual(slider) => colours.with_slider(slider, value),
        };
        self.change_as(
            Some(Gesture::Colours(slid)),
            move |edit| edit.set_colours(colours),
            cx,
        );
    }

    /// Brings the panels' controls up to the edit, before a draw.
    pub(super) fn ready_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        // The colours' sliders go where the edit's colours went, and are
        // otherwise left where the mouse put them.
        let colours = open.history.edit().colours;
        let strength = colours.look.map_or(1., |chosen| chosen.strength);
        let mut values = [0; 6];
        let stands = [strength]
            .into_iter()
            .chain(SLIDERS.map(|slider| colours.slider(slider)));
        for (value, stand) in values.iter_mut().zip(stands) {
            *value = (stand * 100.).round() as i32;
        }
        if self.controls.stands != Some(values) {
            self.controls.stands = Some(values);
            let bars = [&self.controls.strength]
                .into_iter()
                .chain(&self.controls.manual);
            for (bar, value) in bars.zip(values) {
                bar.update(cx, |bar, cx| bar.set_value(value as f32, window, cx));
            }
        }

        let chosen = open.tools.chosen_text.and_then(|place| {
            let text = open.history.edit().texts.get(place)?;
            Some((place, text.words.clone(), text.size))
        });
        let Some((place, words, size)) = chosen else {
            // The field went with the text: the keys are the editor's.
            if self.is_typing(window, cx) {
                window.focus(&self.focus, cx);
            }
            self.controls.in_field = None;
            self.controls.on_size = None;
            self.controls.wants_words = false;
            return;
        };
        if self.controls.words.is_none() {
            let field = cx.new(|cx| InputState::new(window, cx).placeholder("Type here"));
            let typed = cx.subscribe(&field, |this, field, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let words = field.read(cx).value().to_string();
                    let Some(place) = this.open.as_ref().and_then(|o| o.tools.chosen_text) else {
                        return;
                    };
                    this.controls.in_field = Some((place, words.clone()));
                    this.change_text(Some(Gesture::Words(place)), |text| text.words = words, cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.gesture_over();
                    this.wants_focus = true;
                    cx.notify();
                }
                InputEvent::Blur => this.gesture_over(),
                _ => {}
            });
            self.controls.words = Some((field, typed));
        }
        let (field, _) = self.controls.words.as_ref().expect("just made");
        let now = Some((place, words.clone()));
        if self.controls.in_field != now {
            if field.read(cx).value().as_ref() != words {
                field.update(cx, |field, cx| field.set_value(words, window, cx));
            }
            self.controls.in_field = now;
        }
        if std::mem::take(&mut self.controls.wants_words) {
            field.update(cx, |field, cx| field.focus(window, cx));
        }
        let now = Some((place, (size * 100.).round() as i32));
        if self.controls.on_size != now {
            let percent = (size * 100.).round() as f32;
            self.controls
                .size
                .update(cx, |slider, cx| slider.set_value(percent, window, cx));
            self.controls.on_size = now;
        }
    }

    /// The row of tiles under the picture.
    pub(super) fn tiles(&self, editable: bool, cx: &Context<Self>) -> impl IntoElement + use<> {
        let chosen = self.open.as_ref().and_then(|open| open.tools.tool);
        h_flex().gap_2().children(Tool::ALL.map(|tool| {
            Button::new(tool.id())
                .label(tool.name())
                .selected(chosen == Some(tool))
                .disabled(!editable)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_tool(tool, cx)))
        }))
    }

    // ---- Over the picture ----

    /// Where the picture on show is in the window.
    fn picture_place(open: &Open) -> Option<Bounds<Pixels>> {
        let (image, _) = open.shown.as_ref()?;
        let size = image.size(0);
        let (width, height) = (size.width.0 as f32, size.height.0 as f32);
        if width <= 0. || height <= 0. {
            return None;
        }
        let place = picture_in(open.place.get(), width / height);
        (place.size.width > px(0.) && place.size.height > px(0.)).then_some(place)
    }

    /// The place in the whole picture of a place in the window.
    fn share_of(open: &Open, at: Point<Pixels>) -> Option<(f64, f64)> {
        let place = Self::picture_place(open)?;
        let across = (at.x - place.origin.x).as_f32() / place.size.width.as_f32();
        let down = (at.y - place.origin.y).as_f32() / place.size.height.as_f32();
        let share = (f64::from(across), f64::from(down));
        let (_, shown) = open.shown.as_ref()?;
        Some(shown.uncropped(share))
    }

    fn pressed(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if !open.tools.tool.is_some_and(Tool::drags) {
            return;
        }
        let Some(share) = Self::share_of(open, at) else {
            return;
        };
        open.tools.drag = Some(Drag { path: vec![share] });
        cx.notify();
    }

    fn dragged(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let share = Self::share_of(open, at);
        let Some(drag) = &mut open.tools.drag else {
            return;
        };
        drag.path.extend(share);
        cx.notify();
    }

    fn let_go(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.dragged(at, cx);
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(drag) = open.tools.drag.take() else {
            return;
        };
        let (Some(&from), Some(&to)) = (drag.path.first(), drag.path.last()) else {
            return;
        };
        let (shape, mark_shape, colour) = (
            open.tools.crop_shape,
            open.tools.mark_shape,
            open.tools.mark_colour,
        );
        match open.tools.tool {
            Some(Tool::Crop) => {
                let crop = open.history.edit().crop_drawn(shape, from, to);
                if crop.is_some() {
                    self.change(|history| history.change(|edit| _ = edit.set_crop(crop)), cx);
                }
            }
            Some(Tool::Draw) => {
                if let Some(line) = pen_line(&drag.path) {
                    self.change(
                        |history| history.change(|edit| _ = edit.add_mark(line, colour)),
                        cx,
                    );
                }
            }
            Some(Tool::Shapes) => {
                if let Some(mark) = mark_shape.drawn(from, to) {
                    self.change(
                        |history| history.change(|edit| _ = edit.add_mark(mark, colour)),
                        cx,
                    );
                }
            }
            Some(Tool::Blur) => {
                if let Some(area) = recorder_core::edit::blur::drawn(from, to) {
                    self.change(|history| history.change(|edit| _ = edit.add_blur(area)), cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// The outline over the picture of an area of the whole picture.
    fn outline(open: &Open, area: Area, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let picture = Self::picture_place(open)?;
        let (_, shown) = open.shown.as_ref()?;
        // The area as shares of the picture on show.
        let crop = shown.crop.unwrap_or(Area::WHOLE);
        let area = Area {
            left: (area.left - crop.left) / crop.width,
            top: (area.top - crop.top) / crop.height,
            width: area.width / crop.width,
            height: area.height / crop.height,
        };
        let corner = open.place.get().origin;
        let (width, height) = (picture.size.width, picture.size.height);
        Some(
            div()
                .id(OUTLINE)
                .test_support()
                .absolute()
                .left(picture.origin.x - corner.x + width * area.left as f32)
                .top(picture.origin.y - corner.y + height * area.top as f32)
                .w(width * area.width as f32)
                .h(height * area.height as f32)
                .border_2()
                .border_color(cx.theme().primary),
        )
    }

    /// The preview with what the chosen tool adds to it: it takes a drag,
    /// and shows the crop or what is being drawn.
    pub(super) fn tool_over_the_picture<E>(&self, preview: E, open: &Open, cx: &Context<Self>) -> E
    where
        E: Styled + ParentElement + InteractiveElement,
    {
        let Some(tool) = open.tools.tool.filter(|tool| tool.drags()) else {
            return preview;
        };
        let edit = open.history.edit();
        let drawn = open.tools.drag.as_ref().and_then(|drag| {
            let (&from, &to) = (drag.path.first()?, drag.path.last()?);
            let corners = || {
                Some(Area {
                    left: from.0.min(to.0),
                    top: from.1.min(to.1),
                    width: (to.0 - from.0).abs(),
                    height: (to.1 - from.1).abs(),
                })
            };
            match tool {
                Tool::Crop => edit.crop_drawn(open.tools.crop_shape, from, to),
                Tool::Blur => recorder_core::edit::blur::drawn(from, to),
                Tool::Shapes => corners(),
                _ => None,
            }
        });
        let shown = match (tool, drawn) {
            (_, Some(area)) => Some(area),
            (Tool::Crop, None) => edit.crop,
            _ => None,
        };
        let outline = shown.and_then(|area| Self::outline(open, area, cx));
        let let_go = || {
            cx.listener(|this: &mut Self, event: &MouseUpEvent, _, cx| {
                this.let_go(event.position, cx);
            })
        };
        preview
            .cursor_crosshair()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| this.pressed(event.position, cx)),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.dragged(event.position, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, let_go())
            .on_mouse_up_out(MouseButton::Left, let_go())
            .children(outline)
    }

    // ---- The panels ----

    /// The chosen tool's panel beside the picture.
    pub(super) fn tool_panel(&self, open: &Open, cx: &Context<Self>) -> Option<AnyElement> {
        let tool = open.tools.tool?;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let what = match tool {
            Tool::Crop => self.crop_panel(open, cx),
            Tool::Text => self.text_panel(open, cx),
            Tool::Draw => self.colours_of_marks(open, cx).into_any_element(),
            Tool::Shapes => v_flex()
                .gap_2()
                .child(h_flex().gap_1().children(ShapeMark::ALL.map(|shape| {
                    Button::new(mark_shape_id(shape))
                        .small()
                        .label(shape.name())
                        .selected(open.tools.mark_shape == shape)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(open) = &mut this.open {
                                open.tools.mark_shape = shape;
                            }
                            cx.notify();
                        }))
                })))
                .child(self.colours_of_marks(open, cx))
                .into_any_element(),
            Tool::Blur => {
                let count = open.history.edit().blurs.len();
                v_flex()
                    .gap_2()
                    .child(
                        Label::new(match count {
                            0 => "Nothing is hidden".to_string(),
                            1 => "1 box".to_string(),
                            count => format!("{count} boxes"),
                        })
                        .text_sm()
                        .text_color(muted),
                    )
                    .child(
                        Button::new(REMOVE_BLURS)
                            .ghost()
                            .small()
                            .label("Remove every box")
                            .disabled(count == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.change(
                                    |history| history.change(|edit| edit.blurs.clear()),
                                    cx,
                                );
                            })),
                    )
                    .into_any_element()
            }
            Tool::Colours => self.colours_panel(open, cx),
        };
        let hint = tool
            .hint()
            .map(|hint| Label::new(hint).id(HINT).text_sm().text_color(muted));
        Some(
            v_flex()
                .id(PANEL)
                .test_support()
                .w(px(320.))
                .flex_none()
                .min_h_0()
                .overflow_y_scroll()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(Label::new(tool.name()))
                .children(hint)
                .child(what)
                .into_any_element(),
        )
    }

    fn crop_panel(&self, open: &Open, cx: &Context<Self>) -> AnyElement {
        let shapes = Shape::ALL.map(|shape| {
            Button::new(shape_id(shape))
                .small()
                .label(shape.name())
                .selected(open.tools.crop_shape == shape)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(open) = &mut this.open {
                        open.tools.crop_shape = shape;
                    }
                    // A shape crops to the largest area of it at once; a
                    // free crop is drawn.
                    if shape != Shape::Free {
                        this.change(|history| history.change(|edit| _ = edit.crop_to(shape)), cx);
                    }
                    cx.notify();
                }))
        });
        let (width, height) = open.history.edit().size();
        v_flex()
            .gap_2()
            .child(h_flex().gap_1().children(shapes))
            .child(
                Label::new(format!("{width}×{height}"))
                    .text_sm()
                    .text_color(cx.theme().muted_foreground),
            )
            .child(
                Button::new(WHOLE)
                    .ghost()
                    .small()
                    .label("Keep the whole picture")
                    .disabled(open.history.edit().crop.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change(|history| history.change(|edit| _ = edit.set_crop(None)), cx);
                    })),
            )
            .into_any_element()
    }

    /// A row of colour swatches, each a choice with `chosen` the one
    /// picked, that calls `pick` with its colour.
    fn swatches(
        chosen: Option<Colour>,
        pick: impl Fn(&mut Self, Colour, &mut Context<Self>) + Copy + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (primary, border) = (theme.primary, theme.border);
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(Colour::OFFERED.into_iter().enumerate().map(
                move |(place, (name, colour))| {
                    let [r, g, b] = colour.0.map(u32::from);
                    let is_chosen = chosen == Some(colour);
                    div()
                        .id(colour_id(place))
                        .role(Role::Button)
                        .aria_label(name)
                        .aria_selected(is_chosen)
                        .test_support()
                        .size(px(24.))
                        .rounded_md()
                        .border_2()
                        .border_color(if is_chosen { primary } else { border })
                        .bg(rgb(r << 16 | g << 8 | b))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            pick(this, colour, cx);
                            cx.notify();
                        }))
                },
            ))
            .into_any_element()
    }

    /// The colours the pen and the shapes draw in.
    fn colours_of_marks(&self, open: &Open, cx: &Context<Self>) -> AnyElement {
        Self::swatches(
            Some(open.tools.mark_colour),
            |this, colour, _| {
                if let Some(open) = &mut this.open {
                    open.tools.mark_colour = colour;
                }
            },
            cx,
        )
    }

    fn text_panel(&self, open: &Open, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let edit = open.history.edit();
        let chips = edit.texts.iter().enumerate().map(|(place, text)| {
            let name = match text.has_words() {
                true => format!("Text {}: {}", place + 1, text.words.trim()),
                false => format!("Text {}: empty", place + 1),
            };
            Button::new(text_id(place))
                .small()
                .label(name)
                .selected(open.tools.chosen_text == Some(place))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(open) = &mut this.open {
                        open.tools.chosen_text = Some(place);
                        open.tools.gesture = None;
                    }
                    this.controls.wants_words = true;
                    cx.notify();
                }))
        });
        let add = Button::new(ADD_TEXT)
            .small()
            .label("Add text")
            .on_click(cx.listener(|this, _, _, cx| {
                let mut added = None;
                this.change(
                    |history| {
                        history.change(|edit| added = Some(edit.add_text()));
                        true
                    },
                    cx,
                );
                if let Some(open) = &mut this.open {
                    open.tools.chosen_text = added;
                }
                this.controls.wants_words = true;
                cx.notify();
            }));
        let list = v_flex().gap_1().child(add).children(chips);
        let chosen = open
            .tools
            .chosen_text
            .and_then(|place| Some((place, edit.texts.get(place)?)));
        let (Some((_, text)), Some((words, _))) = (chosen, self.controls.words.as_ref()) else {
            return list.into_any_element();
        };

        let heading = |name: &'static str| Label::new(name).text_xs().text_color(muted);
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
                .child(Label::new(name).text_xs())
        };
        let setter = |set: fn(&mut Text, usize)| {
            move |place: usize| {
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change_text(None, move |text| set(text, place), cx);
                })
            }
        };
        let row = || h_flex().flex_wrap().gap_1();
        let font = setter(|text, place| text.font = Font::ALL[place]);
        let fonts = Font::ALL.into_iter().enumerate().map(|(place, one)| {
            choice(font_id(place), one.name(), text.font == one).on_click(font(place))
        });
        let style = setter(|text, place| text.style = Style::ALL[place]);
        let styles = Style::ALL.into_iter().enumerate().map(|(place, one)| {
            choice(style_id(place), one.name(), text.style == one).on_click(style(place))
        });
        let put = setter(|text, place| text.place = Place::ALL[place]);
        let places = Place::ALL.into_iter().enumerate().map(|(place, one)| {
            choice(place_id(place), one.name(), text.place == one).on_click(put(place))
        });
        let colours = Self::swatches(
            Some(text.colour),
            |this, colour, cx| this.change_text(None, move |text| text.colour = colour, cx),
            cx,
        );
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
                    .child(SliderBar::new(&self.controls.size).accessibility_label("Size")),
            )
            .child(Label::new(format!("{:.0}%", text.size * 100.)).text_xs());
        list.child(Input::new(words).id(WORDS))
            .child(section("Font", row().children(fonts).into_any_element()))
            .child(section("Size", sizer.into_any_element()))
            .child(section("Colour", colours.into_any_element()))
            .child(section("Style", row().children(styles).into_any_element()))
            .child(section("Place", row().children(places).into_any_element()))
            .child(
                Button::new(DELETE_TEXT)
                    .ghost()
                    .small()
                    .label("Delete text")
                    .on_click(cx.listener(|this, _, _, cx| this.delete_chosen(cx))),
            )
            .into_any_element()
    }

    fn colours_panel(&self, open: &Open, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let colours = open.history.edit().colours;
        let look = |look: Option<Look>| {
            let chosen = colours.look.map(|chosen| chosen.look) == look;
            let name = look.map_or("No look", Look::name);
            div()
                .id(look_id(look))
                .role(Role::Button)
                .aria_label(name)
                .aria_selected(chosen)
                .test_support()
                .px_2()
                .py_1()
                .rounded_md()
                .border_2()
                .border_color(if chosen { theme.primary } else { theme.border })
                .bg(if chosen { theme.accent } else { theme.muted })
                .cursor_pointer()
                .child(Label::new(name).text_xs())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(open) = &this.open else {
                        return;
                    };
                    // A look picked is at its full strength.
                    let colours = open
                        .history
                        .edit()
                        .colours
                        .with_look(look)
                        .with_strength(1.0);
                    this.change(
                        |history| history.change(|edit| _ = edit.set_colours(colours)),
                        cx,
                    );
                }))
        };
        let looks = h_flex()
            .flex_wrap()
            .gap_1()
            .child(look(None))
            .children(LOOKS.map(|l| look(Some(l))));
        let row =
            |name: &'static str, bar: &Entity<SliderState>, id: ElementId, value: f64, off| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .w(px(76.))
                            .flex_none()
                            .child(Label::new(name).text_sm()),
                    )
                    .child(
                        div()
                            .id(id)
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(SliderBar::new(bar).accessibility_label(name).disabled(off)),
                    )
                    .child(
                        div().w(px(40.)).flex_none().flex().justify_end().child(
                            Label::new(format!("{}", (value * 100.).round() as i32))
                                .text_sm()
                                .text_color(muted),
                        ),
                    )
            };
        let sliders = SLIDERS
            .into_iter()
            .zip(&self.controls.manual)
            .map(|(slider, bar)| {
                row(
                    slider.name(),
                    bar,
                    slider_id(slider),
                    colours.slider(slider),
                    false,
                )
            });
        v_flex()
            .gap_3()
            .child(
                Button::new(RESET)
                    .ghost()
                    .small()
                    .label("Reset")
                    .disabled(colours == Colours::default())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change(
                            |history| {
                                history.change(|edit| _ = edit.set_colours(Colours::default()))
                            },
                            cx,
                        );
                    })),
            )
            .child(looks)
            .child(row(
                "Strength",
                &self.controls.strength,
                STRENGTH.into(),
                colours.look.map_or(1., |chosen| chosen.strength),
                colours.look.is_none(),
            ))
            .children(sliders)
            .into_any_element()
    }
}
