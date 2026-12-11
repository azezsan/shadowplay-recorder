//! Transitions (#71): the frames around a cut, mixed from two pictures.
//!
//! The edit says what a frame at a time is mixed from
//! (`recorder_core::edit::transition`): the picture that plays, and one
//! that stands still, the first picture of the part that starts or the
//! last of the part that ended. [`Transitions::over`] is handed the
//! frame drawn from the picture that plays, draws the still as its own
//! part shows it, and mixes the two on the graphics card
//! (`transition.wgsl`).
//!
//! The still is not among the pictures a player or an export hands the
//! canvas, so it is decoded here, once, on a thread of its own that is
//! started a little before the transition plays ([`Stills`]). A playing
//! preview then does not wait at the cut for a seek. During an export,
//! which runs below normal priority, the still is decoded so too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use recorder_core::edit::colours::Colours;
use recorder_core::edit::text::{self as texts, Text};
use recorder_core::edit::transition::{Kind, Shown, Still};
use recorder_core::edit::vertical::Framed;
use recorder_core::edit::{self, Area, Edit};
use recorder_core::platform::BelowNormal;
use recorder_media::{DecodeOptions, Decoded, Picture};

use crate::canvas::{Frame, extent};
use crate::renderer::FRAME_FORMAT;
use crate::{Canvas, Error, Renderer, ShownEdit, Size};

/// How long before a transition plays its stills are asked for, in
/// seconds.
const AHEAD: f64 = 2.0;
/// How many stills are kept: those of the transition that plays and of
/// the next.
const KEPT: usize = 4;

/// What draws an edit's transitions for one [`EditCanvas`](crate::EditCanvas).
pub(crate) struct Transitions {
    renderer: Renderer,
    /// Draws the picture that stands still.
    canvas: Canvas,
    /// The still last drawn, kept while the same one is asked for.
    drawn: Option<Drawn>,
    mixer: Option<Mixer>,
    stills: Stills,
}

impl Transitions {
    pub(crate) fn new(renderer: &Renderer) -> Self {
        Self {
            renderer: renderer.clone(),
            canvas: renderer.canvas(),
            drawn: None,
            mixer: None,
            stills: Stills::default(),
        }
    }

    /// The frame of `picture` as the edit's transitions leave it. `frame`
    /// is the picture drawn by itself, at `size`; outside a transition it
    /// comes back as it is.
    pub(crate) fn over(
        &mut self,
        edit: &ShownEdit,
        picture: &Picture,
        frame: Picture,
        size: Size,
    ) -> Result<Picture, Error> {
        let at = picture.starts.as_secs_f64();
        // Joined videos (#70): a still is decoded from the video its part
        // is of.
        let file_of = |edit: &recorder_core::edit::Edit, still: Still| {
            edit.file_of(&edit.parts[edit.part_at(still.edit)])
                .to_path_buf()
        };
        let Some((shown, coming)) = edit.read(|edit| {
            edit.has_transitions().then(|| {
                let shown = edit
                    .shown_transition(at)
                    .map(|shown| (file_of(edit, shown.still), shown));
                let coming: Vec<_> = edit
                    .transition_stills(at, at + AHEAD)
                    .into_iter()
                    .map(|still| (file_of(edit, still), still))
                    .collect();
                (shown, coming)
            })
        }) else {
            return Ok(frame);
        };
        let key = |source: PathBuf, still: Still| Key {
            source,
            at: edit::time(still.source),
            width: picture.width,
        };
        for (file, still) in coming {
            self.stills.want(key(file, still));
        }
        let Some(shown) = shown else {
            return Ok(frame);
        };
        let (file, shown) = shown;
        let key = key(file, shown.still);
        let Some(still) = self.stills.get(&key) else {
            // Said once by whoever failed to decode it. A cut that jumps
            // is better than a preview or an export that stops.
            return Ok(frame);
        };
        // The still as its own part shows it, at the time it is really
        // from: a zoom is where it was in that picture.
        let found = still.starts.as_secs_f64();
        let still_at = (shown.still.edit - (shown.still.source - found).max(0.0)).max(0.0);
        // Blur (#69): what is hidden then stays hidden in the still.
        // Colours (#68): and it is in the colours of its own part.
        // Vertical 9:16 (#67): and in the edit's frame.
        let shape = f64::from(still.width.max(1)) / f64::from(still.height.max(1));
        let (area, blurs, colours) = edit.read(|edit| {
            (
                edit.framed(still_at, shape),
                edit.blurs_at(still_at),
                edit.colours_at(still_at),
            )
        });
        // Text (#65): and the texts on show then are laid over it.
        let still_edit = edit.read(Edit::clone);
        let texts = still_edit.texts_at(still_at);
        let looks: Vec<Looks> = texts.iter().map(Looks::of).collect();
        let same = |drawn: &Drawn| {
            drawn.key == key
                && drawn.texts == looks
                && drawn.area == area
                && drawn.blurs == blurs
                && drawn.colours == colours
                && drawn.size == size
        };
        if !self.drawn.as_ref().is_some_and(same) {
            let frame =
                self.canvas
                    .draw_framed(&still, area, &blurs, &colours, size, &texts, &[])?;
            self.drawn = Some(Drawn {
                key,
                area,
                blurs,
                colours,
                size,
                frame,
                texts: looks,
            });
        }
        let still_frame = &self.drawn.as_ref().expect("just set").frame;
        let (ending, starting) = if shown.after_the_cut {
            (still_frame, &frame)
        } else {
            (&frame, still_frame)
        };
        let renderer = &self.renderer;
        let mixer = self.mixer.get_or_insert_with(|| Mixer::new(renderer));
        let bgra = mixer.mix(renderer, ending, starting, &shown, size)?;
        Ok(Picture { bgra, ..frame })
    }
}

