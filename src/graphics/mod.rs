mod detail;

use std::{collections::VecDeque, sync::Arc, time::Instant};

use detail::{TILES_PER_FRAME, TileKey, VisibleTiles};
use egui::{FullOutput, Rect};
use egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use wgpu::*;
use winit::{dpi::PhysicalSize, window::Window};

use crate::document::{Adjustments, Geometry, Pixels, Size};
use crate::profile::Stage;

pub struct Preview {
    pub rect: Rect,
    pub clip: Rect,
    pub geometry: Geometry,
    pub adjustments: Adjustments,
}

#[derive(Default)]
pub struct DrawResult {
    pub retry: bool,
    pub photo_presented: bool,
    pub refining: bool,
    pub timing: Option<crate::profile::GpuFrameTiming>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    rect: [f32; 4],
    source_axes: [f32; 4],
    source_offset: [f32; 4],
    sample_bounds: [f32; 4],
    surface: [f32; 4],
    tone: [f32; 4],
    sampling: [f32; 4],
}

struct ImageTexture {
    texture: Texture,
    uniform: Buffer,
    group: BindGroup,
}

struct DetailTile {
    key: TileKey,
    origin: [u32; 2],
    image: ImageTexture,
}

pub struct Gpu {
    instance: Instance,
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    device: Device,
    queue: Queue,
    pipeline: RenderPipeline,
    sampler: Sampler,
    texture: Option<ImageTexture>,
    detail_tiles: Vec<DetailTile>,
    visible: VisibleTiles,
    reserve: VecDeque<DetailTile>,
    transfers: Option<crate::profile::Transfers>,
    gui: Renderer,
}

