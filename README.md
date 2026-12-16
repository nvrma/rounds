<div align="center">

# rounds

**One terminal screen for everything you run: what needs you, across all your machines, with the fix one key away.**

[![CI](https://github.com/nvrma/rounds/actions/workflows/ci.yml/badge.svg)](https://github.com/nvrma/rounds/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/nvrma/rounds?sort=semver)](https://github.com/nvrma/rounds/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[**Website & docs**](https://nakulv.com/rounds/) · [Releases](https://github.com/nvrma/rounds/releases) · [Release notes](https://nakulv.com/rounds/releases/)

</div>

```
 ◉ rounds   ✗ 4 now   ! 2 soon   · 1 good to know                     4 machines · checked just now
────────────────────────────────────────────────────────────────────────────────────────────────────
                            │
 machines ────────────────  │ on every machine ───────────────────────────────────────────────────
                            │
 ▌ ◎ all machines         6 │ needs you now ────────────────────────────────────────────────────  4
   ● nas                  3 │ ▌ nas  / is 97% full
   ● web                  2 │ ▌      1.3 GB free of 42.1 GB · f fixes it
   ● pi                   1 │ ▏ nas  jellyfin keeps restarting
   ● vps                    │ ▏      jellyfin/jellyfin · Restarting (1) 4 seconds a… · f fixes it
                            │ ▏ web  backup.service failed
                            │ ▏      Nightly backup to the NAS · f fixes it
                            │ ▏ web  Certificate for example.com expires in 3 days
                            │ ▏      19 Dec 2026 · /etc/letsencrypt/live/example.co… · f fixes it
                            │ needs you soon ───────────────────────────────────────────────────  2
                            │ ▏ nas  12 security updates (31 in all)
                            │ ▏      openssl, libssl3, libc6, curl, libcurl4, sudo,… · f fixes it
                            │ ▏ pi   Needs a reboot
                            │ ▏      linux-image-6.6.62+rpt-rpi-v8 · up 40d · f fixes it
                            │ good to know ─────────────────────────────────────────────────────  1
                            │ ▏ pi   3 updates
                            │ ▏      raspi-firmware, rpi-eeprom, libcamera0.3 · f fixes it
  enter  details   f  fix   s  shell   i  ignore   a  add machine   r  check again   ?  help
```

You run a few machines: a homelab box, a NAS, a Raspberry Pi, a VPS or two. Each one has a disk that fills up, updates that pile up, a reboot it's waiting for, a service that quietly died, a container stuck restarting and a certificate counting down. Finding out means logging in to each one and running five commands.

rounds does that round for you. Start it and you get **one list, most urgent first**, of everything that needs you on every machine. Press `Enter` to see what a problem means and what's behind it, `f` to see the exact command that fixes it (it runs only after you press `y`), and `s` for a shell on that machine. Everything works with the mouse too: click a row to pick it, click again to open it, scroll to move, and click any key hint at the bottom.

There's nothing to set up and nothing to install on your machines:

- **Your machines are found for you:** this computer, every `Host` in `~/.ssh/config` and, if you use [Tailscale](https://tailscale.com), your machines on the tailnet. Press `a` to add any other machine by its address.
- **Nothing runs on them but a short read-only shell script**, sent over your own `ssh` each round. No agent, no daemon, no open port, no account.
- **It checks again every 5 minutes** while it's open, or whenever you press `r`.

## Install

```sh
curl -fsSL https://nakulv.com/rounds/install.sh | sh
```

The script downloads the prebuilt binary for your system (Linux or macOS, x86_64 or ARM64), checks its SHA-256 checksum and installs it to `~/.local/bin`, with no `sudo`. Set `ROUNDS_INSTALL_DIR` to put it somewhere else. You can [read the script first](install.sh).

<details>
<summary>Other ways to install</summary>

**With Cargo** (Rust 1.88+):

```sh
cargo install --locked --git https://github.com/nvrma/rounds
```

**From source:**

```sh
git clone https://github.com/nvrma/rounds && cd rounds
cargo build --release
./target/release/rounds
```

</details>

rounds needs the OpenSSH client (`ssh`), which almost every Linux and macOS system already has. The machines you check need `ssh` and a POSIX `sh`, and that's all.

## What it checks

| Check | What needs you | The fix rounds offers |
|---|---|---|
| **Disk** | a filesystem at 88% or more (95% is urgent) | clear the package cache, trim system logs and remove unused container images, on `/` and `/var` |
| **OS updates** | security updates waiting (other updates are listed as good to know); apt lists not refreshed in a week | `apt`, `dnf`, `pacman`, `apk`, `softwareupdate` or `brew upgrade` |
| **Reboot** | the machine is waiting for a reboot after an update (Debian/Ubuntu, Fedora/RHEL, or a replaced kernel) | `sudo reboot`, with a warning first |
| **Services** | failed or restarting `systemd` units, Homebrew services in error | restart the unit |
| **Containers** | Docker or Podman containers that are unhealthy, stuck restarting or stopped with an error | restart the container; `Enter` shows its last logs |
| **Certificates** | TLS certificates from Let's Encrypt, Caddy, nginx, Apache or the one served on port 443 that expire within 21 days (7 is urgent) | `certbot renew` or a Caddy reload |

It also tells you when a machine can't be checked, in plain words: offline, needs a login, ssh isn't running, or its host key changed (shown as urgent, because that can mean someone is in the middle).

rounds works on Linux (Debian, Ubuntu, Fedora, RHEL, Arch, Alpine and their relatives) and macOS, both as the computer you run it on and as the machines it checks.

## Keys

| Key | What it does |
|---|---|
| `j` `k` or `↑` `↓` | move |
| `Tab`, `h` `l` | switch between machines and problems; pick a machine to see only its problems |
| `Enter` | details: what the problem means, the fix, and what rounds sees (logs, `systemctl status`, the biggest folders…) |
| `f` | show the exact command that fixes it; it runs in your terminal only after you press `y` |
| `s` | open a shell on that machine |
| `i` | ignore a problem (press again to bring it back); `.` shows ignored ones |
| `m` | about the machine: where it came from, its system, and what rounds can and can't check there |
| `a` | add a machine |
| `x` | remove a machine you added, or hide one rounds found |
| `Esc` | close a card, or go back to all machines |
| `r` | check every machine again |
| `?`, `q` | all keys, quit |

**Mouse:** click a machine or a problem to pick it, click it again (or double-click) to open it, scroll a list or a card, and click any key hint to press it. A click outside a card closes it. Set `ROUNDS_NO_MOUSE=1` to leave the mouse to your terminal, for example to select text.

Fixes and shells run right in your terminal, so `sudo` can ask for your password and you see everything the command prints. When it's done, rounds checks that machine again.

## Getting started

1. Run `rounds`. It checks this computer at once and finds your other machines.
2. **Add a machine** that isn't in `~/.ssh/config` or Tailscale: press `a` and type its address (`pi@10.0.0.7`, `admin@nas.lan:2222`), or run `rounds add pi@10.0.0.7`.
3. **Set up access** where rounds can't log in yet:
   - **Needs a login:** press `f`. rounds creates an SSH key if you have none and copies it to the machine with `ssh-copy-id`; you type the machine's password once. Or press `s` to log in once; rounds reuses that login for 15 minutes.
   - **Host key isn't trusted yet:** press `f` to connect once, check the fingerprint and accept it.
   - **Can't see the containers:** press `f` to add your account to the `docker` group (that access is as strong as root, so only do it on machines you own). It takes effect at your next login, and rounds logs in again for you.
4. Press `m` on any machine to see what rounds checks there, and what's missing (no `openssl`, no access to Docker…).

### Managing machines

```sh
rounds add pi@10.0.0.7          # name it after the host, or give a name: rounds add pi@10.0.0.7 pi
rounds remove pi                # forget a machine you added
rounds remove old-vps           # hide a machine from ~/.ssh/config or Tailscale
rounds unhide old-vps           # show it again
rounds machines                 # every machine and where it comes from
```

Added and hidden machines are kept in `~/.config/rounds/machines`, one per line (`name address`, or `-name` to hide). You can edit it by hand.

### In cron or scripts

```sh
rounds --check
```

checks every machine once, prints what needs you, and exits `0` when nothing does, `1` for warnings and `2` for anything urgent. It only uses logins that work without a prompt (keys or `ssh-agent`).

## Security

- **Read-only until you say so.** Each round runs one fixed script that only reads. Nothing changes on a machine until you press `f`, read the exact command, and press `y`. `Enter` never runs a fix.
- **Your OpenSSH does the connecting**, so host keys are checked against `~/.ssh/known_hosts` and keys, `ssh-agent`, `ProxyJump` and `Match` work as they do in plain `ssh`. Checks run in `BatchMode`, so they can never prompt you or accept a new host key.
- **Passwords never touch rounds.** You type them into ssh's or sudo's own prompt.
- **`sudo` only when it needs no password, and only to read.** A few checks use `sudo -n` when the plain command isn't allowed: `docker ps`, reading certificates under `/etc/letsencrypt`, and `du` for the details view. If `sudo` would ask for a password, it's skipped.
- **Private connection sharing.** Logins are shared through OpenSSH control sockets in a private folder (`$XDG_RUNTIME_DIR/rounds`, mode `0700`, ownership checked), and closed when you quit.
- **Tailscale is only read.** rounds runs `tailscale status --json` and nothing else.

## Updating

Run the install command again; it replaces the binary with the latest release. To pin a version, set `ROUNDS_VERSION`, for example `ROUNDS_VERSION=v0.1.0`. To uninstall, delete `~/.local/bin/rounds` and `~/.config/rounds`.

## Configuration

rounds reads `~/.ssh/config`, including every file pulled in with `Include`, and leaves out git hosting such as `github.com`. The only file of its own is the machines list above; ignored problems are kept next to it.

| Variable | Effect |
|---|---|
| `ROUNDS_CONFIG=/path/to/config` | use another ssh config file (like `ssh -F`) |
| `ROUNDS_NO_TAILSCALE=1` | don't list machines from Tailscale |
| `ROUNDS_NO_LOCAL=1` | don't check this computer |
| `ROUNDS_IGNORE_FILE=/path` | where ignored problems are kept (default `~/.config/rounds/ignored`) |
| `ROUNDS_MACHINES_FILE=/path` | where added and hidden machines are kept (default `~/.config/rounds/machines`) |
| `ROUNDS_NO_MOUSE=1` | don't take the mouse, so your terminal can select text |

## FAQ

**How is this different from lazydocker or htop?** Those show one thing on one machine. rounds looks at all your machines at once and only shows what needs you, with the fix ready.

**Why didn't a machine from Tailscale show up?** rounds lists your own Linux and macOS machines. A machine also has to accept ssh, from its own ssh server or [Tailscale SSH](https://tailscale.com/kb/1193/tailscale-ssh).

**A check says "Needs a login".** Your key isn't accepted there, or the machine wants a password. Press `f` to set up a key (you type the password once), or `s` to log in once.

**How do I stop rounds checking a machine?** Pick it and press `x`, or run `rounds remove NAME`. A machine from `~/.ssh/config` or Tailscale is hidden, not deleted; `rounds unhide NAME` brings it back.

**Can I select text in the terminal?** Most terminals let you hold `Shift` (or `Option` on macOS) while you drag. Or start rounds with `ROUNDS_NO_MOUSE=1`.

**Does it work on Windows?** Not yet. It may work under WSL.

## License

[MIT](LICENSE) © Nakul Verma
