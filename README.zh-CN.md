# Oxelis

[English](README.md) | **简体中文**

常驻的 Windows 截屏、文字识别与翻译工具：一个很小的截屏核心，插件平台放在独立的工作区。

**设计原则**：极致性能、常驻低占用、由插件承担其余功能。截屏核心只包含截屏、选区与编辑器、版面重建、系统 OCR，以及调用插件用的接口；不内置插件运行时、翻译引擎或 OCR 模型。插件宿主和翻译流水线在 [`ecosystem/`](ecosystem/) 中，由用户单独安装。他人的成果一律标明原名与来源，见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

框选后，点击「旋转并贴图」或按 Ctrl+R，截图会连同标注顺时针旋转 90° 并置顶。单击贴图后，直接输入角度并按 Enter（如 12.5 顺时针、-12.5 逆时针、0 恢复原图），或按住 Ctrl 滚动滚轮，每格调整 1°。角度以原始截图为准，空角填白。按 R 右转、Shift+R 左转，每次 90°。按 Ctrl+C 复制，Ctrl+S 保存到图片目录下的 Oxelis 文件夹。

## 组成

### 截屏核心（`crates/`，由根工作区构建）

| 组件 | 作用 |
|---|---|
| `oxelis-daemon` | 常驻进程：托盘、全局热键（默认 Ctrl+Shift+Y）、即时截屏，按需启动 worker |
| `oxelis-worker` | 按需进程：选区覆盖层与编辑器、系统 OCR、钉图宿主 |
| `oxelis-settings` | 设置窗口：常规、快捷键、扩展、关于；自绘界面并提供 UI Automation 无障碍 |
| `oxelis-i18n` | 界面语言：内置英文与简体中文，其他语言由语言包插件提供 |
| `oxelis-ipc` | 核心进程共用的配置文件与帧格式 |

### 插件平台（`ecosystem/`，独立工作区与独立产品）

| 组件 | 作用 |
|---|---|
| `oxelis-plugins` | 插件宿主、管理器与 `plugind`：清单、权限、QuickJS 沙箱、签名目录与安装 |
| `oxelis-translate` | 翻译流水线：文本分块、引擎接口、并排版面 |
| `oxelis-ml` | 供 `oxelis.ml` 使用的 ONNX Runtime 后端 |
| `oxelis-ort` | OCR 与插件模型共用的唯一 ONNX Runtime 环境 |
| `oxelis-ppocr` | PaddleOCR 系列 PP-OCR 模型的推理运行器（模型由插件 `paddleocr` 提供） |
| `oxelis-host` | MCP 桥：使 AI 助手可以读取屏幕文字并翻译（须先启用插件 `mcp-server`） |

[插件使用指南与示例](docs/plugins.md) · [English](docs/plugins.en.md)

插件库与官方插件：[oxelis-meadow](https://github.com/noctide/Oxelis-meadow)。

## 目录

| 路径 | 内容 |
|---|---|
| `crates/` | 截屏核心：daemon、worker、settings、i18n、ipc |
| `ecosystem/` | 插件平台：宿主、管理器、plugind、翻译、ML、PP-OCR、MCP 桥 |
| `docs/design.md` | 设计文档：架构、进程分层、OCR、插件体系、编辑器规格、实测结果 |
| `docs/verification-checklist.md` | Windows 实机验证清单 |
| `tools/` | 核心守门、仓库守门、获取 OCR 模型、生成第三方清单、测试脚本 |
| `prototype/` | 版式重建与 OCR 引擎对比的 Python 原型（仅供开发） |
| `assets/brand/` | 应用图标（SVG、ICO） |
| `THIRD_PARTY_NOTICES.md` | 所有引用的作品、方法与规范，及其作者与许可 |
| `CONTRIBUTING.md` | 贡献规则与防泄漏检查（提交前先运行 `sh tools/install-hooks.sh`） |

## 构建与测试

```bash
# 截屏核心（daemon、worker、settings）
cargo test --workspace --release
cargo build --release

# 插件平台（独立工作区，不属于核心构建）
cd ecosystem
cargo test --workspace --release
```

在 Linux 上交叉编译核心需要 `rustup target add x86_64-pc-windows-gnu` 与 `gcc-mingw-w64-x86-64`：

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

界面语言默认跟随 Windows，可用环境变量 `OXELIS_LANG`（如 `en`、`zh-CN`、`zh-TW`）指定。`oxelis-ml` 的真实推理测试位于 `ecosystem/`，需要设置环境变量 `OXELIS_ORT_LIB` 指向 ONNX Runtime 库文件，未设置时跳过。

## 状态

截屏核心已实现，测试套件在 Windows 与 Linux 上通过。Windows 界面部分（托盘、覆盖层、编辑器、钉图、设置窗口）尚未在真机上验证；剩余项目见 `docs/verification-checklist.md`，当前的分工与设计见 `docs/design.md` 第 32 节。插件平台是独立产品，不在首发版本中。

## 许可

Apache-2.0，见 [LICENSE](LICENSE)。引用的第三方作品遵循各自的许可。
