# Validation

Run from the repository root with the default features.

```sh
cargo fmt --all -- --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --release
```

With the [optional codecs](usage.md#formats) installed, run `cargo test --locked --all-features`.

## Wayland and Vulkan

Run the GPU test in a Wayland session to check zoom, transparency and texture eviction.

```sh
cargo test --locked preview_pixels_and_tile_eviction -- --ignored
```

For an end-to-end check, use a disposable image and a separate output path.

1. Open the image with `Ctrl+O`. Zoom, pan and toggle the toolbar.
2. Crop, resize and add text. Undo and redo the annotation.
3. Save a copy, reopen it and compare it with the preview. Verify the original is unchanged.
4. With `wl-clipboard` installed, copy the image and paste it into another application.
5. Open a small animated GIF. Check playback with `Space` and verify that editing is disabled.
