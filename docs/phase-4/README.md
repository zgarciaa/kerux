# Phase 4 — More protocols → v0.3

Proposed 2026-12-01, at a high level: milestone files are written when the
phase starts, after Gate 2 confirms its place
([Q17](../open-questions.md#q17)). Estimate: 6–8 weeks part-time.

WebSocket, GraphQL with schema introspection, and gRPC with reflection, all
with the same viewer and the same asserts, in the GUI and in the CLI.
*Gate: v0.3 released; idle and the other budget rows unchanged.*

## Milestones

| # | Milestone | Area | Done when (summary) |
|---|---|---|---|
| 1 | Phase 4 design and format spec v2 | docs, core | spec v2 adds WebSocket, GraphQL and gRPC request kinds; v1 files still load unchanged |
| 2 | Measurement first | — | `perf-bench --scenario ws` (10k messages in the log), baseline |
| 3 | WebSocket engine | core, http | connect, send text / binary, receive, close, ping; tokio-tungstenite; tests against `bench-server` |
| 4 | WebSocket GUI | gui | virtualized message log, send box, connection state; 10k messages with frames < 16 ms |
| 5 | GraphQL | core, http, gui | query and variables editors; introspection fetched and cached; schema-aware completion if gpui-component allows it |
| 6 | gRPC with reflection | core, http | list services through server reflection; unary and streaming calls with dynamic messages (prost-reflect); tests against a tonic test server |
| 7 | gRPC from `.proto` files | core, http | `.proto` parsed at runtime with `protox` (no `protoc`); imports resolved relative to the collection |
| 8 | Asserts and CLI for every protocol | core, cli | the same assert kinds on WS messages, GraphQL `data` / `errors` and gRPC responses; JUnit output covers them |
| 9 | Gate round and v0.3 | — | budget rows measured, v0.3 tagged with measurements |
