//! Drawing one picture into a frame.

use std::sync::mpsc;
use std::time::Duration;

use recorder_core::edit::Area;
use recorder_core::edit::colours::{Colours, Matrix};
use recorder_core::edit::picture::Mark;
use recorder_core::edit::text::{Shown, Text};
use recorder_core::edit::vertical::{BACKGROUND_SQUARE, Framed};
use recorder_media::{HdrSignal, Picture};

use crate::renderer::FRAME_FORMAT;
use crate::text::Letters;
use crate::{Error, Renderer, Size};

/// Draws frames, one at a time, and keeps the graphics card's memory for
/// them between frames of the same size. Make one with
/// [`Renderer::canvas`].
pub struct Canvas {
    renderer: Renderer,
    source: Option<Source>,
    frame: Option<Frame>,
    /// The area of the picture that is shown, as the shader reads it.
    shown: wgpu::Buffer,
    // Colours (#68).
    colours: ColoursOnCard,

    /// The fonts, from the first text on (#65).
    letters: Option<Letters>,
    /// The texts drawn into the last frame, kept for the next.
    laid: Vec<Laid>,
    /// Vertical 9:16 (#67): the same as `shown` for what is drawn behind it.
    behind: wgpu::Buffer,
    // A screenshot's marks (#72).
    /// The marks drawn into the last frame, for a picture of that size,
    /// kept for the next.
    marked: Option<(Vec<Mark>, Size, Laid)>,
}

/// The picture being drawn, on the graphics card.
struct Source {
    size: Size,
    hdr: Option<HdrSignal>,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    /// Vertical 9:16 (#67): the picture with what is drawn behind it.
    behind_group: wgpu::BindGroup,
    /// Blur (#69): the picture's smaller copies, from the first frame
    /// that blurs something.
    shrinks: Option<crate::blur::Shrinks>,
}

/// The frame drawn into, and the memory it is read back through.
// Transitions (#71) mix into one of their own: hence `pub(crate)`.
pub(crate) struct Frame {
    pub(crate) size: Size,
    pub(crate) texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) read_back: wgpu::Buffer,
    /// Bytes from one row's start to the next in `read_back`, which the
    /// graphics card wants rounded up.
    pub(crate) row_step: u32,
}

