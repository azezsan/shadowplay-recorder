//! The share panel's tiles for sites, the caption box and the main button.
//!
//! A tile is drawn for every site the core lists
//! (`recorder_core::site_browser::sites::ALL`). Choosing one sets the cut
//! to what the site takes and turns the main button into "Post to X".
//! The Everywhere tile (#57) stands for X, TikTok and Instagram together:
//! the cut is what the strictest of them takes, and the one caption goes
//! to them all.
//! The post itself is `crate::posting`'s: it goes on when the panel
//! closes, and a line across the bottom of the panel follows it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::{ActiveTheme, Disableable, Selectable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, ElementId, Entity, Focusable, Window, div};
use recorder_core::posting::{caption, copy, everywhere};
use recorder_core::site_browser::sites::{self, Listed};
use recorder_media::Codec;

use super::{Drag, ShareView};
use crate::posting::line::{self, PostLine};
use crate::posting::{self, Order, posting};

/// The box the caption and hashtags are written in.
pub const CAPTION: &str = "share-caption";
/// The main button: "Choose where to share", then "Post to X".
pub const POST: &str = "share-post-button";
pub const CHOOSE_WHERE: &str = "Choose where to share";
/// The line under the main button that says what is the user's to do.
pub const NOTE: &str = "share-site-note";

/// #57: the tile that posts to X, TikTok and Instagram together.
pub const EVERYWHERE: &str = "share-site-everywhere";

/// The tile of the site with this name.
pub fn site_id(name: &str) -> ElementId {
    ElementId::Name(format!("share-site-{name}").into())
}

/// The tile that is chosen: one site's, or Everywhere (#57).
#[derive(Clone, Copy)]
enum Chosen {
    Site(&'static Listed),
    Everywhere,
}

impl Chosen {
    fn is(self, other: Self) -> bool {
        match (self, other) {
            (Self::Site(one), Self::Site(other)) => one.name == other.name,
            (Self::Everywhere, Self::Everywhere) => true,
            _ => false,
        }
    }

    /// The longest part the choice takes.
    fn longest(self, cx: &mut gpui_kit::App) -> std::time::Duration {
        match self {
            // Vertical 9:16 (#67): a Short is shorter.
            Self::Site(listed) => posting::vertical::post_limits(listed, cx).longest,
            Self::Everywhere => posting::everywhere_longest(cx),
        }
    }
}

/// What the panel holds for posting, for the video that is open.
#[derive(Default)]
pub(super) struct Choice {
    /// The tile that is chosen.
    chosen: Option<Chosen>,
    /// The user moved the cut themselves.
    touched: bool,
    /// The caption box, once a site was chosen.
    caption: Option<Entity<InputState>>,
    /// Whether the video is already what every site plays: H.264 with
    /// AAC sound or none, at normal brightness.
    plays_everywhere: Option<bool>,
    line: Option<Entity<PostLine>>,
    // #58: the temporary link of the open video.
    pub(super) link: super::link::Held,
    // Vertical 9:16 (#67): the row's position slider.
    pub(super) vertical: super::vertical::Held,
}

// #58: what the Temporary link tile reads of the choice.
impl Choice {
    pub(super) fn chosen(&self) -> Option<&'static Listed> {
        // #57: Everywhere is no one site.
        match self.chosen? {
            Chosen::Site(listed) => Some(listed),
            Chosen::Everywhere => None,
        }
    }

    pub(super) fn plays_everywhere(&self) -> bool {
        self.plays_everywhere.unwrap_or(false)
    }
}

impl Choice {
    /// Another video was opened: nothing is chosen for it yet.
    pub(super) fn opened(&mut self) {
        *self = Self {
            line: self.line.take(),
            ..Self::default()
        };
    }

    /// The user moved the cut.
    pub(super) fn cut_moved(&mut self) {
        self.touched = true;
    }

    /// The caption box has the keyboard: a space is a space there.
    pub(super) fn is_typing(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        self.caption
            .as_ref()
            .is_some_and(|caption| caption.focus_handle(cx).is_focused(window))
    }
}

