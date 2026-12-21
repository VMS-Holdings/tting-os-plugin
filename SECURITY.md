# Security

## Reporting

Report vulnerabilities or leaked credentials privately through GitHub's "Report a vulnerability" (Security tab).
Do not open a public issue.

## Rules

- No credential in the repository, in fixtures or in a bundle. `secret-scan` runs gitleaks on every push and pull request.
- Plugins read secrets only through the tting-task-manager host (`host.secret`) for keys they declare as `"type": "secret"`.
- tting-task-manager verifies the registry signature, the registry serial (never lower than the last one) and the SHA-256 of every
  bundle before it unpacks anything.

## Registry signing key

The registry is signed with [minisign](https://jedisct1.github.io/minisign/) (Ed25519 key, the format of minisign 0.x). The key pair
was created once with:

```bash
minisign -G -E -W -p .keys/registry.pub -s .keys/registry.key   # -E: Ed25519, -W: no password
```

- The secret key is the `release` environment secret `REGISTRY_MINISIGN_KEY` (deployment branches: `main`).
- The maintainer keeps a local copy in `.keys/`, which is git-ignored. Never commit it.
- `registry/public-key.txt` holds the public key; tting-task-manager embeds the same key (`apps/src/modules/plugins/src/keys.rs`).

Rotating the key: add the new public key to tting-task-manager next to the old one, release the app, switch the secret, then remove
the old public key in a later app release.
