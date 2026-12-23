<div align="center">

# rounds

**One terminal screen for everything you run: what needs you, across all your machines, with the fix one key away.**

[![CI](https://github.com/nvrma/rounds/actions/workflows/ci.yml/badge.svg)](https://github.com/nvrma/rounds/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/nvrma/rounds?sort=semver)](https://github.com/nvrma/rounds/releases)
[![Platforms](https://img.shields.io/badge/runs_on-Linux%20·%20macOS%20·%20Windows-555)](#install)
[![Downloads](https://img.shields.io/github/downloads/nvrma/rounds/total?color=555)](https://github.com/nvrma/rounds/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**[Website & docs](https://nakulv.com/rounds/)** · [Install](#install) · [What it checks](#what-it-checks) · [Releases](https://github.com/nvrma/rounds/releases) · [Release notes](https://nakulv.com/rounds/releases/)

<img src="docs/screens/tour.svg" alt="A short loop through rounds: the first-run welcome, picking which machines to check, the queue of what needs you across four machines, a failed caddy service opened with its fix, its details with the last log lines, and the fix waiting for a yes." width="880">

<sub>The app itself, drawn from four made-up machines: a NAS, a web server, a Raspberry Pi and a VPS.</sub>

</div>

<br>

```sh
curl -fsSL https://nakulv.com/rounds/install.sh | sh      # macOS and Linux
irm https://nakulv.com/rounds/install.ps1 | iex           # Windows, in PowerShell
```

You run a few machines: a homelab box, a NAS, a Raspberry Pi, a VPS or two. Each one has a disk that fills up, updates that pile up, a reboot it's waiting for, a service that quietly died, a container stuck restarting and a certificate counting down. Finding out means logging in to each one and running five commands.

rounds does that round for you. Start it and you get **one queue, most urgent first**, of everything that needs you on every machine, and you clear it like a checklist. Pick a problem and it opens right there: what it means, and the exact command that fixes it. Press `f` and then `y` to run that command, `z` to put it off until tomorrow, or `i` to ignore it for good. The header counts your round as you go (*2 of 6 handled*), and whatever went away shows under *done this round*. Everything works with the mouse too: click a machine to see only its problems, click a problem to open it, and click any key hint.

The first time you run it, rounds opens with a short setup: what it checks and what it found on this computer, the machines to check (untick any you don't want), and your first round, live.

There's nothing to set up and nothing to install on your machines:

- **Your machines are found for you:** this computer, every `Host` in `~/.ssh/config` and, if you use [Tailscale](https://tailscale.com), your machines on the tailnet. Press `a` to add any other machine by its address.
- **Nothing runs on them but a short read-only shell script**, sent over your own `ssh` each round. No agent, no daemon, no open port, no account.
- **It checks again every 5 minutes** while it's open, or whenever you press `r`.

<table>
<tr>
<td width="50%"><img src="docs/screens/details.svg" alt="The details of a failed caddy service: what it means, the fix, and its last log lines"></td>
<td width="50%"><img src="docs/screens/machine.svg" alt="The card for the nas machine: where it came from, its system, and what rounds can check there"></td>
</tr>
<tr>
<td align="center"><sub><kbd>enter</kbd> shows what rounds sees: logs, status, the biggest folders</sub></td>
<td align="center"><sub><kbd>m</kbd> shows a machine: its system, and what can and can't be checked</sub></td>
</tr>
<tr>
<td><img src="docs/screens/fix.svg" alt="A fix waiting for a yes: the exact command rounds will run on web"></td>
<td><img src="docs/screens/setup-machines.svg" alt="The setup step that lists the machines rounds found, to untick any"></td>
</tr>
<tr>
<td align="center"><sub><kbd>f</kbd> shows the exact command, and runs it only after <kbd>y</kbd></sub></td>
<td align="center"><sub>A short first-run setup finds your machines for you</sub></td>
</tr>
</table>

## Install

**macOS and Linux:**

```sh
curl -fsSL https://nakulv.com/rounds/install.sh | sh
```

**Windows 10 and 11** (in PowerShell):

```powershell
irm https://nakulv.com/rounds/install.ps1 | iex
```

The scripts download the prebuilt binary for your system (Linux, macOS or Windows, x86_64 or ARM64), check its SHA-256 checksum and install it for you only, with no `sudo` or administrator: to `~/.local/bin`, or on Windows to `%LOCALAPPDATA%\Programs\rounds`, which is added to your PATH. Set `ROUNDS_INSTALL_DIR` to put it somewhere else. You can read [install.sh](install.sh) or [install.ps1](install.ps1) first.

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

rounds needs the OpenSSH client (`ssh`), which almost every Linux and macOS system already has, and Windows 10 and 11 too (if `ssh` isn't found, add **OpenSSH Client** in Settings › System › Optional features). The machines you check need `ssh` and a POSIX `sh`, and that's all.

## What it checks

| Check | What needs you | The fix rounds offers |
|---|---|---|
| **Disk** | a filesystem at 88% or more (95% is urgent) | clear the package cache, trim system logs and remove unused container images, on `/` and `/var` |
| **OS updates** | security updates waiting (other updates are listed as good to know); apt lists not refreshed in a week | `apt`, `dnf`, `pacman`, `apk`, `softwareupdate` or `brew upgrade` |
| **Reboot** | the machine is waiting for a reboot after an update (Debian/Ubuntu, Fedora/RHEL, or a newer kernel than the one running) | `sudo reboot`, with a warning first |
| **Services** | failed or restarting `systemd` units, Homebrew services in error | restart the unit |
| **Containers** | Docker or Podman containers that are unhealthy, stuck restarting or stopped with an error | restart the container; `Enter` shows its last logs |
| **Certificates** | TLS certificates from Let's Encrypt, Caddy, nginx, Apache or the one served on port 443 that expire within 21 days (7 is urgent) | `certbot renew` or a Caddy reload |

It also tells you when a machine can't be checked, in plain words: offline, needs a login, ssh isn't running, or its host key changed (shown as urgent, because that can mean someone is in the middle).

rounds works on Linux (Debian, Ubuntu, Fedora, RHEL, Arch, Alpine and their relatives) and macOS, both as the computer you run it on and as the machines it checks.

## Keys

| Key | What it does |
|---|---|
| `j` `k` or `↑` `↓` | pick a problem; it opens with what it means and the command that fixes it |
| `Tab` `Shift-Tab`, `h` `l` | next or previous machine; `1`–`9` picks one, `0` or `Esc` shows all again |
| `Enter` | details: what rounds sees there (logs, `systemctl status`, the biggest folders…) |
| `f` | fix it: shows the exact command and runs it in your terminal only after you press `y` |
| `z` | later: hide the problem until tomorrow |
| `i` | ignore the problem for good (press again to bring it back); `.` shows what you set aside |
| `s` | open a shell on that machine |
| `m` | about the machine: where it came from, its system, and what rounds can and can't check there |
| `a` | add a machine |
| `x` | remove the machine shown if you added it, or hide one rounds found |
| `r` | check every machine again |
| `?`, `q` | all keys, quit; `w` in the keys card opens the setup again |

**Mouse:** click a machine in the strip at the top to see only its problems (click it again for its card), click a problem to open it, click it again (or double-click) for its details, scroll a list or a card, and click any key hint to press it. A click outside a card closes it. Set `ROUNDS_NO_MOUSE=1` to leave the mouse to your terminal, for example to select text.

Fixes and shells run right in your terminal, so `sudo` can ask for your password and you see everything the command prints. Where you log in as root, or the machine has `doas` instead, the fix is written for that. When it's done, rounds checks that machine again.

## Getting started

1. Run `rounds`. The first time, a short setup shows what rounds found on this computer (ssh, your key, your ssh config, Tailscale), lists the machines it will check so you can untick any, and runs your first round while you watch. `Esc` skips it; `rounds --setup` brings it back.
2. **Add a machine** that isn't in `~/.ssh/config` or Tailscale: press `a` and type its address (`pi@10.0.0.7`, `admin@nas.lan:2222`), or run `rounds add pi@10.0.0.7`.
3. **Set up access** where rounds can't log in yet:
   - **Needs a login:** press `f`. rounds creates an SSH key if you have none and copies it to the machine with `ssh-copy-id` (on Windows, with `ssh` in PowerShell); you type the machine's password once. Or press `s` to log in once; rounds reuses that login for 15 minutes (not on Windows, whose OpenSSH can't share a login).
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

Added and hidden machines are kept in `~/.config/rounds/machines` (`%APPDATA%\rounds\machines` on Windows), one per line (`name address`, or `-name` to hide). You can edit it by hand.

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
- **Private connection sharing.** Logins are shared through OpenSSH control sockets in a private folder (`$XDG_RUNTIME_DIR/rounds`, or `rounds-<uid>` in the temp folder; mode `0700`, ownership checked), and closed when you quit. Windows' OpenSSH has no control sockets, so there each check logs in on its own, still in `BatchMode`.
- **Tailscale is only read.** rounds runs `tailscale status --json` and nothing else.

## Updating

Run the install command again; it replaces the binary with the latest release. On Windows, run the PowerShell command again. To pin a version, set `ROUNDS_VERSION`, for example `ROUNDS_VERSION=v0.4.0`. To uninstall, delete `~/.local/bin/rounds` and `~/.config/rounds` (on Windows, `%LOCALAPPDATA%\Programs\rounds` and `%APPDATA%\rounds`).

## Configuration

rounds reads `~/.ssh/config`, including every file pulled in with `Include`, and leaves out git hosting such as `github.com`. The only file of its own is the machines list above; ignored problems are kept next to it.

| Variable | Effect |
|---|---|
| `ROUNDS_CONFIG=/path/to/config` | use another ssh config file (like `ssh -F`) |
| `ROUNDS_NO_TAILSCALE=1` | don't list machines from Tailscale |
| `ROUNDS_NO_LOCAL=1` | don't check this computer |
| `ROUNDS_IGNORE_FILE=/path` | where ignored and put-off problems are kept (default `~/.config/rounds/ignored`) |
| `ROUNDS_MACHINES_FILE=/path` | where added and hidden machines are kept (default `~/.config/rounds/machines`) |
| `ROUNDS_NO_MOUSE=1` | don't take the mouse, so your terminal can select text |
| `ROUNDS_NO_SETUP=1` | never open the first-run setup |

## FAQ

**How is this different from lazydocker or htop?** Those show one thing on one machine. rounds looks at all your machines at once and only shows what needs you, with the fix ready.

**Why didn't a machine from Tailscale show up?** rounds lists your own Linux and macOS machines. A machine also has to accept ssh, from its own ssh server or [Tailscale SSH](https://tailscale.com/kb/1193/tailscale-ssh).

**A check says "Needs a login".** Your key isn't accepted there, or the machine wants a password. Press `f` to set up a key (you type the password once), or `s` to log in once.

**How do I stop rounds checking a machine?** Pick it and press `x`, or run `rounds remove NAME`. A machine from `~/.ssh/config` or Tailscale is hidden, not deleted; `rounds unhide NAME` brings it back.

**Can I select text in the terminal?** Most terminals let you hold `Shift` (or `Option` on macOS) while you drag. Or start rounds with `ROUNDS_NO_MOUSE=1`.

**Does it work on Windows?** Yes, since 0.4.0, on Windows 10 and 11, best in Windows Terminal. rounds checks your Linux and macOS machines from Windows over ssh. Two things differ: the Windows computer itself isn't checked, because the checks are a POSIX shell script, and Windows' OpenSSH can't share a login, so a machine needs a key or ssh-agent to be checked in the background (`f` sets up your key). rounds also works inside WSL like on Linux.

## Contributing

Bug reports, ideas and pull requests are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md). Security problems go by email, as [SECURITY.md](SECURITY.md) says.

## More terminal tools

rounds is one of three small, fast terminal apps that work the same way: one screen, mouse and keyboard, your terminal's own colours, on Linux, macOS and Windows.

| | |
|---|---|
| **[drawer](https://github.com/nvrma/drawer)** | Your SSH machines, a live shell and their files on one screen. |
| **rounds** | What needs you across all your machines, with the fix one key away. |
| **[remold](https://github.com/nvrma/remold)** | Convert and shrink any file, without touching the original. |

## License

[MIT](LICENSE) © Nakul Verma