impl Canvas {
    pub(crate) fn new(renderer: Renderer) -> Self {
        let buffer = |label| {
            renderer.0.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: crate::blur::SHOWN_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let (shown, behind) = (buffer("shown area"), buffer("behind"));
        Self {
            colours: ColoursOnCard::new(&renderer),
            renderer,
            source: None,
            frame: None,
            shown,
            letters: None,
            laid: Vec::new(),
            behind,
            marked: None,
        }
    }

    /// Draws `picture` into a frame of `size`: as large as fits, in the
    /// middle, with black around it where the shapes differ. A picture
    /// that kept its HDR signal comes out at normal brightness. The frame
    /// has the picture's times.
    pub fn draw(&mut self, picture: &Picture, size: Size) -> Result<Picture, Error> {
        self.draw_area(picture, Area::WHOLE, size)
    }

    /// Draws `area` of `picture` into a frame of `size`, as
    /// [`draw`](Self::draw) does all of it: the area takes the place in
    /// the frame that the whole picture would, so a zoom never changes
    /// where the black is. Between the picture's pixels it is read as a
    /// blend of its neighbours.
    pub fn draw_area(
        &mut self,
        picture: &Picture,
        area: Area,
        size: Size,
    ) -> Result<Picture, Error> {
        self.draw_blurred(picture, area, &[], size)
    }

    /// Draws `area` of `picture` as [`draw_area`](Self::draw_area) does,
    /// with what is under each of `blurs` hidden (#69). A box is a place
    /// in the picture, as shares of it, whatever area of it is shown.
    /// What is under one is averaged over squares
    /// [`SQUARE`](recorder_core::edit::blur::SQUARE) of the box's shorter
    /// side, which are blended into each other. No more than
    /// [`MOST_BLURS`](recorder_core::edit::blur::MOST_BLURS) are taken.
    pub fn draw_blurred(
        &mut self,
        picture: &Picture,
        area: Area,
        blurs: &[Area],
        size: Size,
    ) -> Result<Picture, Error> {
        self.draw_dressed(picture, area, blurs, &Colours::default(), size, &[])
    }

    // Colours (#68).
    /// Draws all of `picture` as [`draw`](Self::draw) does, in `colours`.
    pub fn draw_with_colours(
        &mut self,
        picture: &Picture,
        size: Size,
        colours: &Colours,
    ) -> Result<Picture, Error> {
        self.draw_dressed(picture, Area::WHOLE, &[], colours, size, &[])
    }

    /// Draws `picture` as [`draw`](Self::draw) does, with `texts` laid
    /// over it (#65).
    pub fn draw_with(
        &mut self,
        picture: &Picture,
        size: Size,
        texts: &[Shown],
    ) -> Result<Picture, Error> {
        self.draw_dressed(picture, Area::WHOLE, &[], &Colours::default(), size, texts)
    }

    // Colours (#68).
    /// Draws `area` of `picture` with `blurs` as
    /// [`draw_blurred`](Self::draw_blurred) does, in `colours`: a look and
    /// the manual sliders, applied last, to the picture once it is at
    /// normal brightness. Every other draw is this one with something
    /// left out, and this is the one place colours are applied, for a
    /// preview and an export alike.
    ///
    /// `texts` are laid over it after, the last on top (#65). A text is
    /// placed on the picture's place in the frame, not on the black around
    /// it, and is not zoomed with the picture under it, hidden by a blur
    /// or put in the colours: it keeps the colour it was given.
    pub fn draw_dressed(
        &mut self,
        picture: &Picture,
        area: Area,
        blurs: &[Area],
        colours: &Colours,
        size: Size,
        texts: &[Shown],
    ) -> Result<Picture, Error> {
        let shape = f64::from(picture.width.max(1)) / f64::from(picture.height.max(1));
        let framed = Framed {
            area,
            shape,
            background: None,
        };
        self.draw_framed(picture, framed, blurs, colours, size, texts, &[])
    }

    /// Draws `picture` into a frame of `size` as `framed` says (#67): its
    /// area at its shape, as large as fits and in the middle, over its
    /// background, which fills the frame mirrored and blurred, all in
    /// `colours`, with `texts` laid over the picture's place in it. With
    /// no background it is [`draw_dressed`](Self::draw_dressed).
    ///
    /// `marks` (#72, a screenshot's pen lines and shapes) are laid over
    /// the picture's place before the texts, and like them keep their
    /// colours.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_framed(
        &mut self,
        picture: &Picture,
        framed: Framed,
        blurs: &[Area],
        colours: &Colours,
        size: Size,
        texts: &[Shown],
        marks: &[Mark],
    ) -> Result<Picture, Error> {
        let area = framed.area;
        let card = &*self.renderer.0;
        let from = Size::of(picture);
        for side in [from.width, from.height, size.width, size.height] {
            if side == 0 || side > card.longest_side {
                return Err(Error::new(
                    "could not draw the frame",
                    format!(
                        "{} by {} into {} by {} is more than the graphics card takes",
                        from.width, from.height, size.width, size.height
                    ),
                ));
            }
        }
        if picture.bgra.len() != from.width as usize * from.height as usize * 4 {
            return Err(Error::new(
                "could not draw the frame",
                "the picture does not hold its own size",
            ));
        }

        // The picture's place in the frame: its own shape, or the frame's
        // shape when it is made vertical (#67).
        let picture_shape = f64::from(from.width.max(1)) / f64::from(from.height.max(1));
        let (width, height) = if (framed.shape - picture_shape).abs() < 1e-9 {
            from.fitted(size)
        } else {
            fitted_shape(framed.shape, size)
        };
        let (width, height) = (width.clamp(1, size.width), height.clamp(1, size.height));
        // The texts are laid on the picture's place in the frame (#65).
        self.lay(texts, Size::new(width, height));
        // A screenshot's marks (#72).
        self.mark(marks, Size::new(width, height));
        let card = &*self.renderer.0;

        if !matches!(&self.source, Some(s) if s.size == from && s.hdr == picture.hdr) {
            self.source = Some(Source::new(
                &self.renderer,
                from,
                picture.hdr,
                &self.shown,
                &self.behind,
            ));
        }
        if !matches!(&self.frame, Some(f) if f.size == size) {
            self.frame = Some(Frame::new(&self.renderer, size));
        }
        // Blur (#69): the smaller copies are made once they are needed.
        let blurs_anything = !blurs.is_empty() || framed.background.is_some();
        if let Some(source) = self.source.as_mut().filter(|_| blurs_anything) {
            source
                .shrinks
                .get_or_insert_with(|| crate::blur::Shrinks::new(&self.renderer, &source.texture));
        }
        let (source, frame) = (
            self.source.as_ref().expect("just set"),
            self.frame.as_ref().expect("just set"),
        );

        card.queue.write_texture(
            source.texture.as_image_copy(),
            &picture.bgra,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(from.width * 4),
                rows_per_image: Some(from.height),
            },
            extent(from),
        );