impl ShareView {
    /// The cut a drag asks for, held to what the chosen site takes.
    pub(super) fn held_to_the_site(
        &self,
        cut: recorder_core::share::Cut,
        drag: Drag,
        cx: &mut Context<Self>,
    ) -> recorder_core::share::Cut {
        let Some(chosen) = self.site.chosen else {
            return cut;
        };
        let moved = match drag {
            Drag::Start => copy::Moved::Start,
            Drag::End => copy::Moved::End,
            // The whole cut moves; its length stays.
            Drag::Middle { .. } => return cut,
        };
        copy::held_to(cut, chosen.longest(cx), moved)
    }

    /// A site's tile was pressed: it is chosen, or let go of.
    pub(super) fn choose_site(&mut self, listed: &'static Listed, cx: &mut Context<Self>) {
        self.choose_tile(Chosen::Site(listed), cx);
    }

    /// A tile was pressed: it is chosen, or let go of.
    fn choose_tile(&mut self, tile: Chosen, cx: &mut Context<Self>) {
        if self.site.chosen.is_some_and(|chosen| chosen.is(tile)) {
            self.site.chosen = None;
            cx.notify();
            return;
        }
        self.site.chosen = Some(tile);
        let longest = tile.longest(cx);
        if let Some(open) = &mut self.open
            && let Some(source) = open.source
        {
            let cut = copy::cut_for(open.cut, self.site.touched, source.length, longest);
            if cut != open.cut {
                open.cut = cut;
                open.said = None;
                if let Some(playback) = &open.playback {
                    playback.player().pause();
                    playback.player().seek(cut.start);
                }
            }
            if self.site.plays_everywhere.is_none() {
                self.site.plays_everywhere = Some(plays_everywhere(&open.video));
            }
        }
        cx.notify();
    }

    /// The main button was pressed with a site chosen.
    fn post(&mut self, cx: &mut Context<Self>) {
        // #58: the Temporary link tile is chosen.
        if self.site.chosen().is_some_and(super::link::is_link) {
            return self.link_pressed(cx);
        }
        let (Some(chosen), Some(open)) = (self.site.chosen, &self.open) else {
            return;
        };
        let Some(source) = open.source else {
            return;
        };
        let caption = self
            .site
            .caption
            .as_ref()
            .map(|caption| caption.read(cx).value().to_string())
            .unwrap_or_default();
        let plays_everywhere = self.site.plays_everywhere.unwrap_or(false);
        let listed = match chosen {
            Chosen::Site(listed) => listed,
            // One caption and one cut for every site (#57).
            Chosen::Everywhere => {
                let order = posting::ToEverywhere {
                    video: open.video.clone(),
                    source,
                    plays_everywhere,
                    cut: open.cut,
                    caption,
                    game: self.game(cx),
                };
                posting(cx).update(cx, |posting, cx| posting.start_everywhere(order, cx));
                cx.notify();
                return;
            }
        };
        let limits = posting::limits(listed, cx);
        let order = Order {
            listed,
            video: open.video.clone(),
            source,
            plan: copy::plan(&source, plays_everywhere, open.cut, &limits),
            caption,
            game: self.game(cx),
        };
        posting(cx).update(cx, |posting, cx| posting.start(order, cx));
        cx.notify();
    }

    /// The game the open video is of.
    fn game(&self, cx: &Context<Self>) -> Option<String> {
        let open = self.open.as_ref()?;
        let folder = self.settings.read(cx).recordings_folder();
        caption::game_of(&open.video, folder.as_deref())
    }

