# Oxelis

**English** | [简体中文](README.zh-CN.md)

A resident screen capture, text recognition and translation tool for Windows: a small capture core, with the plugin platform kept in a separate workspace.

**Principles:** top performance, a minimal resident footprint, and plugins for everything else. The capture core includes screen capture, the selection and editor, text layout reconstruction, system OCR, and the extension interface. The separate [`ecosystem/`](ecosystem/) workspace contains the plugin host and translation pipeline. Users install plugins separately. The repository and application ship without plugin packages. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party credits.

Run `Oxelis.exe` to start the tray app. Settings and capture use the same executable on demand. Enable **Start at sign-in** in General to start automatically after signing in to Windows. Keep the file in place while this option is enabled.

Capture with F1, Ctrl+Shift+A or mouse button X2 (Forward). In Settings → General you can change the shortcut, disable F1, or switch the mouse trigger to X1 (Back) or Off. Enabled triggers replace Help and the selected navigation action.

After selecting an area, click Rotate or press Ctrl+R to turn the capture and its annotations 90° clockwise and pin it. Click a pin, type an angle and press Enter (12.5 clockwise, -12.5 counterclockwise, 0 to reset), or use Ctrl+wheel for 1° steps. Angles are relative to the original capture. Empty corners are white. Press R to rotate clockwise or Shift+R to rotate counterclockwise in 90° steps. Ctrl+C copies the image and Ctrl+S saves it to Pictures/Oxelis.

## Components

### Capture core (`crates/`, built by the root workspace)

| Component | Purpose |
|---|---|
| `oxelis-daemon` | Resident process with a tray icon and instant screen capture. The global shortcut defaults to Ctrl+Shift+A. Starts the worker on demand. |
| `oxelis-worker` | On-demand process: selection overlay and editor, system OCR, pinned-picture host |
| `oxelis-settings` | Settings window with Resources, General (including the capture shortcut), Plugins and About. Supports UI Automation. |
| `oxelis-i18n` | Interface language: built-in English and Simplified Chinese; other languages come from language-pack plugins |
| `oxelis-ipc` | Configuration file and the frame format shared by the core processes |

### Plugin platform (`ecosystem/`, a separate workspace and product)

| Component | Purpose |
|---|---|
| `oxelis-plugins` | Plugin host, manager and `plugind`: manifests, permissions, QuickJS sandbox, signed catalog and installation |
| `oxelis-translate` | Translation pipeline: text blocks, engine interface, side-by-side layout |
| `oxelis-ml` | ONNX Runtime backend for `oxelis.ml` |
| `oxelis-ort` | The one ONNX Runtime environment shared by OCR and plugin models |
| `oxelis-ppocr` | Inference runner for the PP-OCR models published with PaddleOCR (the models come from the `paddleocr` plugin) |
| `oxelis-host` | MCP bridge: lets AI assistants read and translate on-screen text (requires the `mcp-server` plugin) |

[Plugin guide and examples](docs/plugins.en.md) · [简体中文](docs/plugins.md)

The plugin hub with the official plugins: [oxelis-meadow](https://github.com/noctide/Oxelis-meadow).

## Repository layout

| Path | Contents |
|---|---|
| `crates/` | Capture core: daemon, worker, settings, i18n, ipc |
| `ecosystem/` | Plugin platform: host, manager, plugind, translate, ML, PP-OCR, MCP bridge |
| `docs/design.md` | Design document (Chinese): architecture, process layers, OCR, the plugin system, editor specification, measurements |
| `docs/verification-checklist.md` | Checklist for verification on a real Windows machine (Chinese) |
| `tools/` | Core guard, repository guard, OCR model fetch, notices generation, test scripts |
| `prototype/` | Python prototypes for layout reconstruction and OCR engine comparison (development only) |
| `assets/brand/` | Application icon (SVG, ICO) |
| `THIRD_PARTY_NOTICES.md` | Every work, method and specification used, with authors and licenses |
| `CONTRIBUTING.md` | Contribution rules and the guard against leaking personal data (run `sh tools/install-hooks.sh` before the first commit) |

## Build and test

```bash
# capture core (daemon, worker, settings)
cargo test --workspace --release
cargo build --release

# plugin platform (separate workspace, not part of the core build)
cd ecosystem
cargo test --workspace --release
```

Cross-compiling the core from Linux needs `rustup target add x86_64-pc-windows-gnu` and `gcc-mingw-w64-x86-64`:

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

The interface language follows Windows and can be forced with `OXELIS_LANG` (for example `en`, `zh-CN`, `zh-TW`). The real-inference test of `oxelis-ml` in `ecosystem/` needs the environment variable `OXELIS_ORT_LIB` to point at an ONNX Runtime library; it is skipped when unset.

## Status

The capture core is implemented and its test suite passes on Windows and Linux. The Windows user-interface parts (tray, overlay, editor, pinned pictures, settings) have not yet been verified on a real machine; `docs/verification-checklist.md` lists what remains, and section 32 of `docs/design.md` records the current split and design. The plugin platform is a separate product and is not part of the first release.

## License

Apache-2.0, see [LICENSE](LICENSE). Third-party works keep their own licenses.
