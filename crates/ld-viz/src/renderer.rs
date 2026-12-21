//! Small custom forward renderer on wgpu.
//!
//! Pass 1 renders the scene into an offscreen target at the quality's render
//! scale (optionally MSAA, resolved), opaque geometry first, then additive
//! beams/pools with depth test but no depth write. Pass 2 upscales it to the
//! swapchain and draws the LIVE/BLIND border.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use bytemuck::Zeroable;
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::args::QualitySettings;
use crate::math;
use crate::scene::{Mesh, Vertex};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlitParams {
    border_color: [f32; 4],
    size: [f32; 4],
}

/// Per-frame values handed to `render`.
pub struct FrameInputs<'a> {
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub border_color: [f32; 3],
    /// Global multiplier on lit geometry (1 normally).
    pub dim: f32,
    pub static_mesh_changed: Option<&'a Mesh>,
    pub opaque: &'a Mesh,
    pub additive: &'a Mesh,
}

/// Outcome of a render attempt that the app must react to.
#[derive(Debug, PartialEq, Eq)]
pub enum RenderStatus {
    Ok,
    /// Nothing presented this time (timeout / occluded / zero size); retry later.
    Skipped,
    /// The device is gone; the whole GPU state must be rebuilt.
    DeviceLost,
}

#[derive(Debug)]
pub struct GpuError(pub String);

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

struct Targets {
    /// Resolved scene colour (sampled by the blit).
    color_view: wgpu::TextureView,
    /// MSAA colour, if MSAA is on.
    msaa_view: Option<wgpu::TextureView>,
    depth_view: wgpu::TextureView,
    blit_bind: wgpu::BindGroup,
}

/// Growable vertex buffer.
struct DynBuffer {
    buf: wgpu::Buffer,
    capacity: u64,
    count: u32,
    label: &'static str,
}

impl DynBuffer {
    fn new(device: &wgpu::Device, label: &'static str) -> Self {
        let capacity = 64 * 1024;
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: capacity,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buf,
            capacity,
            count: 0,
            label,
        }
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, verts: &[Vertex]) {
        let bytes: &[u8] = bytemuck::cast_slice(verts);
        let needed = bytes.len() as u64;
        if needed > self.capacity {
            self.capacity = needed.next_power_of_two();
            self.buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: self.capacity,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buf, 0, bytes);
        }
        self.count = verts.len() as u32;
    }
}

pub struct Renderer {
    window: Arc<Window>,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    quality: QualitySettings,
    samples: u32,
    opaque_pipeline: wgpu::RenderPipeline,
    additive_pipeline: wgpu::RenderPipeline,
    blit_pipeline: wgpu::RenderPipeline,
    blit_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    globals_buf: wgpu::Buffer,
    globals_bind: wgpu::BindGroup,
    blit_buf: wgpu::Buffer,
    static_buf: DynBuffer,
    opaque_buf: DynBuffer,
    additive_buf: DynBuffer,
    targets: Option<Targets>,
    lost: Arc<AtomicBool>,
}

