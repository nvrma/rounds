# Changelog

## 0.4.0

- **Windows.** rounds runs on Windows 10 and 11, on x86_64 and ARM64, best in Windows Terminal, and checks your Linux and macOS machines over the OpenSSH client that comes with Windows. Install it from PowerShell:
  ```powershell
  irm https://nakulv.com/rounds/install.ps1 | iex
  ```
  Two things differ on Windows. The Windows computer itself isn't in the list, because the checks are a POSIX shell script. And Windows' OpenSSH can't share a login, so each check logs in on its own: a machine needs a key or ssh-agent to be checked in the background. `f` sets up your key there, with `ssh` in PowerShell instead of `ssh-copy-id`.
- Your list of machines and what you've ignored live in `%APPDATA%\rounds` on Windows.
- Releases now include Windows downloads (`.zip`, with checksums).

## 0.3.1

- Quitting during the first round no longer brings the welcome back the next time you start rounds. Setup counts as done once you've picked your machines.

## 0.3.0

- **One queue you clear.** The machines pane is gone. Everything that needs you is one list, grouped as *needs you now*, *soon* and *good to know*. Pick a problem and it opens in place with what it means and the exact command that fixes it, so most of the time you never open a card.
- **Machines as a strip** across the top, each with its count. `Tab` and `Shift-Tab` (or `h` `l`) go through them, `1`–`9` picks one, `0` or `Esc` shows all again. Click one to see only its problems, click it again for its card.
- **A round you can finish.** The header counts what you've handled this round (*2 of 6 handled*), and *done this round* lists what went away, marked *fixed* when a fix from rounds did it. If a fix ran and the problem is still there, rounds says so.
- **`z` for later.** It hides a problem until tomorrow, then it comes back by itself. `i` still ignores it for good.
- **A first-run setup**, drawn in the terminal: a welcome with what rounds checks and what it found on this computer (ssh, your key, your ssh config, Tailscale), the machines to check with a tick for each, and the first round running live with a progress bar. `Esc` skips it, `rounds --setup` or `w` in the keys card opens it again, and `ROUNDS_NO_SETUP=1` turns it off.
- When nothing needs you, the screen says so and when the next round starts.

## 0.2.0

- **A new look.** A header with what needs you at a glance, problems grouped under *needs you now*, *needs you soon* and *good to know*, open lists instead of boxes, and key hints drawn as keys.
- **The mouse works.** Click to pick, click again or double-click to open, scroll lists and cards, and click any key hint. `ROUNDS_NO_MOUSE=1` turns it off.
- **Add and remove machines.** Press `a` (or run `rounds add user@host`) to add any machine by its address, `x` (or `rounds remove`) to remove one or hide one rounds found, `rounds unhide` and `rounds machines` to manage the list. It lives in `~/.config/rounds/machines`.
- **Set up access from rounds.** On *Needs a login*, `f` creates an SSH key if you have none and copies it over. On a new host key, `f` connects once so you can check the fingerprint. On *Can't see the containers*, `f` adds you to the `docker` group and logs in again.
- **A card for each machine** (`m`): where it came from, its system and uptime, and what rounds can and can't check there.
- The disk fix now describes exactly the commands it runs on that machine.
- Pasting an address into the add form works.

## 0.1.0

The first release.

- One list of what needs you across this computer, your ssh config's machines and your Tailscale machines, most urgent first.
- Five checks on Linux and macOS: disk space, OS updates and pending reboots, failed services, containers, and TLS certificates close to expiry.
- `Enter` explains a problem and shows what's behind it, `f` shows the exact fix and runs it after `y`, `s` opens a shell, `i` ignores a problem.
- `rounds --check` for cron and scripts, with exit codes for warnings and urgent problems.
