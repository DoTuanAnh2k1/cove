# Vendored copy of zca-go

- Source: https://github.com/panoti/zca-go, commit `d4b969d9827e322eeab4c043813a9b95bab3b80d` (2026-12-31), MIT license (see `LICENSE` and `THIRD_PARTY.md`).
- Left out: its own tests, the recordings of zca-js they compare with, `docs`, `e2e` and `examples`.
- Added: `testzalo/`, which opens the library's pretend Zalo to the connector's tests.
- Changed: the versions in `go.mod`, to the ones the Messenger connector already uses.

The copy is pinned on purpose: this code handles the login of a Zalo account, so an update is read before it is taken in.
