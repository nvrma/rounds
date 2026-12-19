# Contributing to rounds

Thanks for helping. Bugs, ideas and pull requests are all welcome.

## Getting going

```sh
git clone https://github.com/nvrma/rounds && cd rounds
cargo run                 # the screen
cargo run -- --check      # one round, printed, then exit
cargo test
```

The tests include a real check of the computer running them (on Linux and macOS), so a broken probe shows up right away. CI runs everything on Linux, macOS and Windows.

Before a pull request: `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test`. The probe is a POSIX shell script, so `shellcheck src/probe.sh` too.

## How it's built

| File | What it does |
|---|---|
| `probe.sh` | the read-only check that runs on each machine; it only prints facts |
| `probe.rs` | running the probe over your own `ssh`, and the commands you ask for |
| `checks.rs` | turning what the probe printed into problems, each with what it means and its fix |
| `machines.rs`, `hosts.rs`, `tailscale.rs`, `list.rs` | finding the machines: this computer, your ssh config, your tailnet, the ones you add |
| `ignore.rs` | problems you've set aside |
| `app.rs`, `ui.rs`, `onboarding.rs` | the screen: state and input, drawing, the first-run setup |

A new check is a few lines in `probe.sh` that print a fact, and a rule in `checks.rs` with a test beside it. Checks never change anything on a machine.

## Releases

A release is a version bump in `Cargo.toml` with a matching section in `CHANGELOG.md`, merged to `main`. Once CI passes, the release workflow tags it, builds Linux, macOS and Windows binaries, attaches them with their checksums, and only then publishes the release, with the changelog section as its notes. Nothing releases until the version changes.
