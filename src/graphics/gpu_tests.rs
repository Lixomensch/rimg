use super::*;
use egui::{pos2, vec2};
use winit::{event_loop::EventLoop, platform::wayland::EventLoopBuilderExtWayland};

// Read back a 16-pixel strip from the same render pass used by the canvas.
fn render_row(gpu: &Gpu, preview: &Preview, pixels: &Pixels) -> Vec<u8> {
    let size = Extent3d {
        width: 16,
        height: 1,
        depth_or_array_layers: 1,
    };
    let texture = gpu.device.create_texture(&TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: gpu.config.format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations::default(),
        })],
        ..Default::default()
    });
    let screen = ScreenDescriptor {
        size_in_pixels: [16, 1],
        pixels_per_point: 1.0,
    };
    assert!(gpu.draw_photo(
        &mut pass,
        preview,
        pixels.size,
        pixels.known_opaque,
        &screen
    ));
    drop(pass);
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: None,
        size: 64,
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: Default::default(),
        },
        size,
    );
    gpu.queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(MapMode::Read, move |result| tx.send(result).unwrap());
    gpu.device.poll(PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let mut row = buffer.slice(..).get_mapped_range().to_vec();
    if matches!(
        gpu.config.format,
        TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
    ) {
        for pixel in row.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    row
}

#[test]
#[ignore = "requires a Wayland session and a Vulkan adapter"]
#[allow(deprecated)] // The test only needs a surface, without running the event loop.
fn preview_pixels_and_tile_eviction() {
    let events = EventLoop::builder().with_any_thread(true).build().unwrap();
    let window = events.create_window(Window::default_attributes()).unwrap();
    let mut gpu = futures_lite::future::block_on(Gpu::new(Arc::new(window), |_| {})).unwrap();
    let clip = Rect::from_min_size(pos2(0., 0.), vec2(16., 1.));
    let small = Size::checked(1, 1).unwrap();
    let mut preview = Preview {
        rect: Rect::from_min_size(pos2(0., 0.), vec2(16., 16.)),
        clip,
        geometry: Geometry {
            dx: [2., 0.],
            ..Geometry::new(small)
        },
        adjustments: Default::default(),
    };
    let pair = Size::checked(2, 1).unwrap();
    let mut pixels = Pixels::new(pair, vec![0, 0, 0, 255, 255, 255, 255, 255]).unwrap();
    pixels.known_opaque = true;
    gpu.upload_preview(&pixels);
    let expected = pixels.render(preview.geometry).rgba[0];
    assert!(
        render_row(&gpu, &preview, &pixels)
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0].abs_diff(expected) <= 1)
    );
    let transparent = Pixels::new(pair, vec![255, 0, 0, 255, 0, 0, 255, 0]).unwrap();
    gpu.upload_preview(&transparent);
    assert!(
        render_row(&gpu, &preview, &transparent)
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] > 150 && p[1] == p[2])
    );

    let size = Size::checked(12 * detail::TILE_EDGE, 510).unwrap();
    let mut source = Pixels::new(size, [255, 0, 0, 255].repeat(size.bytes() / 4)).unwrap();
    gpu.upload_preview(&Pixels::new(small, vec![0; 4]).unwrap());
    gpu.transfers = Some(Default::default());
    preview.geometry = Geometry::new(size);
    let pan = |gpu: &mut Gpu, preview: &mut Preview, pixels: &Pixels, column: u32| {
        preview.rect = Rect::from_min_size(
            pos2(-((column * detail::TILE_EDGE + 8) as f32), 0.),
            vec2(size.width as f32, size.height as f32),
        );
        assert!(!gpu.refine_preview(preview, pixels, 1.));
        let bytes: usize = gpu
            .reserve
            .iter()
            .map(|t| t.key.padded(size).1.bytes())
            .sum();
        assert!(bytes <= 8 * 1024 * 1024);
    };
    for column in 0..11 {
        pan(&mut gpu, &mut preview, &source, column);
    }
    assert_eq!(gpu.reserve.len(), 8);
    pan(&mut gpu, &mut preview, &source, 9);
    assert_eq!(gpu.transfers.as_ref().unwrap().hits, 1);
    assert_eq!(&render_row(&gpu, &preview, &source)[..4], &[255, 0, 0, 255]);
    for pixel in source.rgba.as_chunks_mut::<4>().0 {
        pixel.copy_from_slice(&[0, 255, 0, 255]);
    }
    gpu.upload_preview(&Pixels::new(small, vec![0; 4]).unwrap());
    assert!(gpu.reserve.is_empty());
    pan(&mut gpu, &mut preview, &source, 10);
    assert_eq!(&render_row(&gpu, &preview, &source)[..4], &[0, 255, 0, 255]);
}
