# Networking (DNS) application template

Demonstrates the one networking-adjacent syscall actually exposed to
native apps today: hostname → IPv4 resolution (`0x111D`).

## Build

```sh
bash build.sh        # or: aegis build --app .
```

## Validate & package

```sh
aegis check .
aegis inspect <your-bundle>.apapplication
```

## Expected output (on-target)

```
resolve localhost -> 127.0.0.1
resolve example.com -> <address or kernel error>
note: DNS only; no socket API for GUI apps in ABI v1
```

`localhost` always resolves in-kernel. Other names depend on the
kernel's resolver and network state; failures surface as kernel errno
(negative) and are logged, not hidden.

## Known limitations (important)

- **No socket/connect/send API exists for GUI-ABI apps.** Full
  networking for apps requires kernel ABI work that does not exist yet;
  this template must not be read as "networking works".
- The NETWORK capability bit (0x08) is defined in the bundle format but
  is outside today's grantable envelope (caps ⊆ 0x07); requesting it
  will be rejected by policy.
- On a development host the syscall returns `UnsupportedHost` (see
  `purple-application-api`); DNS is never simulated.
