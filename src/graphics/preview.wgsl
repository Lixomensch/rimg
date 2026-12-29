struct Preview {
    rect: vec4f,
    source_axes: vec4f,
    source_offset: vec4f,
    sample_bounds: vec4f,
    surface: vec4f,
    tone: vec4f,
    sampling: vec4f,
};

@group(0) @binding(0) var<uniform> preview: Preview;
@group(0) @binding(1) var image: texture_2d<f32>;
@group(0) @binding(2) var image_sampler: sampler;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let corners = array(vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
                        vec2f(1.0, 0.0), vec2f(1.0, 1.0), vec2f(0.0, 1.0));
    let uv = corners[index];
    let screen = preview.rect.xy + uv * preview.rect.zw;
    let clip = screen / preview.surface.xy * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0);
    return Vertex(vec4f(clip, 0.0, 1.0), uv);
}

fn linear_from_srgb(rgb: vec3f) -> vec3f {
    return select(rgb / 12.92, pow((rgb + vec3f(0.055)) / 1.055, vec3f(2.4)), rgb > vec3f(0.04045));
}

fn associated(at: vec2i, last: vec2i) -> vec4f {
    let pixel = textureLoad(image, clamp(at, vec2i(0), last), 0);
    return vec4f(pixel.rgb * pixel.a, pixel.a);
}

fn sample_photo(uv: vec2f) -> vec4f {
    if preview.sampling.w == 0.0 {
        return textureSampleLevel(image, image_sampler, uv, 0.0);
    }
    let size = textureDimensions(image);
    let last = vec2i(size) - vec2i(1);
    let position = uv * vec2f(size) - vec2f(0.5);
    let start = vec2i(floor(position));
    let t = fract(position);
    let upper = mix(associated(start, last), associated(start + vec2i(1,0), last), t.x);
    let lower = mix(associated(start + vec2i(0,1), last), associated(start + vec2i(1), last), t.x);
    let pixel = mix(upper, lower, t.y);
    return vec4f(pixel.rgb / max(pixel.a, 1e-8), pixel.a);
}

@fragment
fn fragment(input: Vertex) -> @location(0) vec4f {
    var point = input.uv;
    if preview.sampling.z != 0.0 {
        // Magnify the committed output pixels, including their resize filter.
        let size = preview.sampling.xy;
        point = (floor(point * size) + vec2f(0.5)) / size;
    }
    let uv = preview.source_offset.xy + point.x * preview.source_axes.xy
                                     + point.y * preview.source_axes.zw;
    let color = sample_photo(clamp(uv, preview.sample_bounds.xy, preview.sample_bounds.zw));
    let tile = floor(input.position.xy / (10.0 * preview.surface.z));
    let shade = mix(0.25, 0.34, fract((tile.x + tile.y) * 0.5) * 2.0);
    var photo = color.rgb;
    if preview.tone.z != 0.0 {
        let adjusted = clamp((photo - vec3f(0.5)) * preview.tone.x + vec3f(preview.tone.y),
                             vec3f(0.0), vec3f(1.0));
        photo = floor(adjusted * 255.0 + vec3f(0.5)) / 255.0;
    }
    let rgb = mix(vec3f(shade), photo, color.a);
    return vec4f(select(rgb, linear_from_srgb(rgb), preview.surface.w != 0.0), 1.0);
}
