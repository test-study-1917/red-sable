---
kind: issue
title: 收件箱按增量补载未读通知
type: ff
status: closed
created: 2026-12-29
---

# 收件箱按增量补载未读通知

过去每条新消息都会改变同步头，让收件箱重新下载到较早的未读提及。现在已读边界不变时，收件箱从本机连续的同步记录中处理新增事件；遇到缺口先沿已有游标补到上次检查的位置，再处理下一处缺口。已读历史仍独立分页。

- 改动：`crates/sable-core/src/inbox.rs` 和 `inbox_tests.rs`，网页和 Android 共用。旧扫描记录无需迁移。
- 验证：Chromium 连接本地 Continuwuity，关闭搜索抓取，房间仅通知提及和关键词。保留一条未读提及，之后积压 5053 条普通消息，再间隔 4.5 秒收到两条普通消息。该房间的 `GET /messages` 从 104 次、3.63 MB 响应体降到 0 次，铃铛仍为 1。连续两次同步断档遗漏的提及均已补回，随后新提及正常显示；手动全部已读后可查看已读历史。Rust 收件箱 63 项测试、WASM 构建和 Android ARM64 核心编译检查通过。
- codestable：保留 [015](015-x-ff-inbox-unread-recovery.md) 的未读计数和断网恢复规则，无规格变更。