        let shown = crate::blur::shown_bytes(area, blurs);
        card.queue.write_buffer(&self.shown, 0, &shown);
        self.colours.set(&self.renderer, colours);
        if let Some(background) = framed.background {
            let behind = crate::blur::behind_bytes(background, &[], Some(BACKGROUND_SQUARE));
            card.queue.write_buffer(&self.behind, 0, &behind);
        }

        let mut encoder = card
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        // Blur (#69): a blurred pixel is read from the picture's smaller
        // copies, which are drawn from this picture first.
        if let Some(shrinks) = source.shrinks.as_ref().filter(|_| blurs_anything) {
            shrinks.draw(card, &mut encoder, picture.hdr);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &frame.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            // Vertical 9:16 (#67): the background fills the frame first.
            if framed.background.is_some() {
                pass.set_viewport(0.0, 0.0, size.width as f32, size.height as f32, 0.0, 1.0);
                pass.set_pipeline(card.pipeline(picture.hdr));
                pass.set_bind_group(0, &source.behind_group, &[]);
                pass.set_bind_group(1, &self.colours.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            pass.set_viewport(
                ((size.width - width) / 2) as f32,
                ((size.height - height) / 2) as f32,
                width as f32,
                height as f32,
                0.0,
                1.0,
            );
            pass.set_pipeline(card.pipeline(picture.hdr));
            pass.set_bind_group(0, &source.bind_group, &[]);
            pass.set_bind_group(1, &self.colours.bind_group, &[]);
            pass.draw(0..3, 0..1);
            // A screenshot's marks (#72), under the texts.
            if let Some((_, _, laid)) = &self.marked {
                pass.set_pipeline(&card.text);
                pass.set_bind_group(0, &laid.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            // Over the picture, in the same viewport (#65).
            for laid in &self.laid {
                pass.set_pipeline(&card.text);
                pass.set_bind_group(0, &laid.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        encoder.copy_texture_to_buffer(
            frame.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &frame.read_back,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(frame.row_step),
                    rows_per_image: Some(size.height),
                },
            },
            extent(size),
        );
        card.queue.submit([encoder.finish()]);

        let bgra = frame.read(&self.renderer)?;
        Ok(Picture {
            at: picture.at,
            starts: picture.starts,
            width: size.width,
            height: size.height,
            bgra,
            hdr: None,
        })
    }
}

/// A text drawn for the picture's size in the frame, on the graphics
/// card (#65).
struct Laid {
    /// Which of the edit's texts it is, what it said and how it looked
    /// when it was drawn, and the size it was drawn for.
    place: usize,
    text: Text,
    size: Size,
    /// Where it sits in the picture, as shares of it: left, top, width,
    /// height.
    sits: [f32; 4],
    /// Where and how it is laid this frame, for the shader.
    how: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl Canvas {
    /// Makes `laid` the texts to draw into this frame, over a picture
    /// that takes `size` of it. A text is drawn into its own picture once
    /// and kept for as long as it shows unchanged; its motion costs only
    /// a few numbers a frame.
    fn lay(&mut self, texts: &[Shown], size: Size) {
        let mut kept = std::mem::take(&mut self.laid);
        for shown in texts {
            if shown.opacity <= 0.0 || shown.scale <= 0.0 {
                continue;
            }
            // When and on which video it shows is no part of how it looks.
            let looks = Text {
                start: 0.0,
                end: 0.0,
                video: 0,
                ..shown.text.clone()
            };
            let was = kept.iter().position(|laid| {
                laid.place == shown.place && laid.size == size && laid.text == looks
            });
            let laid = match was {
                Some(was) => kept.swap_remove(was),
                None => {
                    let letters = self.letters.get_or_insert_with(Letters::new);
                    let Some(drawn) = letters.draw(&looks, size) else {
                        continue;
                    };
                    Laid::new(&self.renderer, shown.place, looks, size, &drawn)
                }
            };
            let mut how = Vec::with_capacity(32);
            let motion = [
                shown.down as f32,
                shown.scale as f32,
                shown.opacity as f32,
                0.0,
            ];
            for value in laid.sits.into_iter().chain(motion) {
                how.extend_from_slice(&value.to_le_bytes());
            }
            self.renderer.0.queue.write_buffer(&laid.how, 0, &how);
            self.laid.push(laid);
        }
    }
}

// A screenshot's marks (#72).
impl Canvas {
    /// Makes `marked` the marks to draw into this frame, over a picture
    /// that takes `size` of it. They are drawn into one picture of that
    /// size, kept for as long as they and the size stay the same.
    fn mark(&mut self, marks: &[Mark], size: Size) {
        if marks.is_empty() {
            self.marked = None;
            return;
        }
        if matches!(&self.marked, Some((m, s, _)) if m == marks && *s == size) {
            return;
        }
        self.marked = crate::marks::draw(marks, size).map(|drawn| {
            // Laid as a text is, over all of the picture, standing still.
            let laid = Laid::new(&self.renderer, usize::MAX, Text::default(), size, &drawn);
            let mut how = Vec::with_capacity(32);
            for value in laid.sits.into_iter().chain([0.0, 1.0, 1.0, 0.0]) {
                how.extend_from_slice(&value.to_le_bytes());
            }
            self.renderer.0.queue.write_buffer(&laid.how, 0, &how);
            (marks.to_vec(), size, laid)
        });
    }
}

impl Laid {
    fn new(
        renderer: &Renderer,
        place: usize,
        text: Text,
        size: Size,
        drawn: &crate::text::Drawn,
    ) -> Self {
        let card = &*renderer.0;
        let drawn_size = Size::new(drawn.width, drawn.height);
        let texture = card.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("text"),
            size: extent(drawn_size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        card.queue.write_texture(
            texture.as_image_copy(),
            &drawn.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(drawn.width * 4),
                rows_per_image: Some(drawn.height),
            },
            extent(drawn_size),
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let how = card.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("text"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = card.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("text"),
            layout: &card.text_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&card.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: how.as_entire_binding(),
                },
            ],
        });
        let (wide, high) = (size.width as f32, size.height as f32);
        Self {
            place,
            text,
            size,
            sits: [
                drawn.left as f32 / wide,
                drawn.top as f32 / high,
                drawn.width as f32 / wide,
                drawn.height as f32 / high,
            ],
            how,
            bind_group,
        }
    }
}

impl Source {
    fn new(
        renderer: &Renderer,
        size: Size,
        hdr: Option<HdrSignal>,
        shown: &wgpu::Buffer,
        behind: &wgpu::Buffer,
    ) -> Self {
        let card = &*renderer.0;
        let texture = card.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("picture"),
            size: extent(size),
            // Blur (#69): the smaller levels are the picture's smaller
            // copies, drawn into when a frame blurs something.
            mip_level_count: crate::blur::levels(size),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Neither is marked as sRGB: the bytes are read as they are.
            format: match hdr {
                None => wgpu::TextureFormat::Bgra8Unorm,
                // Ten bits a colour, red lowest: how the decoder packs a
                // kept HDR signal.
                Some(_) => wgpu::TextureFormat::Rgb10a2Unorm,
            },
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = |shown: &wgpu::Buffer| {
            card.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("picture"),
                layout: &card.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&card.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: shown.as_entire_binding(),
                    },
                ],
            })
        };
        let (bind_group, behind_group) = (group(shown), group(behind));
        Self {
            size,
            hdr,
            texture,
            bind_group,
            behind_group,
            shrinks: None,
        }
    }
}

