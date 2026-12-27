---
kind: issue
title: 通话断联后最多自动重新入会三次
type: ff
status: closed
created: 2026-12-27
---

# 通话断联后最多自动重新入会三次

[019](019-x-ff-call-keepalive.md) 可绕过单次续期卡顿，但所有续期都被阻断超过 20 秒时，原客户端仍会停在通话失败。参照定制 Element Call 的 `CallView.tsx`，同一通话累计最多自动重新入会 3 次，成功不重置次数，手动重试或开始另一通话时重置。

- 改动：`sable-core` 的 `calls/mod.rs`、`calls/runtime.rs` 区分续期事件已过期和权限、加密状态等其他错误。`api/calls.rs`、`protocol.rs` 和生成的绑定传递重入标记及 `membership_expired`。自动重入只加入仍有其他成员的通话，不发新邀请。前端 `call-session.svelte.ts` 在成员过期或 LiveKit 最终断联时重新获取凭证和密钥，保留麦克风、摄像头、静音和按键说话模式。通话视图和通话栏显示重连中，用户可随时挂断。
- 验证：本地 Synapse、LiveKit 和三个 Chromium 客户端进行加密通话。对一端连续五轮各阻断全部续期 22 秒：前三轮自动恢复，第四轮停在“重试”，手动重试后第五轮再次自动恢复。闭麦时不发声，打开麦克风后六路音频能量恢复增长。另阻断 LiveKit 全部 10 次底层重连，自动重新入会后复核摄像头仍在发送、六路音频均恢复。关掉摄像头并静音后再次断联，重入保持不收听、不发送，取消静音后收发正常。 Rust 定向 256 项、前端通话 521 项通过，WASM 构建、协议同步、Clippy、前端类型和提交前检查通过。
- codestable：补充 [017](017-o-call-reconnect.md) 的短线恢复和 [019](019-x-ff-call-keepalive.md) 的保活机制。无规格变更。