/// A still drawn as its part shows it.
struct Drawn {
    key: Key,
    // Vertical 9:16 (#67): all that makes the frame, not only the area.
    area: Framed,
    blurs: Vec<Area>,
    colours: Colours,
    size: Size,
    frame: Picture,
    /// Text (#65): the texts laid over it, as they were.
    texts: Vec<Looks>,
}

/// A text as it was laid over a still (#65), kept to tell whether the
/// still must be drawn again.
#[derive(PartialEq)]
struct Looks {
    text: Text,
    place: usize,
    opacity: f64,
    down: f64,
    scale: f64,
}

impl Looks {
    fn of(shown: &texts::Shown) -> Self {
        Self {
            text: shown.text.clone(),
            place: shown.place,
            opacity: shown.opacity,
            down: shown.down,
            scale: shown.scale,
        }
    }
}

/// Which still: a picture of a video at a time, decoded no wider than a
/// width.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: PathBuf,
    at: Duration,
    width: u32,
}

/// The longest a frame waits for a transition's still. A still takes a
/// fraction of a second to decode; one that takes this long never comes.
const STILL_WITHIN: Duration = Duration::from_secs(60);

/// A still that was asked for.
enum Slot {
    /// Being decoded on its thread.
    Coming,
    Here(Arc<Picture>),
    Failed,
}

/// The stills of an edit's transitions, each decoded once.
#[derive(Clone, Default)]
struct Stills(Arc<(Mutex<HashMap<Key, Slot>>, Condvar)>);

impl Stills {
    /// Starts decoding the still, unless it is here or on its way.
    fn want(&self, key: Key) {
        let (slots, _) = &*self.0;
        let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
        if slots.contains_key(&key) {
            return;
        }
        if slots.len() >= KEPT {
            slots.retain(|_, slot| matches!(slot, Slot::Coming));
        }
        slots.insert(key.clone(), Slot::Coming);
        drop(slots);
        let stills = self.clone();
        // An export runs below normal priority, so that a game stays
        // smooth; its stills are decoded so too.
        let lowered = recorder_core::platform::is_below_normal();
        let decode = move || {
            // A decode that panics is one that failed: whoever waits for
            // the still is told so.
            let decoding = || decoded(&key.source, key.at, key.width, lowered);
            let slot = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(decoding)) {
                Ok(Ok(picture)) => Slot::Here(Arc::new(picture)),
                Ok(Err(e)) => {
                    log::warn!("a transition is left out: {e}");
                    Slot::Failed
                }
                Err(_) => {
                    log::warn!("a transition is left out: decoding its still failed");
                    Slot::Failed
                }
            };
            let (slots, arrived) = &*stills.0;
            slots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(key, slot);
            arrived.notify_all();
        };
        let named = std::thread::Builder::new().name("transition still".into());
        if let Err(e) = named.spawn(decode) {
            log::warn!("no thread for a transition's still: {e}");
            let (slots, arrived) = &*self.0;
            let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
            slots.retain(|_, slot| !matches!(slot, Slot::Coming));
            arrived.notify_all();
        }
    }

    /// The still, waited for if it is still being decoded, for at most
    /// [`STILL_WITHIN`]. `None` when it could not be decoded in that time.
    fn get(&self, key: &Key) -> Option<Arc<Picture>> {
        self.want(key.clone());
        let (slots, arrived) = &*self.0;
        let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
        let until = std::time::Instant::now() + STILL_WITHIN;
        loop {
            match slots.get(key) {
                Some(Slot::Here(picture)) => return Some(picture.clone()),
                Some(Slot::Coming) => {
                    let left = until.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        log::warn!(
                            "a transition is left out: its still was not decoded within {} s",
                            STILL_WITHIN.as_secs()
                        );
                        return None;
                    }
                    slots = arrived
                        .wait_timeout(slots, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
                Some(Slot::Failed) | None => return None,
            }
        }
    }
}

