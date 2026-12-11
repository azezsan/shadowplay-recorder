//! Blur (#69): what the canvas needs to hide what is under a box.
//!
//! A blurred pixel is read from a smaller copy of the picture, in which
//! every pixel is the average of a square of the picture, and blended
//! with its neighbours there. The copies are the picture's own texture's
//! smaller levels, each drawn from the one above it at half the size, and
//! they are only made for a frame that blurs something. Which copy a box
//! reads is the core's rule ([`SQUARE`]); the shader applies it, so the
//! same box hides the same share of a picture at any size.

use recorder_core::edit::Area;
use recorder_core::edit::blur::{MOST_BLURS, SQUARE};
use recorder_media::HdrSignal;

use crate::renderer::Card;
use crate::{Renderer, Size};

/// How many bytes the shader's `Shown` takes: the area, how the frame is
/// blurred, and the boxes.
pub(crate) const SHOWN_BYTES: u64 = 16 + 16 + 16 * MOST_BLURS as u64
    // Vertical 9:16 (#67): how the whole frame is drawn.
    + 16;

/// What the shader reads about a frame: the `area` of the picture it
/// shows and the boxes that are blurred, of which no more than
/// [`MOST_BLURS`] are taken.
pub(crate) fn shown_bytes(area: Area, blurs: &[Area]) -> Vec<u8> {
    behind_bytes(area, blurs, None)
}

/// As [`shown_bytes`], and with `behind` (#67) the background of a
/// vertical frame: mirrored left to right, and all of it blurred over
/// squares of this share of the picture's shorter side.
pub(crate) fn behind_bytes(area: Area, blurs: &[Area], behind: Option<f64>) -> Vec<u8> {
    let blurs = &blurs[..blurs.len().min(MOST_BLURS)];
    let mut shares = vec![area.left, area.top, area.width, area.height];
    shares.extend([blurs.len() as f64, SQUARE, 0.0, 0.0]);
    for blur in blurs {
        shares.extend([blur.left, blur.top, blur.width, blur.height]);
    }
    shares.resize((SHOWN_BYTES / 4) as usize - 4, 0.0);
    match behind {
        Some(square) => shares.extend([1.0, square, 0.0, 0.0]),
        None => shares.extend([0.0; 4]),
    }
    shares
        .iter()
        .flat_map(|share| (*share as f32).to_ne_bytes())
        .collect()
}

/// How many levels a picture's texture has: the picture, and each half
/// of the one before down to a single pixel.
pub(crate) fn levels(size: Size) -> u32 {
    u32::BITS - size.width.max(size.height).max(1).leading_zeros()
}

/// The smaller copies of one picture's texture, and how each is drawn.
pub(crate) struct Shrinks {
    steps: Vec<Step>,
}

/// One level drawn from the level above it.
struct Step {
    into: wgpu::TextureView,
    from: wgpu::BindGroup,
}

impl Shrinks {
    pub(crate) fn new(renderer: &Renderer, texture: &wgpu::Texture) -> Self {
        let card = &*renderer.0;
        let level = |level: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let steps = (1..texture.mip_level_count())
            .map(|into| Step {
                into: level(into),
                from: card.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("shrink"),
                    layout: &card.shrink_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&level(into - 1)),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&card.sampler),
                        },
                    ],
                }),
            })
            .collect();
        Self { steps }
    }

    /// Draws every smaller copy from the picture now in the texture.
    pub(crate) fn draw(
        &self,
        card: &Card,
        encoder: &mut wgpu::CommandEncoder,
        hdr: Option<HdrSignal>,
    ) {
        let pipeline = if hdr.is_some() {
            &card.shrink_hdr
        } else {
            &card.shrink_normal
        };
        for step in &self.steps {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shrink"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &step.into,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &step.from, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}