impl Frame {
    pub(crate) fn new(renderer: &Renderer, size: Size) -> Self {
        let card = &*renderer.0;
        let texture = card.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame"),
            size: extent(size),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FRAME_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let row_step = (size.width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let read_back = card.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame read back"),
            size: u64::from(row_step) * u64::from(size.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            size,
            texture,
            view,
            read_back,
            row_step,
        }
    }

    /// Waits for the frame just drawn and copies it into memory. A card
    /// that has not answered within [`ANSWER_WITHIN`] is an error, not a
    /// wait for ever.
    pub(crate) fn read(&self, renderer: &Renderer) -> Result<Vec<u8>, Error> {
        let failed = |e: &dyn std::fmt::Display| Error::new("could not read the frame back", e);
        let card = &*renderer.0;
        let (sender, receiver) = mpsc::channel();
        self.read_back
            .map_async(wgpu::MapMode::Read, .., move |result| {
                let _ = sender.send(result);
            });
        let late = || {
            failed(&format!(
                "the graphics card did not answer within {} s",
                ANSWER_WITHIN.as_secs()
            ))
        };
        card.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(ANSWER_WITHIN),
            })
            .map_err(|e| match e {
                wgpu::PollError::Timeout => late(),
                e => failed(&e),
            })?;
        // The answer may come through another thread's poll of the same
        // card: it is waited for no longer either.
        receiver
            .recv_timeout(ANSWER_WITHIN)
            .map_err(|_| late())?
            .map_err(|e| failed(&e))?;
        let row = self.size.width as usize * 4;
        let mut bgra = Vec::with_capacity(row * self.size.height as usize);
        {
            let mapped = self
                .read_back
                .get_mapped_range(..)
                .map_err(|e| failed(&e))?;
            for padded in mapped.chunks(self.row_step as usize) {
                bgra.extend_from_slice(&padded[..row]);
            }
        }
        self.read_back.unmap();
        Ok(bgra)
    }
}

