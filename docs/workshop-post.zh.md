<!--
LingChat 创意工坊 = SlimeBoyOwO/LingChat 仓库的 GitHub Discussions。
客户端解析规则（crates/ling-chat-main/src/api/workshop.rs）：
- 正文第一张图片 = 封面/头像（可选，没有就不显示）
- 「## 介绍」（或 相关信息/描述/简介/说明/概述）下面的内容 = 简介
- 「## 标签」下面按空白分割 = 标签
目前（2026-12）Discussions 里没有专门的「插件」分类；已有分类：Character、Assets、Scripts、General、
Ideas、Show and tell、Q&A。之前有人把 Chrome 插件发在 Assets。发帖前可以先问维护者放哪一类。
发帖前把下面的 <你的 GitHub 用户名>/<仓库名> 换掉，并把 Release 链接填好。这个文件本身只是草稿。
-->

# 【插件】pc_cleaner：让角色帮你清理电脑垃圾（扫描 + 确认后清理）

<!-- 可选：在这里放一张截图作为封面，例如角色报告扫描结果的画面（记得打码路径里的用户名） -->

## 介绍

让角色帮你扫描电脑里的垃圾文件（临时文件、缩略图缓存、浏览器缓存、回收站、Windows Update 下载缓存），按类别报告大小；**只有你明确同意后**才会清理。

- 扫描只读；清理前角色必须先列出类别和大小、等你说好；回收站和 Windows 系统目录还要单独再确认
- 每次执行都会弹出 LingChat 自带的命令确认窗口（清理时是“删除确认”）
- 固定白名单，不碰 LingChat 数据、浏览器 Cookie/密码/历史，不跟随符号链接，不结束任何进程，浏览器开着就拒绝清它的缓存
- 先用 dry-run 试跑，列出会删什么；每次清理都有完整日志

**注意：** 这个插件通过 `execute_command` 调用一个外部程序 `pc-cleaner.exe`（Rust，开源，可以自己编译）。插件脚本本身没有绕过沙箱，只是把固定格式的命令交给宿主，由你在弹窗里确认。仅支持 Windows 桌面版。

下载与说明：https://github.com/<你的 GitHub 用户名>/<仓库名>/releases
源码与安全说明：https://github.com/<你的 GitHub 用户名>/<仓库名>

安装：
1. 下载 `pc-cleaner.exe` 和 `pc_cleaner-plugin-v0.2.0.zip`，用 SHA256SUMS.txt 校验
2. 设置 → 插件 → 从压缩包导入插件，导入后手动开启
3. 在插件设置里填 `pc-cleaner.exe` 的完整路径，建议也填 LingChat 的 data 文件夹
4. 第一次请先让角色“试跑”，再只清缩略图缓存试试

## 标签

插件 工具 清理 Windows
