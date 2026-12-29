# Architecture

| Module | Responsibility |
| --- | --- |
| `src/main.rs` | Command-line arguments and startup |
| `src/app/` | Window events, input, actions and background jobs |
| `src/commands.rs`, `src/settings/` | Command parsing, shortcuts and theme |
| `src/document.rs`, `src/annotation.rs` | Geometry, adjustments, annotations and undo history |
| `src/ui/` | Canvas, toolbar, menus and command line |
| `src/graphics/` | Vulkan preview, texture cache and WGSL shader |
| `src/files/` | Codecs, color conversion, desktop portal and clipboard |

## Image processing

1. A background job decodes the source and prepares an SDR sRGB preview. GIF playback uses a separate read-only decoder.
2. The GPU renders the preview. Applying an edit creates a document revision. Zoom and pan affect only the view.
3. Save and Copy render a snapshot of the committed revision on the CPU. Geometry and tone adjustments precede annotations.
4. Save writes a temporary file in the destination directory and checks the destination before publishing. Copy sends PNG data to `wl-copy`.