/// The longest the graphics card is waited for to finish a frame. A
/// frame takes milliseconds; one that takes this long never comes.
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

/// The largest size of `shape` (width over height) that fits in `room`
/// (#67).
fn fitted_shape(shape: f64, room: Size) -> (u32, u32) {
    let (width, height) = (f64::from(room.width), f64::from(room.height));
    if width / height.max(1.0) >= shape {
        ((height * shape).round() as u32, room.height)
    } else {
        (room.width, (width / shape).round() as u32)
    }
}

pub(crate) fn extent(size: Size) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: size.width,
        height: size.height,
        depth_or_array_layers: 1,
    }
}

// Colours (#68).
/// A canvas's colours where the shader reads them: the twelve numbers of
/// a [`Matrix`].
struct ColoursOnCard {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// What the buffer holds, so that it is written only on a change.
    held: Option<Matrix>,
}

impl ColoursOnCard {
    fn new(renderer: &Renderer) -> Self {
        let card = &*renderer.0;
        let buffer = card.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("colours"),
            // Three rows of four numbers.
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = card.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("colours"),
            layout: &card.colours_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Self {
            buffer,
            bind_group,
            held: None,
        }
    }

    fn set(&mut self, renderer: &Renderer, colours: &Colours) {
        let matrix = if colours.changes_nothing() {
            Matrix::SAME
        } else {
            colours.matrix()
        };
        if self.held == Some(matrix) {
            return;
        }
        let bytes: Vec<u8> = matrix
            .0
            .iter()
            .flatten()
            .flat_map(|number| number.to_ne_bytes())
            .collect();
        renderer.0.queue.write_buffer(&self.buffer, 0, &bytes);
        self.held = Some(matrix);
    }
}
