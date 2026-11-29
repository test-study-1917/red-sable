---
kind: issue
title: 收起整栏成员以扩大投屏
type: ff
status: closed
created: 2026-11-28
---

# 收起整栏成员以扩大投屏

观看投屏时，点通话右上角的「收起成员栏」，宽屏收起右侧整列，窄屏收起下方整行，投屏占用释放的空间。点「展开成员栏」恢复原布局。开关与成员是否开启摄像头无关；没有独立成员栏的普通网格不显示开关。

- 改动：`CallView.svelte` 控制整栏布局，`CallParticipantTile.svelte` 移除仅隐藏头像的逻辑；`ScreenShareZoom.svelte` 支持放大后用方向键平移画面，焦点在滑块上时仍调倍率。英文与简体中文文案同步。
- 验证：在 100% 缩放下，980px 容器中投屏宽度由 757px 增至 956px，402px 容器中高度由 352px 增至 462px；展开后尺寸复原，视频元素和媒体流未替换。`CallView.browser.test.ts` 显式设置测试语言，在中、英文系统环境下各通过 5/5，相关单测通过 25/25。
- 验证边界：未运行真实双端通话；既有原生全屏浏览器用例因模拟会话缺少 `participantControl` 未通过。
- codestable：无 Project Spec 变更。