impl Gpu {
    pub async fn new(window: Arc<Window>, adapter_ready: impl FnOnce(u32)) -> Result<Self, String> {
        let timer = Stage::start("gpu_instance");
        let mut descriptor = InstanceDescriptor::new_without_display_handle();
        descriptor.backends = Backends::VULKAN;
        let instance = Instance::new(descriptor);
        let surface = instance.create_surface(window.clone()).map_err(message)?;
        drop(timer);
        let timer = Stage::start("gpu_adapter");
        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(message)?;
        let limits = Limits {
            max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d,
            ..Limits::default()
        };
        adapter_ready(limits.max_texture_dimension_2d);
        eprintln!("rimg: Vulkan adapter: {}", adapter.get_info().name);
        drop(timer);
        let timer = Stage::start("gpu_device");
        let (device, queue) = adapter
            .request_device(&DeviceDescriptor {
                required_limits: limits,
                ..Default::default()
            })
            .await
            .map_err(message)?;
        drop(timer);
        let timer = Stage::start("gpu_surface");
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("This Vulkan device cannot present to the Wayland window")?;
        if let Some(format) =
            surface
                .get_capabilities(&adapter)
                .formats
                .into_iter()
                .find(|format| {
                    matches!(
                        format,
                        TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm
                    )
                })
        {
            config.format = format;
        }
        surface.configure(&device, &config);

        drop(timer);
        let timer = Stage::start("gpu_pipeline");
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("photo preview"),
            source: ShaderSource::Wgsl(include_str!("preview.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("photo preview"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let gui = Renderer::new(&device, config.format, RendererOptions::default());
        drop(timer);
        Ok(Self {
            instance,
            surface,
            config,
            device,
            queue,
            pipeline,
            sampler,
            texture: None,
            detail_tiles: Vec::new(),
            visible: VisibleTiles::default(),
            reserve: VecDeque::new(),
            transfers: crate::profile::enabled().then(crate::profile::Transfers::default),
            gui,
        })
    }

    pub fn max_texture_dimension(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    fn clear_detail(&mut self) {
        self.detail_tiles.clear();
        self.reserve.clear();
        self.visible = VisibleTiles::default();
    }

    pub fn upload_preview(&mut self, pixels: &Pixels) {
        self.clear_detail();
        if let Some(stats) = &mut self.transfers {
            *stats = crate::profile::Transfers::default();
            stats.base_bytes = pixels.size.bytes();
        }
        let image = self.allocate_image(pixels.size);
        self.upload_region(&image, pixels, [0, 0], pixels.size);
        self.texture = Some(image);
    }

    pub fn upload_playback_frame(&mut self, pixels: &Pixels) {
        self.clear_detail();
        if let Some(image) = &self.texture
            && image.texture.width() == pixels.size.width
            && image.texture.height() == pixels.size.height
        {
            let timer = self.transfers.as_ref().map(|_| Instant::now());
            self.upload_region(image, pixels, [0, 0], pixels.size);
            if let (Some(stats), Some(timer)) = (&mut self.transfers, timer) {
                stats.gif_frames += 1;
                stats.gif_upload += timer.elapsed();
            }
        } else {
            self.upload_preview(pixels);
        }
    }

    fn allocate_image(&self, size: Size) -> ImageTexture {
        let size = Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("source photo"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let uniform = self.device.create_buffer(&BufferDescriptor {
            label: Some("photo coordinates"),
            size: size_of::<Uniforms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        let group = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("source photo"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        ImageTexture {
            texture,
            uniform,
            group,
        }
    }

    fn upload_region(&self, image: &ImageTexture, pixels: &Pixels, origin: [u32; 2], size: Size) {
        let stride = pixels.size.width as usize * 4;
        let start = origin[1] as usize * stride + origin[0] as usize * 4;
        let end = start + (size.height as usize - 1) * stride + size.width as usize * 4;
        self.queue.write_texture(
            image.texture.as_image_copy(),
            &pixels.rgba[start..end],
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride as u32),
                rows_per_image: Some(size.height),
            },
            Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn refine_preview(&mut self, preview: &Preview, pixels: &Pixels, scale: f32) -> bool {
        let Some(image) = &self.texture else {
            return false;
        };
        let texture_size = image.texture.size();
        let zoom = preview.rect.width() * scale / preview.geometry.size.width as f32;
        if (texture_size.width == pixels.size.width && texture_size.height == pixels.size.height)
            || !needs_detail(preview.geometry, texture_size, pixels.size, zoom)
        {
            self.clear_detail();
            return false;
        }
        let changed = self.visible.update(preview, pixels.size, zoom);
        let visible = &self.visible.keys;
        if !changed && self.detail_tiles.len() == visible.len() {
            return false;
        }
        // Only visible tiles participate in drawing and refinement. Keep recently
        // hidden textures in departure order so a short reverse pan is free.
        for tile in self
            .detail_tiles
            .extract_if(.., |tile| !visible.contains(&tile.key))
        {
            self.reserve.push_back(tile);
        }
        let mut loaded = 0;
        for &key in visible {
            if self.detail_tiles.iter().any(|tile| tile.key == key) {
                continue;
            }
            if let Some(index) = self.reserve.iter().position(|tile| tile.key == key) {
                self.detail_tiles.push(self.reserve.remove(index).unwrap());
                if let Some(stats) = &mut self.transfers {
                    stats.hits += 1;
                }
                continue;
            }
            if loaded == TILES_PER_FRAME {
                continue;
            }
            let (origin, size) = key.padded(pixels.size);
            let image = self.allocate_image(size);
            self.upload_region(&image, pixels, origin, size);
            self.detail_tiles.push(DetailTile { key, origin, image });
            if let Some(stats) = &mut self.transfers {
                stats.allocations += 1;
                stats.upload_bytes += size.bytes();
            }
            loaded += 1;
        }
        const RESERVE_BYTES: usize = 8 * 1024 * 1024;
        let bytes = |tile: &DetailTile| tile.key.padded(pixels.size).1.bytes();
        let mut retained: usize = self.reserve.iter().map(bytes).sum();
        while retained > RESERVE_BYTES {
            retained -= bytes(&self.reserve.pop_front().unwrap());
        }
        let pending = self.detail_tiles.len() < visible.len();
        if let Some(stats) = &mut self.transfers {
            let live = retained + self.detail_tiles.iter().map(bytes).sum::<usize>();
            stats.peak_detail_bytes = stats.peak_detail_bytes.max(live);
        }
        pending
    }

    fn draw_photo(
        &self,
        pass: &mut RenderPass<'_>,
        preview: &Preview,
        source: Size,
        opaque: bool,
        screen: &ScreenDescriptor,
    ) -> bool {
        let Some(base) = &self.texture else {
            return false;
        };
        let clip = preview.clip.intersect(preview.rect);
        let Some(base_scissor) = scissor(clip, screen) else {
            return false;
        };

        let p = screen.pixels_per_point;
        let geo = preview.geometry;
        let bounds = geo.source_bounds(source);
        let tone = preview.adjustments.coefficients();
        let zoom = preview.rect.width() * p / geo.size.width as f32;
        let snap = zoom > 1.0 && geo.resampled();
        let uniforms = |[ox, oy]: [u32; 2], extent: Size| {
            let [ox, oy] = [f64::from(ox), f64::from(oy)];
            let [w, h] = [f64::from(geo.size.width), f64::from(geo.size.height)];
            let [sw, sh] = [f64::from(extent.width), f64::from(extent.height)];
            Uniforms {
                rect: [
                    preview.rect.min.x * p,
                    preview.rect.min.y * p,
                    preview.rect.width() * p,
                    preview.rect.height() * p,
                ],
                source_axes: [
                    (geo.dx[0] * w / sw) as f32,
                    (geo.dx[1] * w / sh) as f32,
                    (geo.dy[0] * h / sw) as f32,
                    (geo.dy[1] * h / sh) as f32,
                ],
                source_offset: [
                    ((geo.origin[0] - ox) / sw) as f32,
                    ((geo.origin[1] - oy) / sh) as f32,
                    0.0,
                    0.0,
                ],
                sample_bounds: [
                    ((bounds[0][0] - ox) / sw) as f32,
                    ((bounds[0][1] - oy) / sh) as f32,
                    ((bounds[1][0] - ox) / sw) as f32,
                    ((bounds[1][1] - oy) / sh) as f32,
                ],
                surface: [
                    screen.size_in_pixels[0] as f32,
                    screen.size_in_pixels[1] as f32,
                    p,
                    u8::from(self.config.format.is_srgb()) as f32,
                ],
                tone,
                sampling: [
                    w as f32,
                    h as f32,
                    u8::from(snap) as f32,
                    u8::from(!opaque) as f32,
                ],
            }
        };
        pass.set_pipeline(&self.pipeline);
        let mut paint = |image: &ImageTexture, [x, y, w, h]: [u32; 4], coordinates: Uniforms| {
            self.queue
                .write_buffer(&image.uniform, 0, bytemuck::bytes_of(&coordinates));
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(0, &image.group, &[]);
            pass.draw(0..6, 0..1);
        };
        paint(base, base_scissor, uniforms([0, 0], source));
        for tile in &self.detail_tiles {
            if let Some(rect) = scissor(
                tile.key.screen_rect(preview, source, snap).intersect(clip),
                screen,
            ) {
                let size = tile.image.texture.size();
                paint(
                    &tile.image,
                    rect,
                    uniforms(
                        tile.origin,
                        Size {
                            width: size.width,
                            height: size.height,
                        },
                    ),
                );
            }
        }
        pass.set_scissor_rect(0, 0, screen.size_in_pixels[0], screen.size_in_pixels[1]);
        true
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width > 0
            && size.height > 0
            && (self.config.width != size.width || self.config.height != size.height)
        {
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub fn draw(
        &mut self,
        window: &Arc<Window>,
        ctx: &egui::Context,
        output: FullOutput,
        photo: Option<(Preview, &Pixels)>,
        canvas: egui::Color32,
    ) -> Result<DrawResult, String> {
        for (id, delta) in &output.textures_delta.set {
            self.gui
                .update_texture(&self.device, &self.queue, *id, delta);
        }
        let draw_result = self.draw_frame(
            window,
            ctx,
            output.shapes,
            output.pixels_per_point,
            photo,
            canvas,
        );
        for id in &output.textures_delta.free {
            self.gui.free_texture(id);
        }
        draw_result
    }

    fn draw_frame(
        &mut self,
        window: &Arc<Window>,
        ctx: &egui::Context,
        shapes: Vec<egui::epaint::ClippedShape>,
        pixels_per_point: f32,
        photo: Option<(Preview, &Pixels)>,
        canvas: egui::Color32,
    ) -> Result<DrawResult, String> {
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(DrawResult::default());
        }
        self.resize(size);
        let acquire_start = crate::profile::enabled().then(Instant::now);
        let acquired = self.surface.get_current_texture();
        let acquire = acquire_start.map(|start| start.elapsed());
        let (frame, reconfigure) = match acquired {
            CurrentSurfaceTexture::Success(frame) => (frame, false),
            CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => {
                return Ok(DrawResult::default());
            }
            CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Ok(DrawResult {
                    retry: true,
                    ..Default::default()
                });
            }
            CurrentSurfaceTexture::Lost => {
                self.surface = self
                    .instance
                    .create_surface(window.clone())
                    .map_err(message)?;
                self.surface.configure(&self.device, &self.config);
                return Ok(DrawResult {
                    retry: true,
                    ..Default::default()
                });
            }
            CurrentSurfaceTexture::Validation => {
                return Err("Vulkan could not acquire a Wayland frame".into());
            }
        };
        let refining = photo.as_ref().is_some_and(|(preview, source)| {
            self.refine_preview(preview, source, pixels_per_point)
        });
        let target = frame.texture.create_view(&TextureViewDescriptor::default());
        let screen = ScreenDescriptor {
            size_in_pixels: [size.width, size.height],
            pixels_per_point,
        };
        let jobs = ctx.tessellate(shapes, pixels_per_point);
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor::default());
        let gui_commands =
            self.gui
                .update_buffers(&self.device, &self.queue, &mut encoder, &jobs, &screen);
        let [r, g, b, _] = if self.config.format.is_srgb() {
            egui::Rgba::from(canvas).to_array().map(f64::from)
        } else {
            canvas.to_array().map(|channel| f64::from(channel) / 255.0)
        };
        let mut pass = encoder
            .begin_render_pass(&RenderPassDescriptor {
                label: Some("Rimg"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target,
                    resolve_target: None,
                    depth_slice: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color { r, g, b, a: 1.0 }),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            })
            .forget_lifetime();
        let photo_presented = photo.is_some_and(|(preview, source)| {
            self.draw_photo(
                &mut pass,
                &preview,
                source.size,
                source.known_opaque,
                &screen,
            )
        });
        self.gui.render(&mut pass, &jobs, &screen);
        drop(pass);
        let work = gui_commands.into_iter().chain([encoder.finish()]);
        let submit_start = acquire.map(|_| Instant::now());
        self.queue.submit(work);
        let timing = acquire.zip(submit_start).map(|(acquire, started)| {
            let submitted_at = Instant::now();
            crate::profile::GpuFrameTiming {
                acquire,
                submit: submitted_at.duration_since(started),
                submitted_at,
            }
        });
        window.pre_present_notify();
        frame.present();
        if reconfigure {
            self.surface.configure(&self.device, &self.config);
        }
        Ok(DrawResult {
            retry: reconfigure,
            photo_presented,
            refining,
            timing,
        })
    }
}

// An internal tile edge belongs to the first pixel whose center lies at or after it.
fn scissor(rect: Rect, screen: &ScreenDescriptor) -> Option<[u32; 4]> {
    let edge = |point: f32, axis: usize| {
        (point * screen.pixels_per_point - 0.5)
            .ceil()
            .clamp(0.0, screen.size_in_pixels[axis] as f32) as u32
    };
    let [left, top] = [edge(rect.min.x, 0), edge(rect.min.y, 1)];
    let [right, bottom] = [edge(rect.max.x, 0), edge(rect.max.y, 1)];
    (left < right && top < bottom).then(|| [left, top, right - left, bottom - top])
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn needs_detail(geometry: Geometry, preview: Extent3d, original: Size, zoom: f32) -> bool {
    let screen_per_source = |axis: usize| {
        let source_per_document = geometry.dx[axis].abs().max(geometry.dy[axis].abs());
        f64::from(zoom) / source_per_document
    };
    screen_per_source(0) > f64::from(preview.width) / f64::from(original.width)
        || screen_per_source(1) > f64::from(preview.height) / f64::from(original.height)
}

#[cfg(test)]
mod gpu_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_depends_on_source_magnification_after_resize_and_rotation() {
        let original = Size {
            width: 8000,
            height: 6000,
        };
        let preview = Extent3d {
            width: 2048,
            height: 1536,
            depth_or_array_layers: 1,
        };
        assert!(!needs_detail(
            Geometry::new(original),
            preview,
            original,
            0.2
        ));
        assert!(needs_detail(
            Geometry::new(original),
            preview,
            original,
            1.0
        ));
        let rotated_resize = Geometry {
            size: Size {
                width: 3000,
                height: 4000,
            },
            origin: [0.0, 6000.0],
            dx: [0.0, -2.0],
            dy: [2.0, 0.0],
        };
        assert!(!needs_detail(rotated_resize, preview, original, 0.5));
        assert!(needs_detail(rotated_resize, preview, original, 0.6));
    }
}
