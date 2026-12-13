# Security

## Reporting

Report vulnerabilities or leaked credentials privately through GitHub's "Report a vulnerability" (Security tab).
Do not open a public issue.

## Rules

- No credential in the repository, in fixtures or in a bundle. `secret-scan` runs gitleaks on every push and pull request.
- Plugins read secrets only through the tting-os host (`host.secret`) for keys they declare as `"type": "secret"`.
- tting-os verifies the registry signature, the registry serial (never lower than the last one) and the SHA-256 of every
  bundle before it unpacks anything.

## Registry signing key

The registry is signed with [minisign](https://jedisct1.github.io/minisign/). One maintainer creates the key once:

```bash
minisign -G -W -p registry.pub -s registry.key   # -W: no password, the key is protected by the GitHub environment
```

1. In repository settings, create the environment `release` with "Deployment branches: main" and a required reviewer.
2. Add the environment secret `REGISTRY_MINISIGN_KEY` with the full contents of `registry.key`. Then delete `registry.key`
   from the computer; keep a copy only in the team's password manager.
3. Replace the contents of `registry/public-key.txt` with `registry.pub` and add the same key to tting-os
   (`apps/src/modules/plugins/src/keys.rs`).

Until the secret exists, the registry workflow builds `registry.json` but publishes nothing, and tting-os shows no plugins.

Rotating the key: add the new public key to tting-os next to the old one, release the app, switch the secret, then remove
the old public key in a later app release.