impl Renderer {
    pub fn new(window: Arc<Window>, quality: QualitySettings) -> Result<Self, GpuError> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| GpuError(format!("cannot create surface: {e}")))?;
        let power_preference = if quality.low_power {
            wgpu::PowerPreference::LowPower
        } else if quality.msaa > 1 {
            wgpu::PowerPreference::HighPerformance
        } else {
            wgpu::PowerPreference::None
        };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| GpuError(format!("no suitable GPU adapter: {e}")))?;
        let info = adapter.get_info();
        log::info!(
            "GPU adapter: {} ({:?}, {:?})",
            info.name,
            info.device_type,
            info.backend
        );

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("ld-viz"),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| GpuError(format!("cannot open GPU device: {e}")))?;

        let lost = Arc::new(AtomicBool::new(false));
        {
            let lost = lost.clone();
            device.set_device_lost_callback(move |reason, msg| {
                log::error!("GPU device lost ({reason:?}): {msg}");
                lost.store(true, Ordering::SeqCst);
            });
        }
        device.on_uncaptured_error(Arc::new(|e: wgpu::Error| {
            log::error!("wgpu error: {e}");
        }));

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| GpuError("surface not supported by adapter".into()))?;
        let caps = surface.get_capabilities(&adapter);
        if let Some(f) = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.remove_srgb_suffix() != *f)
        {
            config.format = f;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.desired_maximum_frame_latency = 2;
        surface.configure(&device, &config);

        let format = config.format;
        let samples = if quality.msaa > 1
            && adapter
                .get_texture_format_features(format)
                .flags
                .sample_count_supported(quality.msaa)
            && adapter
                .get_texture_format_features(DEPTH_FORMAT)
                .flags
                .sample_count_supported(quality.msaa)
        {
            quality.msaa
        } else {
            1
        };

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ld-viz shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        // Scene pipelines.
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::bytes_of(&Globals::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let globals_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals_buf.as_entire_binding(),
            }],
        });
        let scene_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32x4],
        };
        let make_scene_pipeline =
            |label: &str, fs: &str, blend: Option<wgpu::BlendState>, depth_write: bool| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&scene_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[Some(vertex_layout.clone())],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: wgpu::PrimitiveTopology::TriangleList,
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(depth_write),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: wgpu::MultisampleState {
                        count: samples,
                        ..Default::default()
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some(fs),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let opaque_pipeline = make_scene_pipeline("opaque", "fs_opaque", None, true);
        let additive = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let additive_pipeline = make_scene_pipeline(
            "additive",
            "fs_additive",
            Some(wgpu::BlendState {
                color: additive,
                alpha: additive,
            }),
            false,
        );

        // Blit pipeline.
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blit"),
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
                    binding: 2,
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
        let blit_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blit"),
            bind_group_layouts: &[Some(&blit_layout)],
            immediate_size: 0,
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("blit"),
            layout: Some(&blit_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_blit"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_blit"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("blit"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let blit_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("blit params"),
            contents: bytemuck::bytes_of(&BlitParams::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let static_buf = DynBuffer::new(&device, "static verts");
        let opaque_buf = DynBuffer::new(&device, "opaque verts");
        let additive_buf = DynBuffer::new(&device, "additive verts");

        let mut r = Self {
            window,
            instance,
            adapter,
            surface,
            device,
            queue,
            config,
            quality,
            samples,
            opaque_pipeline,
            additive_pipeline,
            blit_pipeline,
            blit_layout,
            sampler,
            globals_buf,
            globals_bind,
            blit_buf,
            static_buf,
            opaque_buf,
            additive_buf,
            targets: None,
            lost,
        };
        r.rebuild_targets();
        Ok(r)
    }

    pub fn msaa_samples(&self) -> u32 {
        self.samples
    }

    pub fn is_device_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    pub fn aspect(&self) -> f32 {
        self.config.width as f32 / self.config.height.max(1) as f32
    }

    /// Reconfigure for a new window size. Zero size = minimized: skip.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.rebuild_targets();
    }

    /// Recreate the surface after `Lost` (device still valid).
    fn recreate_surface(&mut self) -> Result<(), GpuError> {
        let surface = self
            .instance
            .create_surface(self.window.clone())
            .map_err(|e| GpuError(format!("cannot recreate surface: {e}")))?;
        let caps = surface.get_capabilities(&self.adapter);
        if !caps.formats.contains(&self.config.format) {
            return Err(GpuError("surface format changed; rebuild needed".into()));
        }
        surface.configure(&self.device, &self.config);
        self.surface = surface;
        Ok(())
    }

    fn rebuild_targets(&mut self) {
        let (w, h) = math::scaled_size(
            self.config.width,
            self.config.height,
            self.quality.render_scale,
        );
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let tex = |label, format, samples, usage| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let color = tex(
            "scene color",
            self.config.format,
            1,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let msaa = (self.samples > 1).then(|| {
            tex(
                "scene msaa",
                self.config.format,
                self.samples,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            )
        });
        let depth = tex(
            "scene depth",
            DEPTH_FORMAT,
            self.samples,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let color_view = color.create_view(&Default::default());
        let blit_bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.blit_buf.as_entire_binding(),
                },
            ],
        });
        self.targets = Some(Targets {
            color_view,
            msaa_view: msaa.map(|t| t.create_view(&Default::default())),
            depth_view: depth.create_view(&Default::default()),
            blit_bind,
        });
    }

    pub fn render(&mut self, f: &FrameInputs<'_>) -> Result<RenderStatus, GpuError> {
        if self.is_device_lost() {
            return Ok(RenderStatus::DeviceLost);
        }
        if self.config.width == 0 || self.config.height == 0 {
            return Ok(RenderStatus::Skipped);
        }

        let (frame, suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) => (t, false),
            // Present this one, reconfigure for the next.
            wgpu::CurrentSurfaceTexture::Suboptimal(t) => (t, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(RenderStatus::Skipped)
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(RenderStatus::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                log::warn!("surface lost; recreating");
                self.recreate_surface()?;
                return Ok(RenderStatus::Skipped);
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                if self.is_device_lost() {
                    return Ok(RenderStatus::DeviceLost);
                }
                log::warn!("surface validation error; reconfiguring");
                self.surface.configure(&self.device, &self.config);
                return Ok(RenderStatus::Skipped);
            }
        };

        // Uploads.
        if let Some(m) = f.static_mesh_changed {
            self.static_buf.upload(&self.device, &self.queue, &m.verts);
        }
        self.opaque_buf
            .upload(&self.device, &self.queue, &f.opaque.verts);
        self.additive_buf
            .upload(&self.device, &self.queue, &f.additive.verts);
        let globals = Globals {
            view_proj: f.view_proj.to_cols_array_2d(),
            cam_pos: f.eye.extend(1.0).to_array(),
            params: [
                self.quality.soft_edges as u32 as f32,
                self.quality.gobos as u32 as f32,
                f.dim,
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.globals_buf, 0, bytemuck::bytes_of(&globals));
        let border_px = (self.config.height as f32 * 0.006).clamp(3.0, 8.0);
        let blit = BlitParams {
            border_color: [f.border_color[0], f.border_color[1], f.border_color[2], 1.0],
            size: [
                self.config.width as f32,
                self.config.height as f32,
                border_px,
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.blit_buf, 0, bytemuck::bytes_of(&blit));

        let Some(t) = self.targets.as_ref() else {
            return Ok(RenderStatus::Skipped);
        };
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        {
            let (view, resolve) = match &t.msaa_view {
                Some(m) => (m, Some(&t.color_view)),
                None => (&t.color_view, None),
            };
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.01,
                            g: 0.01,
                            b: 0.012,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &self.globals_bind, &[]);
            pass.set_pipeline(&self.opaque_pipeline);
            for b in [&self.static_buf, &self.opaque_buf] {
                if b.count > 0 {
                    pass.set_vertex_buffer(0, b.buf.slice(..));
                    pass.draw(0..b.count, 0..1);
                }
            }
            if self.additive_buf.count > 0 {
                pass.set_pipeline(&self.additive_pipeline);
                pass.set_vertex_buffer(0, self.additive_buf.buf.slice(..));
                pass.draw(0..self.additive_buf.count, 0..1);
            }
        }
        {
            let surface_view = frame.texture.create_view(&Default::default());
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.blit_pipeline);
            pass.set_bind_group(0, &t.blit_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);
        self.window.pre_present_notify();
        self.queue.present(frame);
        if suboptimal {
            self.surface.configure(&self.device, &self.config);
        }
        Ok(RenderStatus::Ok)
    }
}
