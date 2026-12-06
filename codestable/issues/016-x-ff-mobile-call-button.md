---
kind: issue
title: 恢复手机端房间标题栏的通话按钮
type: ff
status: closed
created: 2026-12-06
---

# 恢复手机端房间标题栏的通话按钮

合并保留了空间内群聊的旧菜单入口，但新版手机标题栏已不显示该菜单。按上游 `159d811ea` 恢复标题栏入口。

- 改动：`src/lib/features/room/RoomView.svelte` 删除旧菜单转发，保留通话权限、大群显示设置和独立语音房的入口。
- 验证：原失败的 Android 模拟用例通过，标题栏同时显示通话和未读线程按钮；桌面和手机的语音房相邻用例也通过。
- codestable：无规格变更。
