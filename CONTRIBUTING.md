# Contributing

Bug reports, ideas and pull requests are welcome. For a bigger change, please open an issue first, so nobody does work that does not fit.

When you report a bug, add your terminal, your system and the output of `tty95 --check`.

## Building

You need [Rust](https://rustup.rs) 1.95 or newer.

```sh
cargo run --release      # start tty95
cargo test               # run the tests
```

One test uses the real trash of your computer, so it only runs when you ask: `cargo test -- --ignored`.

## Before you open a pull request

- `cargo test` passes without compiler warnings.
- New behaviour has a test. The desktop draws on a canvas that needs no terminal, so windows, menus and programs can all be tested.
- If you changed drawing or input, try it in Ghostty, Kitty and WezTerm. They differ more than you would expect.
- Art is your own. Nothing copied from Microsoft or anyone else.

## Where things are

| Path | What it is |
| --- | --- |
| `src/apps/` | The programs and games, one file each |
| `src/shell.rs` | Desktop, taskbar, Start menu and where events go |
| `src/wm.rs` | Windows: stacking, moving, resizing |
| `src/canvas.rs` | What everything draws on: text cells with images behind them |
| `src/term/` | Input, output and the image protocols of the terminals |
| `src/config.rs` | The settings file, described in [docs/settings.md](docs/settings.md) |
| `assets/source/` | Original artwork. `cargo run --example build_assets` turns it into `assets/` |
| `install.sh` | The install script. Test it with `packaging/test-install.sh target/release/tty95` |

To add a program, write it in `src/apps/`, implement the `App` trait from `src/app.rs` and add it to `PROGRAMS` in `src/apps/mod.rs`.

## Releases

Set the version in `Cargo.toml`, commit, and push a tag such as `v0.1.0`. GitHub Actions builds the programs for macOS and Linux, publishes them on GitHub, Homebrew and crates.io, and then installs the release on four kinds of computers to check it.
