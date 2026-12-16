# Changelog

## 0.1.0

The first release.

- One list of what needs you across this computer, your ssh config's machines and your Tailscale machines, most urgent first.
- Five checks on Linux and macOS: disk space, OS updates and pending reboots, failed services, containers, and TLS certificates close to expiry.
- `Enter` explains a problem and shows what's behind it, `f` shows the exact fix and runs it after `y`, `s` opens a shell, `i` ignores a problem.
- `rounds --check` for cron and scripts, with exit codes for warnings and urgent problems.
