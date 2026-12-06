# Phase 1, milestone 11 — Secrets in the keychain

[Phase 1](README.md) · Done 2026-12-06 · Labels: `area:storage` `area:core`

## Goal

Secret values live in the OS keychain; collection files hold references
only. Done when:

- Set / get / delete through `keyring` pass with its mock credential store
  (unit tests) and with the real store on Windows (test marked `#[ignore]`,
  run by hand).
- A test writes a collection whose variables include secrets and asserts that
  no secret value appears in any file written.
- Resolution chain keychain → environment variable
  `KERUX_SECRET_<NAME>` (or a mapping in the environment file) →
  error ([Q11](../open-questions.md#q11)); the CLI resolves secrets this way
  on the Linux runner, which has no secret service.
- A missing secret is an error naming the reference, never the value of
  another secret.

## Design

- Keychain entries are keyed by collection id + environment + variable name;
  the collection id is a UUID stored in the collection's root file, so two
  clones of the same repo share entries on one machine.

## Results

Done 2026-12-06, in one session.

**What was built.**

- `kerux_core::vars`:
  - `Keychain` (`get`, `set`, `delete` by `SecretKey`) and
    `KeychainError`. Calls may block, so they run on the engine thread.
  - `SecretChain<K: Keychain>`, the `SecretStore` of a run: keychain → the
    reference's `env`, or `KERUX_SECRET_<NAME>` → `SecretError`.
    `SecretChain::new` reads the process environment; `with_env` takes a
    lookup (tests).
- `kerux_core::commands`:
  - `set_secret(collection, environment, name, value, keychain)`: the
    value goes to the keychain first, then the file gets `name = { secret
    = true }`. A plain value is replaced, and a declared secret keeps its
    `env` and its file is not written.
  - `forget_secret` removes the keychain value only.
  - `save_environment` writes `environments/<stem>.toml`.
  - `CommandError` gains `InvalidName` and `Keychain`.
- Model: `Collection::environments` holds `EnvironmentEntry { file,
  revision }`, so environment writes get the same conflict check as the
  other files. `VariableDecls::insert`.
- `kerux_storage::OsKeychain` implements `Keychain` over `keyring-core`.
  The platform store (Windows Credential Manager, macOS login keychain,
  Secret Service) is opened on first use. `OsKeychain::with_store` takes
  any store, such as `keyring_core::mock::Store`. Entries are service
  `kerux` (`KEYCHAIN_SERVICE`), user `<collection id>/<environment>/<name>`
  (`entry_user`), written into the spec.
- Tests: `vars::secrets` (5 new), `commands` (6 new), `kerux-storage`'s
  `keychain` (4, plus the `#[ignore]` real-store test) and
  `crates/storage/tests/secrets.rs` (3, on a copy of `examples/basic`).

**Criteria.**

- Set / get / delete pass with the mock store. The real store passes on
  Windows (`cargo test -p kerux-storage -- --ignored os_keychain`). Run
  first, it caught a bug: `set_password` stores UTF-16 on Windows, so
  reading the raw bytes gave each character followed by a NUL. `get` now
  uses `get_password`.
- No value in any file: on a copy of `examples/basic`, four secrets are
  set (a collection secret, two environment secrets, and a plain
  `legacy_token = "s3cr3t-legacy-token"` saved first and then made
  secret). No file holds any of the values afterwards. Only
  `environments/local.toml` changed, its comments kept, ending in
  `legacy_token = { secret = true }`. Reloaded, the requests send the
  keychain's values (Bearer and API key).
- Chain: keychain first, then the environment variable. A keychain that
  fails every call (mock errors, as on a runner) gives
  `KERUX_SECRET_API_TOKEN`, and `CI_ADMIN_PASSWORD` through `env`. On WSL,
  which has a session bus but no Secret Service, the real store fails in
  0.1 s with `ServiceUnknown … org.freedesktop.secrets`, the case the
  chain falls through.
- A missing secret: ``secret `api_token` of environment `local` has no
  value: it is not in the keychain and the environment variable
  KERUX_SECRET_API_TOKEN is not set``. With the keychain failing, the
  message also says why. Tests check that no other secret's value (in the
  keychain or the environment) appears in it.

**Decisions not in the design.**

- **`keyring-core`, not `keyring`**: keyring 4 is a sample app, and its
  docs send libraries to keyring-core plus one store crate per platform.
  Dependencies (approved 2026-12-05): `keyring-core 1.1`,
  `windows-native-keyring-store 1.1`, `apple-native-keyring-store 1`
  (`keychain`), `zbus-secret-service-keyring-store 1`
  (`rt-async-io-crypto-rust`). New packages: 2 on Windows, 2 on macOS,
  about 20 on Linux (secret-service and RustCrypto's aes, cbc, hkdf,
  sha2). zbus and async-io were already in the tree through GPUI. No
  OpenSSL, no libdbus; `cargo deny` ok.
- **A keychain that cannot be read moves on** to the environment
  variable instead of failing the request: that is the runner case. The
  final error carries the keychain's reason.
- **An empty environment variable counts as not set**: GitHub Actions
  gives `""` for a secret the repo does not have, and sending an empty
  token would hide that. Written into the spec.
- **Errors leave out stored bytes**: keyring-core's `BadEncoding` and
  `BadDataFormat` carry the stored bytes; `OsKeychain` drops them.
- **`forget_secret` keeps the declaration**: removing a variable is the
  environment editor's job (Phase 2, milestone 9). Removing a declaration
  by hand leaves its keychain entry behind.
- **Making a committed value secret** removes it from the file, not from
  the Git history; the value should be rotated (doc comment on
  `set_secret`).
- **No budget run**: neither `kerux-gui` nor `kerux-cli` links
  `kerux-storage` yet, and `core` only gains a trait and a generic the GUI
  does not use. The CLI's size and overhead are measured when it links
  the keychain (milestone 14).

Tests: `cargo test --workspace`, clippy, fmt, `deny`, `arch-check` green
on Windows. `kerux-core` and `kerux-storage` tests green on WSL Ubuntu.
