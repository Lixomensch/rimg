# Using Rimg

## Installation

Rimg requires Linux, Wayland and a Vulkan driver. Install `xdg-desktop-portal` with a FileChooser backend for file dialogs and `wl-clipboard` for copying images.

### Arch Linux

Run the [local package recipe](../packaging/arch/PKGBUILD) from the repository checkout.

```sh
cd packaging/arch
makepkg --cleanbuild --syncdeps --install
```

For optional formats, set `RIMG_PKG_HEIF=1`, `RIMG_PKG_JXL=1` or both before `makepkg`.

### Local installation

Use Rust 1.92 or later. From the repository root, build and install the executable in a directory on your `PATH`.

```sh
cargo build --release --locked
install -Dm755 target/release/rimg "$HOME/.local/bin/rimg"
```

To add Rimg to the application menu and **Open With**, install the desktop entry and icon for the same build.

```sh
data="${XDG_DATA_HOME:-$HOME/.local/share}"
id=io.github.rimg.Rimg
desktop="$data/applications/$id.desktop"
install -Dm644 "assets/desktop/$id.desktop" "$desktop"
sed -i "s|^MimeType=.*|MimeType=$(target/release/rimg --mime-types)|" "$desktop"
install -Dm644 "assets/desktop/$id.svg" "$data/icons/hicolor/scalable/apps/$id.svg"
```

## Formats

| Input | What opens | Default export |
| --- | --- | --- |
| PNG, JPEG, WebP | Still image | Source format |
| BMP, TGA | Still image | PNG |
| ICO | One icon, selected by color depth then area | PNG |
| TIFF | First page | PNG |
| SVG | Rasterized image at the declared size | PNG |
| GIF | View-only playback | None |
| JPEG XL (`jxl`) | Static SDR image | PNG |
| AVIF, HEIF/HEIC (`heif`) | Primary still image | PNG |

Add `--features jxl`, `--features heif` or `--features heif,jxl` to the Cargo build command. The `heif` feature requires libheif 1.21 or later and the relevant AV1 or HEVC codecs. AVIF export requires an AV1 encoder such as AOM. Run `rimg --mime-types` to list supported input types.

Rimg works in SDR sRGB. Use `:info` to inspect dimensions, transparency and color conversion. SVGZ and external SVG resources are unsupported. GIFs display only the first frame when a decoded frame exceeds 4 MiB or the preview requires downscaling.

## Editing

Open a file with `rimg "photo.jpg"`, drop it on the window or press `Ctrl+O`. Scroll to zoom and drag to pan. While editing, use the middle mouse button to pan. Right-click for the tool menu.

| Default shortcut | Action |
| --- | --- |
| `Ctrl+/` | Toggle the toolbar |
| `0` / `1` | Fit to window / actual size |
| `Space` | Play or pause a GIF |
| `v` / `Shift+C` | Crop / resize |
| `r` / `Shift+R` | Rotate clockwise / counterclockwise |
| `Shift+H` / `Shift+V` | Flip horizontally / vertically |
| `p` / `t` | Draw / add text |
| `Shift+Enter` | Insert a line break in text |
| `Enter` / `Esc` | Apply / cancel |
| `u` / `Ctrl+R` | Undo / redo |
| `y` | Copy as PNG |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / save as |

**Crop.** Drag to select an area. Drag inside to move it or drag a corner to resize it. Use the arrows or `h`, `j`, `k`, `l` to move. Hold `Alt` with the arrows to resize and `Shift` for larger steps.

**Resize.** Enter dimensions in pixels. Choose **Original** to preserve proportions or **Free** to set each dimension independently. Both crop and resize offer 1:1, 4:3 and 16:9 presets.

**Adjust.** Open **More → Adjust** to preview brightness and contrast. Apply both as one undo step.

**Annotate.** Drag with the pen to draw. For text, click the image, type in the toolbar and drag the box to position it. Set size and color in the toolbar.

**Keyboard navigation.** Press `Tab` to focus the visible toolbar. Use `h`/`l` in the toolbar and save dialog, and `j`/`k` in **More**. The arrow keys also work.

## Commands

Press `:` and type a command. Use `Tab` to complete, `↑`/`↓` or `Ctrl+P`/`Ctrl+N` to select a suggestion and `Enter` to run it. Type a space after a command such as `:crop` to see suggested arguments.

| Command | Action |
| --- | --- |
| `:help` | List commands |
| `:e [path]` | Open a file or show the file chooser |
| `:info` | Show image details |
| `:crop 16:9` / `:crop free` | Set a fixed or free crop ratio |
| `:resize 50%` | Scale by percentage. Also accepts `1920x`, `x1080` and `1920x1080` |
| `:resize 4:3` | Set the ratio in the resize controls |
| `:adjust` | Open brightness and contrast controls |
| `:brightness [value]` / `:contrast [value]` | Focus the slider or set a value from −100 to 100 |
| `:name [name]` / `:format [format]` | Show or set the output name or format |
| `:quality [value]` | Set quality from 1 to 100. JPEG defaults to 92 and AVIF to 80 |
| `:w [path]` / `:wq [path]` | Save a copy / save and quit |
| `:sav` / `:savq` | Choose a destination / choose a destination, save and quit |
| `:q` / `:q!` / `:x` | Quit with an unsaved changes prompt / discard and quit / save if modified and quit |

## Saving

Apply or cancel active edits before saving, copying, opening another file or quitting. Normal quit waits for a pending copy.

`Ctrl+S` saves `<name>-edited.<ext>` beside the source. The original is protected. Saving again can replace an unchanged copy from the current session. If another program modified it, use `Ctrl+Shift+S` to confirm the destination.

Name, format and quality settings stay in memory for the current image. Use `:format webp` for subsequent saves or `:w "my photo.webp"` for a single export. Relative paths start in the working directory. Export formats are PNG, JPEG, WebP and optionally AVIF. JPEG replaces transparency with white.

## Configuration

Rimg creates missing files in `$XDG_CONFIG_HOME/rimg/`, which defaults to `~/.config/rimg/`.

- [config.toml](../assets/defaults/config.toml) defines aliases in `[commands]` and shortcuts in `[keybinds]`. Multiple shortcuts can use the same action or alias.
- [color.toml](../assets/defaults/color.toml) defines the interface palette using `#RRGGBB` values.

To add another save shortcut, put `"Alt+S" = "w"` under `[keybinds]`. Restart Rimg to load changes. If a file fails to load, correct the reported error and select **Reload**.