    /// The sites' tiles, and under them the caption box, the main button
    /// and the line that follows a post.
    pub(super) fn site_tiles(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let posting = posting(cx);
        let chosen = self.site.chosen;
        if chosen.is_some() && self.site.caption.is_none() {
            let filled = caption::filled(self.game(cx).as_deref(), posting.read(cx).hashtags());
            self.site.caption = Some(cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Caption and hashtags")
                    .default_value(filled)
            }));
        }
        if self.site.line.is_none() {
            self.site.line = Some(cx.new(|cx| PostLine::new(line::IN_PANEL, cx)));
        }
        // #58: a temporary link has no caption, and a part that has a live
        // link is offered it.
        let for_link = self.site.chosen().is_some_and(super::link::is_link);
        let live = self.live_link(cx);
        // A post changes what the main button offers.
        let busy = posting.read(cx).busy();
        let can_post = self.open.as_ref().is_some_and(|open| open.source.is_some());

        let tiles = sites::ALL
            .iter()
            .copied()
            .enumerate()
            .map(|(place, listed)| {
                let is_chosen = chosen.is_some_and(|chosen| chosen.is(Chosen::Site(listed)));
                div()
                    .id(site_id(listed.name))
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(listed.label)
                    .aria_selected(is_chosen)
                    .test_support()
                    .child(
                        Button::new(("share-site-button", place))
                            .small()
                            .label(listed.label)
                            .selected(is_chosen)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.choose_site(listed, cx)),
                            ),
                    )
            });
        // #57: Everywhere, after the sites it stands for.
        let everywhere = {
            let is_chosen = chosen.is_some_and(|chosen| chosen.is(Chosen::Everywhere));
            div()
                .id(EVERYWHERE)
                .role(gpui_kit::Role::RadioButton)
                .aria_label("Everywhere")
                .aria_selected(is_chosen)
                .test_support()
                .child(
                    Button::new("share-site-everywhere-button")
                        .small()
                        .label("Everywhere")
                        .selected(is_chosen)
                        .on_click(
                            cx.listener(|this, _, _, cx| this.choose_tile(Chosen::Everywhere, cx)),
                        ),
                )
        };
        // #58: a temporary link has no caption.
        let caption_for = chosen.filter(|_| !for_link);
        let caption = caption_for.and(self.site.caption.as_ref()).map(|caption| {
            v_flex()
                .gap_1()
                .child(
                    Label::new("Caption and hashtags")
                        .text_xs()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(Input::new(caption).id(CAPTION).small())
        });
        let note = chosen.map(|chosen| {
            if for_link {
                return self.link_note(live.as_ref(), cx);
            }
            Label::new(match chosen {
                Chosen::Everywhere => everywhere::note(&everywhere::sites()),
                Chosen::Site(listed) if listed.posts_by_itself() => format!(
                    "The video is posted from {}'s own page. There is nothing for you to press.",
                    listed.label
                ),
                // What is the user's to do there is the site's own (#56).
                Chosen::Site(listed) => sites::note(listed),
            })
            .id(NOTE)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .into_any_element()
        });
        let label = match chosen {
            Some(_) if for_link => Self::link_label(live.as_ref()).to_string(),
            Some(Chosen::Site(listed)) => format!("Post to {}", listed.label),
            Some(Chosen::Everywhere) => "Post everywhere".to_string(),
            None => CHOOSE_WHERE.to_string(),
        };
        v_flex()
            .gap_2()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .children(tiles)
                    // #57: Everywhere, after the sites it stands for.
                    .child(everywhere)
                    // #58: the Temporary link tile.
                    .child(self.link_tile(cx)),
            )
            // #58: shown until something is chosen, then the note says more.
            .children(chosen.is_none().then(|| self.link_says(cx)))
            .children(caption)
            .child(
                Button::new(POST)
                    .primary()
                    .label(label)
                    .disabled(chosen.is_none() || (busy && live.is_none()) || !can_post)
                    .on_click(cx.listener(|this, _, _, cx| this.post(cx))),
            )
            .children(note)
            .into_any_element()
    }

    /// The line that follows a post, across the bottom of the panel.
    pub(super) fn post_line(&self, cx: &mut Context<Self>) -> Option<Entity<PostLine>> {
        let line = self.site.line.clone()?;
        posting(cx).read(cx).has_line().then_some(line)
    }
}

/// Whether `video` is already what every site plays.
pub(super) fn plays_everywhere(video: &std::path::Path) -> bool {
    let Ok(media) = recorder_media::open(video) else {
        return false;
    };
    let facts = media.facts();
    let picture = facts
        .picture
        .as_ref()
        .is_some_and(|picture| picture.codec == Codec::H264 && !picture.hdr);
    let sound = facts
        .sound_tracks
        .first()
        .is_none_or(|sound| sound.codec == Codec::Aac);
    picture && sound
}
