# 内置终端字体

以下字体使用上游发行版的原始 TTF 文件，均按 SIL Open Font License 1.1 单独授权。对应目录中的 `OFL.txt` 包含各自的版权声明和许可全文。应用在“系统设置 → 关于 → 内置字体许可”中提供离线查阅。

| 字体 | 上游发布版本 | 内置字形 | 版权与许可 |
| --- | --- | --- | --- |
| JetBrains Mono | [2.304](https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304) | Regular、Bold、Italic、Bold Italic | [OFL.txt](jetbrains-mono/OFL.txt) |
| Fira Code | [6.2](https://github.com/tonsky/FiraCode/releases/tag/6.2) | Regular、Bold | [OFL.txt](fira-code/OFL.txt) |
| Source Code Pro | [2.042R-u / 1.062R-i](https://github.com/adobe-fonts/source-code-pro/releases/tag/2.042R-u%2F1.062R-i%2F1.026R-vf) | Regular、Bold、Italic、Bold Italic | [OFL.txt](source-code-pro/OFL.txt) |
| Maple Mono CN | [7.9](https://github.com/subframe7536/maple-font/releases/tag/v7.9) | Regular，取自 MapleMono-CN-unhinted.zip | [OFL.txt](maple-mono-cn/OFL.txt) |

字体和许可在构建时嵌入桌面端可执行文件。启动时 GPUI 将字体注册到应用内存中，无需联网或安装到系统。终端和设置预览关闭了编程连字，便于逐字符移动光标和选择文本。
