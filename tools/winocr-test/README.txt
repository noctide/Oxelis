Windows 系统 OCR 测试包
=======================
目的：测 Windows 自带 OCR（Windows.Media.Ocr）对代码、界面、中文的识别效果，
      和 PP-OCR、Tesseract 用同一套指标对比。

步骤
1. 解压本文件夹到任意位置（路径里有中文或空格也可以）。
2. 打开 "Windows PowerShell"（开始菜单搜 powershell，选 Windows PowerShell，不要选 PowerShell 7）。
3. 进入解压后的文件夹，运行：
     powershell -ExecutionPolicy Bypass -File .\run-winocr.ps1
4. 脚本会对 images 里的 8 张图各识别一遍，英文 en-US 和中文 zh-Hans-CN 各一遍，
   结果写到 winocr_out 文件夹（每张图每种语言一个 json）。
5. 把整个 winocr_out 文件夹压缩后发回对话。

注意
- 如果提示某语言"没有安装 OCR 语言包"，说明系统没装对应语言，会自动跳过，不影响另一种。
  安装方法：设置 > 时间和语言 > 语言和区域 > 添加语言（中文简体、英语）。
- 脚本只读取 images 里的图片，不会联网，也不会修改系统设置。
- 如果脚本报错，请把完整的红色报错文字发回，我来改。
- 脚本我没有在 Windows 上实际运行过（我的环境是 Linux），可能需要调整。