/// The picture `video` shows at `at`, no wider than `width`, with its HDR
/// signal kept for the canvas to bring down. `lowered` decodes it below
/// normal priority, with the decoder's own threads.
fn decoded(video: &Path, at: Duration, width: u32, lowered: bool) -> Result<Picture, Error> {
    let mut priority = lowered.then(BelowNormal::begin);
    let options = DecodeOptions {
        max_width: width.max(1),
        keep_hdr: true,
        sound: None,
        ..DecodeOptions::default()
    };
    let mut decoder = recorder_media::open(video)?.decoder(options)?;
    if let Some(priority) = &mut priority {
        priority.lower_new_threads();
    }
    decoder.seek(at)?;
    while let Some(decoded) = decoder.next()? {
        if let Decoded::Picture(picture) = decoded {
            return Ok(picture);
        }
    }
    Err(Error::new(
        "could not read a picture for a transition",
        format!("{} has none at {at:?}", video.display()),
    ))
}

/// Mixes two frames of one size into one.
struct Mixer {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    /// Which kind, and how far it has come, as the shader reads them.
    how: wgpu::Buffer,
    sized: Option<Sized>,
}

/// What the mixer keeps between frames of the same size.
struct Sized {
    size: Size,
    ending: wgpu::Texture,
    starting: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    frame: Frame,
}

impl Mixer {
    fn new(renderer: &Renderer) -> Self {
        let device = &renderer.0.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("transition.wgsl"));
        let texture = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("transition"),
            entries: &[
                texture(0),
                texture(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("transition"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("transition"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("corner"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("transition"),
                compilation_options: Default::default(),
                targets: &[Some(FRAME_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let how = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("transition"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            layout,
            pipeline,
            how,
            sized: None,
        }
    }

    /// The frame `shown` makes of the frame of the part that ends and the
    /// frame of the part that starts, both of `size`, as BGRA bytes.
    fn mix(
        &mut self,
        renderer: &Renderer,
        ending: &Picture,
        starting: &Picture,
        shown: &Shown,
        size: Size,
    ) -> Result<Vec<u8>, Error> {
        let card = &*renderer.0;
        for frame in [ending, starting] {
            if Size::of(frame) != size || frame.hdr.is_some() {
                return Err(Error::new(
                    "could not draw the transition",
                    "its two frames are not alike",
                ));
            }
        }
        if !matches!(&self.sized, Some(sized) if sized.size == size) {
            self.sized = Some(Sized::new(renderer, &self.layout, &self.how, size));
        }
        let sized = self.sized.as_ref().expect("just set");
        for (texture, frame) in [(&sized.ending, ending), (&sized.starting, starting)] {
            card.queue.write_texture(
                texture.as_image_copy(),
                &frame.bgra,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size.width * 4),
                    rows_per_image: Some(size.height),
                },
                extent(size),
            );
        }
        // The kinds in the order the shader counts them.
        let which = match shown.kind {
            Kind::Fade => 0.0f32,
            Kind::ThroughBlack => 1.0,
            Kind::Wipe => 2.0,
            Kind::Slide => 3.0,
        };
        let how: Vec<u8> = [which, shown.progress as f32, 0.0, 0.0]
            .iter()
            .flat_map(|number| number.to_ne_bytes())
            .collect();
        card.queue.write_buffer(&self.how, 0, &how);

        let mut encoder = card
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("transition"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &sized.frame.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &sized.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            sized.frame.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &sized.frame.read_back,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(sized.frame.row_step),
                    rows_per_image: Some(size.height),
                },
            },
            extent(size),
        );
        card.queue.submit([encoder.finish()]);
        sized.frame.read(renderer)
    }
}

impl Sized {
    fn new(
        renderer: &Renderer,
        layout: &wgpu::BindGroupLayout,
        how: &wgpu::Buffer,
        size: Size,
    ) -> Self {
        let card = &*renderer.0;
        let texture = |label: &str| {
            card.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent(size),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // A frame's bytes, read as they are.
                format: FRAME_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let (ending, starting) = (texture("ending"), texture("starting"));
        let view =
            |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = card.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("transition"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view(&ending)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view(&starting)),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&card.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: how.as_entire_binding(),
                },
            ],
        });
        Self {
            size,
            ending,
            starting,
            bind_group,
            frame: Frame::new(renderer, size),
        }
    }
}
