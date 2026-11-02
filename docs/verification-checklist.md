# Windows 实机验证清单

测试包：`oxelis-ocr-test35.zip`（解压后运行 `run-auto.bat`）。逐项勾选，失败的记下现象，最好附上控制台输出。
没有标"可选"的都是发布前必须通过的。`extras\` 里的插件默认不启用，按对应一节的说明放入。

## A. 基础
- [ ] A0 确认运行的是新版：托盘图标悬停提示里有构建号（如 `Oxelis 1a2b3c4 (Ctrl+Shift+Y)`），「插件…」窗口标题里也有 `[构建号]`；与测试包 README 里写的构建号一致。旧版的 `oxelis-daemon.exe` 如果还在运行，新版会自动请它退出并接管
- [ ] A5 编辑阶段按 `Tab`（或 `H`）隐藏/显示工具条，隐藏后选区和把手仍可用
- [ ] A1 运行后托盘出现图标，任务管理器里 `oxelis-daemon.exe` 的内存约 1–3 MB
- [ ] A2 按 `Ctrl+Shift+Y`：画面立即冻结，没有明显延迟（浏览器菜单、下拉框保持展开）
- [ ] A3 托盘菜单：延时 3 秒截屏、开机自启（勾选后重启生效，取消后不再自启）、插件…、退出
- [ ] A4 退出后 `oxelis-daemon.exe` 和 `oxelis-worker.exe` 都消失

## B. 选区与编辑器
- [ ] B1 拖选后选区外变暗，左上方显示尺寸
- [ ] B2 四边单向缩放、四角双向缩放、右上外侧把手移动、Shift 保持比例
- [ ] B3 点选区外：在同一张冻结画面上重新选择
- [ ] B4 工具条五组按钮都在；悬停有提示；撤回/恢复/清屏按钮在没有内容时变灰
- [ ] B5 形状（方形含圆角滑杆、圆、三角、星、任意）、线条（直线、箭头、双箭头）、手写笔；实线/虚线；颜色（色盘）；粗细（滚轮和滑杆弹窗）
- [ ] B6 文字：用中文输入法输入，候选框跟随位置；序号；橡皮擦（整条擦除）
- [ ] B7 局部：马赛克、放大镜、聚焦、高亮笔；取色（格式切换、取样、复制）
- [ ] B8 复制图片（Enter）、保存（Ctrl+S，文件在 `图片\Oxelis`）、取消（Esc）
- [ ] B9 **钉图**：连钉 3 张；拖动、滚轮缩放、Ctrl+C、右键关闭；任务管理器里只有 1 个 `oxelis-worker.exe`；全部关闭后它消失
- [ ] B10 多显示器（可选）、125%/150% 缩放下的选区和标注位置正确

- [ ] B11 文字工具：点哪里，光标就在哪里（竖线的中点对着十字中心，左边缘对着十字）
- [ ] B12 橡皮擦：画一条长线，只擦中间一段；对矩形、马赛克、手写、文字都能擦出缺口；擦完撤回只撤回一笔擦除；之后新画的东西不被擦
- [ ] B13 取色：面板里同时列出 HEX/RGB/HSL/HSV/CMYK/0–1；点击或按 1–6 复制；面板不被工具条挡住，文字完整
- [ ] B14 编辑阶段按 Ctrl+C 复制图片

## C. 识别
- [ ] C1 `R`/点「识」：先出快速结果，随后被精准结果替换；`Tab` 在两者间切换
- [ ] C2 代码、菜单、中英文混排、表格各截一张，版面（缩进、对齐、空行）与屏幕一致
- [ ] C3 `I` 切换图标占位符，`G` 切换网格；拿不准的字显示颜色
- [ ] C4 删除 `plugins\official\paddleocr` 后只用 Windows OCR，仍可识别；放回恢复精准识别

## D. 翻译与插件管理
- [ ] D1 `Ctrl+Shift+Y` → 点「译」：默认用 MyMemory，结果与原文并排对齐，不超出屏幕
- [ ] D2 `OXELIS_TRANSLATE_ENGINE=deepl` 并在插件设置里填密钥：翻译成功；`plugins\data\translate-deepl.json` 里的密钥是 `dpapi:` 开头的密文
- [ ] D3 托盘「插件…」：列表、详情（含「使用了他人的成果」）、启用/停用、设置保存
- [ ] D4 「在线浏览…」：列出 9 个插件；安装一个未安装的（窗口不卡）；断网时报错而不是卡死
- [ ] D5 社区插件：安装后不会运行，查看权限并确认后才启用；改权限后要求重新确认
- [ ] D6 编辑器插件：`text-tools`（¶ ≡ 按钮）、`selection-stats`（Σ 面板）只在识别或翻译之后出现在面板下方，编辑阶段的工具条里没有；拖动选区时无残影
- [ ] D7 （可选）`extras\theme-amber`：边框和工具条变色，工具条在选区上方
- [ ] D8 （可选）本机服务：Ollama（`translate-openai` 地址 `http://localhost:11434/v1`）或 MTranServer（`translate-mtran`，若报"could not find N translations"请把冒号后的内容发给我）

## E. 其他功能
- [ ] E1 `oxelis.ml`：把 `extras\hello-ml` 放入 `plugins\community\`，确认权限并启用，点 `ML` 按钮提示 `model says [2,4,7]`；之后精准识别仍正常（同一进程两处初始化 ONNX Runtime，这是我最不确定的地方）
- [ ] E2 MCP：把 `extras\mcp-server` 放入 `plugins\official\`；在命令行运行 `echo {"jsonrpc":"2.0","id":1,"method":"tools/list"} | oxelis-host.exe` 应列出 `read_screen_text`、`translate_text`（没有 `screenshot`）；（可选）接 Claude Desktop 实际调用
- [ ] E3 删除 `mcp-server` 后再运行上一条，工具列表为空

## F. 界面语言
- [ ] F1 Windows 显示语言为中文：托盘、工具条提示、识别面板、插件管理页都是中文
- [ ] F2 设环境变量 `OXELIS_LANG=en` 后重启：全部变成英文，没有形如 `mgr.xxx` 的原样键名
- [ ] F3 （可选）`extras\language-zh-tw` 放入 `plugins\official\`，`OXELIS_LANG=zh-TW`：显示繁体中文（有不自然的用词请记下）
- [ ] F4 英文界面下，翻译默认目标语言是英文；`OXELIS_TRANSLATE_TO=zh-CN` 可覆盖

## G. 稳定性
- [ ] G1 连续截 20 次，`oxelis-worker.exe` 峰值内存和退出后是否释放
- [ ] G2 识别、翻译进行中按 Esc 或再次热键，不崩溃
- [ ] G3 杀毒软件或 SmartScreen 是否拦截（哪个文件、什么提示）

## 反馈格式
编号 + 现象（一句话）+ 截图或控制台输出。通过的可以只回编号。
