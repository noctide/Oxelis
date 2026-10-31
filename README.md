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
