# Security policy

rounds runs commands on your machines over ssh, so security reports matter a lot here.

## Reporting a problem

Please don't open a public issue for a security problem. Email **n@nakulv.com** instead, with:

- what you found and how to reproduce it;
- the rounds version (`rounds --version`) and your system;
- what an attacker could do with it.

You'll get a reply within a few days. Once there's a fix, it ships in a new release with credit to you, if you'd like that.

## Supported versions

Only the latest release gets security fixes. To update, run the install command again:

```sh
curl -fsSL https://nakulv.com/rounds/install.sh | sh
```

## What rounds is designed to guarantee

- The checks only read. Nothing changes on a machine until you see the exact command and press `y`.
- ssh always checks host keys, and checks run in batch mode, so they can't prompt you or accept a new host key.
- rounds never reads, stores or logs a password.
- Names from Tailscale or your ssh config are strictly checked before they reach an ssh command line.

A way around any of these is a security problem worth reporting.
