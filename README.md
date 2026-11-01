# Oxelis

Lightweight always-on screen translator for Windows — OCR capture, selection translate, WASM plugins.

设计理念：**极致性能 + 常驻低占用 + 插件可以解决一切事务**（极小的内核，其余能力走插件）。

## 目录

| 路径 | 内容 |
|---|---|
| `docs/design.md` | 完整设计文档：架构、进程分层、OCR 与翻译方案、插件接口、交互流程、实测结果 |
| `prototype/` | 版式重建与 OCR 引擎对比的 Python 原型 |
| `tools/winocr-test/` | 在 Windows 上测试系统 OCR 的脚本与测试图 |
| `assets/icons/` | 图标概念稿（SVG） |
| `crates/` | Rust 实现（进行中） |

## 状态

早期阶段。设计与原型验证已完成，正在搭建 Rust workspace 和常驻 daemon。

## 构建

```bash
cargo test --workspace                                   # 协议与 BMP 写入的单元测试（任意平台）
cargo build --release --target x86_64-pc-windows-gnu     # 在 Linux 上交叉编译 Windows 可执行文件
cargo build --release                                    # 在 Windows 上直接编译
```

交叉编译需要 `rustup target add x86_64-pc-windows-gnu` 和 `gcc-mingw-w64-x86-64`。

## Rust 现状（第 1 步：抓屏链路）

| crate | 作用 | 状态 |
|---|---|---|
| `oxelis-ipc` | daemon 与 worker 共用的帧格式（共享内存，44 字节表头 + 像素） | 完成，10 个测试 |
| `oxelis-daemon` | 常驻：托盘、全局热键 Ctrl+Alt+T、开机自启、**按热键立即抓屏**并交给 worker | 能编译，**未在 Windows 上运行验证** |
| `oxelis-worker` | 按需：读取冻结帧，写成 BMP 供检查 | 能编译，**未在 Windows 上运行验证** |

当前用 GDI `BitBlt(CAPTUREBLT)` 抓屏；计划替换为 Windows Graphics Capture，帧格式不变。
