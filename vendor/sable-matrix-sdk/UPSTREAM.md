The two crates in this directory come from
[SableClient/matrix-rust-sdk 0.21.0 at 762081d](https://git.sable.moe/SableClient/matrix-rust-sdk/src/commit/762081d9494dc4be15d38e3041d37b072754ebca)
(Apache-2.0). The root Cargo patch selects them for all SDK consumers, including
WASM. Their sibling crates still come from that same pinned revision.
The fork includes SpiritCroc's changes to flag incomplete unread counts and
apply sent receipts before the next sync (`46337f48f`, `762081d94`).

The sliding-sync client records when the typed HTTP response arrives. The base
crate uses that timestamp for explicit sticky TTLs (stable and MSC4354 field
names), preserves per-event leases beyond visible expiry, and exposes an atomic
room snapshot and a change subscription for call rosters. Leases are keyed by
event ID, so a shorter lease for an older event cannot evict its replacement
with the same sticky key.

Keep the two crates and the upstream revision in sync. Remove the local
overrides once the upstream SDK provides equivalent receipt and reconciliation
behavior.

Run the cross-crate regressions from the Red Sable repository root:

    cargo test --locked -p sable-core --lib -- sticky_ttl_primary_acceptance
