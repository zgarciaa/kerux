# examples/basic

The fixture collection of [spec v1](../../docs/collection-format.md): every
file kind and field of the spec at least once. Its requests target
`bench-server` (`cargo xtask bench-server --port 8787`). Tests start here;
change it together with the spec.

To run it, with the server up and any value for its secrets in
`KERUX_SECRET_API_TOKEN`, `KERUX_SECRET_API_KEY` and `CI_ADMIN_PASSWORD`:
`cargo run -p kerux-cli -- run examples/basic --env ci`.

This README is not part of the collection: Kerux ignores files the spec does
not name.
