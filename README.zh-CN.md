# Oxelis

[English](README.md) | **简体中文**

Resident screen capture, text recognition and translation tool for Windows, built as a small container with a plugin host.

**设计原则**：极致性能、常驻低占用、由插件承担其余功能。程序本体仅包含截屏、选区与编辑器、版面重建和插件宿主，不内置任何翻译或 OCR 模型；这些能力以插件形式提供，由用户自行安装。他人的成果一律标明原名与来源，见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 组成

| 组件 | 作用 |
|---|---|
| `oxelis-daemon` | 常驻进程：托盘、全局热键（默认 Ctrl+Shift+Y）、即时截屏，按需启动 worker |
| `oxelis-worker` | 按需进程：选区覆盖层与编辑器、文字识别、翻译、插件管理页、钉图宿主，以及供 MCP 桥使用的命令行模式 |
| `oxelis-host` | MCP 桥：使 AI 助手可以读取屏幕文字并翻译（须先启用插件 `mcp-server`） |
| `oxelis-plugins` | 插件宿主：清单、权限、QuickJS 沙箱、签名目录与安装 |
| `oxelis-ml` | 供 `oxelis.ml` 使用的 ONNX Runtime 后端 |
| `oxelis-ppocr` | PaddleOCR 系列 PP-OCR 模型的推理运行器（模型由插件 `paddleocr` 提供） |
| `oxelis-i18n` | 界面语言：内置英文与简体中文，其他语言由语言包插件提供 |
| `oxelis-translate` | 翻译流水线：文本分块、引擎接口、并排版面 |
| `oxelis-ipc` | daemon 与 worker 共用的帧格式 |

插件库与官方插件：[oxelis-meadow](https://github.com/noctide/oxelis-meadow)。

## 目录

| 路径 | 内容 |
|---|---|
| `docs/verification-checklist.md` | Windows 实机验证清单 |
| `CONTRIBUTING.md` | 贡献规则与防泄漏检查（提交前先运行 `sh tools/install-hooks.sh`） |
| `docs/design.md` | 设计文档：架构、进程分层、OCR 与翻译方案、插件体系、编辑器规格、实测结果 |
| `plugins/official/` | 官方插件源码 |
| `tools/` | 获取 OCR 模型包、生成第三方清单、测试系统 OCR 的脚本 |
| `prototype/` | 版式重建与 OCR 引擎对比的 Python 原型（仅供开发） |
| `assets/icons/` | 图标草图（SVG） |
| `THIRD_PARTY_NOTICES.md` | 所有引用的作品、方法与规范，及其作者与许可 |

## 构建与测试

```bash
cargo test --workspace --release                          # 单元与集成测试（任意平台）
cargo build --release --target x86_64-pc-windows-gnu      # 在 Linux 上交叉编译 Windows 可执行文件
cargo build --release                                     # 在 Windows 上直接编译
```

界面语言默认跟随 Windows，可用环境变量 `OXELIS_LANG`（如 `en`、`zh-CN`、`zh-TW`）指定。

交叉编译需要 `rustup target add x86_64-pc-windows-gnu` 与 `gcc-mingw-w64-x86-64`。`oxelis-ml` 的真实推理测试需要设置环境变量 `OXELIS_ORT_LIB` 指向 ONNX Runtime 库文件，未设置时跳过。

## 状态

核心功能已实现并在 Linux 上测试；Windows 界面部分（覆盖层、编辑器、插件管理页、钉图、DPAPI、MCP）仅完成交叉编译，各项的验证状态见 `docs/design.md` 第 30 节。

## 许可

Apache-2.0，见 [LICENSE](LICENSE)。引用的第三方作品遵循各自的许可。
