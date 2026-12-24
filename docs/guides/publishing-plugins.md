---
section: guides
order: 80
label: Publish a plugin
---

# Publish a plugin to GHCR

`slopvac plugins build` packs a plugin as an OCI artifact, you sign its statement with minisign, and `slopvac plugins publish` pushes it. slopvac takes no secret key. The full rules are in [plugins.md](../contract/plugins.md) (section 8) and [threat-model.md](../contract/threat-model.md) (section 5). Write and test the plugin first: [Writing a plugin](writing-plugins.md).

## One-time setup

1. Create a minisign key pair in a directory outside the plugin tree. `plugins build .` packs every file in the plugin directory into the published layer, so a key inside it would be published. The public key's comment line holds the 16-digit key id.

   ```sh
   mkdir -p ~/.minisign && chmod 700 ~/.minisign
   minisign -G -p ~/.minisign/minisign.pub -s ~/.minisign/minisign.key
   head -1 ~/.minisign/minisign.pub    # untrusted comment: minisign public key <KEY ID>
   ```

2. Compute the fingerprint, which is not the key id. It is the SHA-256 of the 42 raw bytes of the public key, in lowercase hex:

   ```sh
   python3 -c "import sys,base64,hashlib;print(hashlib.sha256(base64.b64decode(open(sys.argv[1]).read().splitlines()[1])).hexdigest())" ~/.minisign/minisign.pub
   ```

3. Pin the key for your namespace on the registry. Publishing checks the signature against this pin:

   ```sh
   slopvac plugins pin <namespace> <fingerprint> --key ~/.minisign/minisign.pub
   ```

   The default registry is `ghcr.io`. `--registry` names another host. The namespaces `slopvac` and `core` are refused. Pinning changes the per-user trust store, not the project.

## Release

The namespace is the first path segment of the repository, normally your GitHub user or organization in lowercase.

```sh
export SOURCE_DATE_EPOCH=$(git log -1 --format=%ct HEAD)
slopvac plugins build . --to oci://ghcr.io/<namespace>/<name> --key-id <KEY ID>
minisign -S -H -s ~/.minisign/minisign.key -m target/plugin/statement.json
slopvac plugins publish . --to oci://ghcr.io/<namespace>/<name> \
  --signature target/plugin/statement.json.minisig
```

- `SOURCE_DATE_EPOCH` is required (`plugin-build-epoch-required`). It sets the `notBefore` time of the statement and makes the build reproducible: the same files, `--to`, `--key-id` and epoch give a byte-identical layout.
- `--key-id` is 16 hex digits. A key id that differs from the key that signs makes `publish` fail with `signature-invalid`.
- `--to` has no tag or digest. `publish` tags the version from the manifest and no other tag, `latest` included.
- Keep the secret key outside the plugin directory: the build packs every file under it.
- `plugins build` writes to `target/plugin/` and makes no network call.

`publish` checks the signature, the statement and the cached revocation list before it uses the network. It pushes only the bytes it checked. Registry credentials come from your Docker config or a credential helper. A refusal with `registry-write-denied` means the credentials lack write access, such as the `write:packages` scope of a GitHub token. An offline run (`--offline`, `SLOPVAC_OFFLINE=1` or `[network] offline = true`) stops with `offline-network-needed` after the checks.

A tag that already names a different artifact stops the publish (`plugin-version-exists`). Publish a new version instead. OCI has no create-only tag, so two simultaneous publishes of one version can both succeed.

## What consumers see

A consumer adds the plugin with `slopvac plugins add <id> --source oci://ghcr.io/<namespace>/<name>`. The first install exits 2 with `signature-invalid` until the consumer pins your key with `slopvac plugins pin`. Give consumers the namespace, the fingerprint and `minisign.pub` through a channel other than the registry. A code plugin also needs `slopvac plugins trust <id>`.

## Rotate or lose a key

A rotation statement signed by the old and the new key lets consumers move their pin with `slopvac plugins rotate`. A lost key cannot sign its own revocation. See threat-model.md, section 5.3.

## Release from CI

[`.github/workflows/plugin-release.yml`](../../.github/workflows/plugin-release.yml) is this repository's own pipeline. It builds, signs in a separate job that holds the key, and pushes in a job that holds only `packages: write`. Keep the signing key out of the job that runs plugin code.
