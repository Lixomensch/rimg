# Rimg

Rimg is a single-image viewer and editor for Linux on Wayland. Crop, resize, rotate, flip, adjust brightness and contrast, or add drawings and text. Rimg previews edits with Vulkan and saves a separate copy.

## Build and run

Use Rust 1.92 or later with Cargo. Running Rimg requires a Wayland session and a Vulkan driver.

```sh
cargo build --release --locked
./target/release/rimg
```

Pass a local image path to open it directly. File dialogs require `xdg-desktop-portal` with a FileChooser backend. Clipboard support requires the optional `wl-clipboard` package.

## Controls

| Shortcut | Action |
| --- | --- |
| `Ctrl+O` | Open an image |
| `Ctrl+/` | Show or hide the toolbar |
| `:` | Enter a command. Use `:help` to list commands |
| `Ctrl+S` | Save an edited copy beside the original |
| `Ctrl+Shift+S` | Choose a destination |

## Formats

- **Open and edit** PNG, JPEG, WebP, BMP, ICO, TIFF, TGA and SVG.
- **View only** GIF, including animation.
- **Export** PNG, JPEG and WebP.

Optional builds support JPEG XL, AVIF and HEIF/HEIC input and AVIF export.

[Installation](docs/usage.md#installation) · [Formats and build options](docs/usage.md#formats) · [Editing](docs/usage.md#editing) · [Commands](docs/usage.md#commands) · [Configuration](docs/usage.md#configuration)
