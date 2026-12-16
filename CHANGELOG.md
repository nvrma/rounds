# Changelog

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
