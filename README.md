# Oxelis

**English** | [简体中文](README.zh-CN.md)

A resident screen capture, text recognition and translation tool for Windows, built as a small container with a plugin host.

**Principles**: top performance, a minimal resident footprint, and plugins for everything else. The program itself contains only screen capture, the selection and editor, text layout reconstruction and the plugin host. It contains no translation or OCR model; those capabilities are provided by plugins that the user installs. Every work of others is named as its owner names it, see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Components

| Component | Purpose |
|---|---|
| `oxelis-daemon` | Resident process: tray icon, global hotkey (default Ctrl+Shift+Y), instant capture; starts the worker on demand |
| `oxelis-worker` | On-demand process: selection overlay and editor, text recognition, translation, plugin manager, pinned-picture host, and the command-line modes used by the MCP bridge |
| `oxelis-host` | MCP bridge: lets AI assistants read and translate on-screen text (requires the `mcp-server` plugin) |
| `oxelis-plugins` | Plugin host: manifests, permissions, QuickJS sandbox, signed catalog and installation |
| `oxelis-ml` | ONNX Runtime backend for `oxelis.ml` |
| `oxelis-ppocr` | Inference runner for the PP-OCR models published with PaddleOCR (the models come from the `paddleocr` plugin) |
| `oxelis-i18n` | Interface language: built-in English and Simplified Chinese; other languages come from language-pack plugins |
| `oxelis-translate` | Translation pipeline: text blocks, engine interface, side-by-side layout |
| `oxelis-ipc` | Frame format shared by the daemon and the worker |

The plugin hub with the official plugins: [oxelis-meadow](https://github.com/noctide/Oxelis-meadow).

## Repository layout

| Path | Contents |
|---|---|
| `docs/design.md` | Design document (Chinese): architecture, process layers, OCR and translation, the plugin system, editor specification, measurements |
| `docs/verification-checklist.md` | Checklist for verification on a real Windows machine (Chinese) |
| `plugins/official/` | Source of the official plugins |
| `tools/` | Fetching the OCR model pack, generating the third-party notices, the repository guard, test scripts |
| `prototype/` | Python prototypes for layout reconstruction and OCR engine comparison (development only) |
| `assets/icons/` | Icon sketches (SVG) |
| `THIRD_PARTY_NOTICES.md` | Every work, method and specification used, with authors and licenses |
| `CONTRIBUTING.md` | Contribution rules and the guard against leaking personal data (run `sh tools/install-hooks.sh` before the first commit) |

## Build and test

```bash
cargo test --workspace --release                          # unit and integration tests (any platform)
cargo build --release --target x86_64-pc-windows-gnu      # cross-compile the Windows executables on Linux
cargo build --release                                     # build directly on Windows
```

Cross-compiling needs `rustup target add x86_64-pc-windows-gnu` and `gcc-mingw-w64-x86-64`. The real-inference test of `oxelis-ml` needs the environment variable `OXELIS_ORT_LIB` to point at an ONNX Runtime library; it is skipped when unset. The interface language follows Windows and can be forced with `OXELIS_LANG` (for example `en`, `zh-CN`, `zh-TW`).

## Status

The core features are implemented and tested on Linux. The Windows user-interface parts (overlay, editor, plugin manager, pinned pictures, DPAPI, MCP) are cross-compiled but not yet verified on a real machine; the verification status of each part is in section 30 of `docs/design.md`, and `docs/verification-checklist.md` lists what remains to be checked.

## License

Apache-2.0, see [LICENSE](LICENSE). Third-party works keep their own licenses.
