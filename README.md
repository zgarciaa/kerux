# Kerux

Kerux (Greek κῆρυξ, "herald") is an open-source desktop HTTP client in Rust
with a native, GPU-rendered UI (no Electron, no webview), collections stored
as plain files you can keep in Git, and a CLI (`kerux`) that runs the same
collections in CI.

- **Local-first:** no account, no cloud, no telemetry.
- **Fast and light by design:** ≤ 60 MB of private memory idle, < 300 ms
  to a usable window
  ([budget](docs/ROADMAP.md#budget-a-requirement-not-a-goal)), measured and
  published with every release.
- **One engine** for the GUI and the CLI.

Status: **Phase 1 done** (core and CLI). `kerux` runs collections and
imports them from Postman; the desktop app is next. There are no releases
yet. See [docs/ROADMAP.md](docs/ROADMAP.md).

## Running a collection

```sh
cargo run -p kerux-cli -- run <collection> --env <name>
cargo run -p kerux-cli -- run <collection> --reporter junit --output report.xml
cargo run -p kerux-cli -- import postman <export.json> <new-folder>
```

`run` exits with 1 when an assert or a request fails, and with 2 on bad
input. [examples/basic/](examples/basic/README.md) is a collection to try.
The files are described in
[docs/collection-format.md](docs/collection-format.md).

## Building

Needs a stable Rust toolchain (edition 2024, Rust 1.85 or newer).

```sh
cargo build --workspace
cargo test --workspace
cargo xtask arch-check   # crate dependency rule
cargo deny check         # licenses, bans, advisories (needs cargo-deny)
```

## Contributing

Issues and pull requests are welcome; read [CONTRIBUTING.md](CONTRIBUTING.md)
first (Conventional Commits, PRs merged by rebase, the performance budget).
Security issues: [SECURITY.md](SECURITY.md). This project follows a
[code of conduct](CODE_OF_CONDUCT.md).

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in the work by you, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or
conditions.
