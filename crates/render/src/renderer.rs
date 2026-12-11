//! The graphics card as the renderer uses it: one device, found once.

use std::sync::Arc;

use recorder_media::HdrSignal;

use crate::{Canvas, Error};

/// The format of every frame drawn: what the window shows and what leaves
/// as BGRA bytes.
pub(crate) const FRAME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// The graphics card. Cheap to clone; every clone is the same card, and
/// they may be used from different threads at once.
#[derive(Clone)]
pub struct Renderer(pub(crate) Arc<Card>);

pub(crate) struct Card {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub layout: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
    /// One way of drawing for each kind of picture.
    pub normal: wgpu::RenderPipeline,
    pub pq: wgpu::RenderPipeline,
    pub hlg: wgpu::RenderPipeline,
    pub name: String,
    pub software: bool,
    /// The longest side a picture or a frame may have.
    pub longest_side: u32,

    // ---- Blur (#69) ----
    /// A picture drawn into its own next smaller copy: the picture's two
    /// bindings, and one way of drawing for each kind of picture.
    pub shrink_layout: wgpu::BindGroupLayout,
    pub shrink_normal: wgpu::RenderPipeline,
    pub shrink_hdr: wgpu::RenderPipeline,
    // Colours (#68).
    /// The place of a canvas's colours in the shader.
    pub colours_layout: wgpu::BindGroupLayout,

    // ---- Text (#65) ----
    /// A text laid over the frame: its own picture, and where and how it
    /// is laid.
    pub text_layout: wgpu::BindGroupLayout,
    pub text: wgpu::RenderPipeline,
}

impl Renderer {
    /// Finds the graphics card: the system's own choice, or, on a machine
    /// without one, the system's software stand-in (Windows has one built
    /// in). Fails where there is neither.
    pub fn new() -> Result<Self, Error> {
        block_on(Self::find())
    }

    async fn find() -> Result<Self, Error> {
        let mut how = wgpu::InstanceDescriptor::new_without_display_handle();
        // Direct3D 12's shaders are compiled by the compiler Windows has
        // built in. Left to choose, wgpu would load a `dxcompiler.dll` from
        // wherever the path has one.
        how.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
        let instance = wgpu::Instance::new(how);
        let mut adapter = None;
        for force_fallback_adapter in [false, true] {
            let options = wgpu::RequestAdapterOptions {
                force_fallback_adapter,
                ..Default::default()
            };
            match instance.request_adapter(&options).await {
                Ok(found) => {
                    adapter = Some(found);
                    break;
                }
                Err(e) => log::debug!("no graphics card (software {force_fallback_adapter}): {e}"),
            }
        }
        let adapter =
            adapter.ok_or_else(|| Error::new("could not draw", "no graphics card was found"))?;
        let info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("renderer"),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            })
            .await
            .map_err(|e| Error::new("could not use the graphics card", e))?;
        // Without this wgpu panics on an error nobody asked about. A frame
        // that could not be drawn is reported by the draw that made it.
        device.on_uncaptured_error(Arc::new(|error| {
            log::error!("the graphics card refused something: {error}");
        }));

        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("picture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // Zoom (#66): the area of the picture that is shown.
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    // Blur (#69): the fragment stage reads the boxes.
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        // Colours (#68).
        let colours_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("colours"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("picture"),
            bind_group_layouts: &[Some(&layout), Some(&colours_layout)],
            immediate_size: 0,
        });
        let pipeline = |entry_point: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry_point),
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
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets: &[Some(FRAME_FORMAT.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // Between pixels a picture is read as a blend of its neighbours,
        // and at its edge as the edge.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("picture"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            // Blur (#69): and between a picture's smaller copies as a
            // blend of the two nearest.
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        // Blur (#69): a picture drawn into its next smaller copy, as it
        // is, in the picture's own format.
        let shrink_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shrink"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shrink_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("shrink"),
                bind_group_layouts: &[Some(&shrink_layout)],
                immediate_size: 0,
            });
        let shrink = |format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shrink"),
                layout: Some(&shrink_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("whole"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("shrink"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // A text over the frame (#65): the picture's two bindings and a
        // third that says where it goes, blended over what is there.
        let text_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("text"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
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
        let text = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("text"),
                    bind_group_layouts: &[Some(&text_layout)],
                    immediate_size: 0,
                }),
            ),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("whole"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("text"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FRAME_FORMAT,
                    // The text's colours are already scaled by how solid
                    // they are.
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Ok(Self(Arc::new(Card {
            text_layout,
            text,
            shrink_normal: shrink(wgpu::TextureFormat::Bgra8Unorm),
            shrink_hdr: shrink(wgpu::TextureFormat::Rgb10a2Unorm),
            shrink_layout,
            normal: pipeline("normal"),
            pq: pipeline("pq"),
            hlg: pipeline("hlg"),
            layout,
            sampler,
            name: format!("{} ({})", info.name, info.backend),
            software: info.device_type == wgpu::DeviceType::Cpu,
            longest_side: device.limits().max_texture_dimension_2d,
            colours_layout,
            device,
            queue,
        })))
    }

    /// The graphics card's name and the system interface it is used
    /// through, for the readout and the activity.
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// Whether frames are drawn by the processor standing in for a
    /// graphics card.
    pub fn is_software(&self) -> bool {
        self.0.software
    }

    /// Something to draw frames with. Each user of the renderer has its
    /// own, since a canvas keeps what it needs between frames.
    pub fn canvas(&self) -> Canvas {
        Canvas::new(self.clone())
    }
}

impl Card {
    pub(crate) fn pipeline(&self, hdr: Option<HdrSignal>) -> &wgpu::RenderPipeline {
        match hdr {
            None => &self.normal,
            Some(HdrSignal::Pq) => &self.pq,
            Some(HdrSignal::Hlg) => &self.hlg,
        }
    }
}

/// Runs a future that never waits on anything but the graphics card's own
/// answer, which wgpu gives without being polled again off the web.
pub(crate) fn block_on<T>(future: impl Future<Output = T>) -> T {
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread::Thread;

    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::park(),
        }
    }
}
