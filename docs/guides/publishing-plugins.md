---
section: guides
order: 80
label: Publish a plugin
---

# Publish a plugin to GHCR

Publishing makes your plugin available for other projects to install from a registry, with a signature that lets them check it came from you. The process has three parts: `slopvac plugins build` packs the plugin as an OCI artifact, you sign its statement with minisign, and `slopvac plugins publish` pushes it to the registry. Slopvac never takes your secret key, so the signing step runs in minisign alone. The full rules are in [plugins.md](../contract/plugins.md) (section 8) and [threat-model.md](../contract/threat-model.md) (section 5). Write and test the plugin before you publish it, as [Writing a plugin](writing-plugins.md) describes.

## One-time setup

You prepare a signing key and register it once. After that, every release reuses it.

1. Create a minisign key pair in a directory outside the plugin tree. `plugins build .` packs the files of the plugin directory into the published layer, except names that start with a dot and the top-level `target/`. A key under any other name inside that directory would be published with the plugin. The comment line of the public key holds the 16-digit key id, which the build step needs later.

   ```sh
   mkdir -p ~/.minisign && chmod 700 ~/.minisign
   minisign -G -p ~/.minisign/minisign.pub -s ~/.minisign/minisign.key
   head -1 ~/.minisign/minisign.pub    # untrusted comment: minisign public key <KEY ID>
   ```

2. Compute the fingerprint of the public key. The fingerprint is not the key id: it is the SHA-256 of the 42 raw bytes of the public key, written in lowercase hex. This command prints it:

   ```sh
   python3 -c "import sys,base64,hashlib;print(hashlib.sha256(base64.b64decode(open(sys.argv[1]).read().splitlines()[1])).hexdigest())" ~/.minisign/minisign.pub
   ```

3. Pin the key for your namespace on the registry. Publishing checks the signature against this pin, so a release signed with any other key fails:

   ```sh
   slopvac plugins pin <namespace> <fingerprint> --key ~/.minisign/minisign.pub
   ```

   The default registry is `ghcr.io`, and `--registry` names another host. Slopvac refuses the namespaces `slopvac` and `core`. Pinning changes your per-user trust store, not the project, so it does not create a file to commit.

## Release

Each release builds the artifact, signs it and publishes it. The commands need your namespace, which is the first path segment of the repository. On GHCR it is normally your GitHub user or organization name, in lowercase.

```sh
export SOURCE_DATE_EPOCH=$(git log -1 --format=%ct HEAD)
slopvac plugins build . --to oci://ghcr.io/<namespace>/<name> --key-id <KEY ID>
minisign -S -H -s ~/.minisign/minisign.key -m target/plugin/statement.json
slopvac plugins publish . --to oci://ghcr.io/<namespace>/<name> \
  --signature target/plugin/statement.json.minisig
```

The commands depend on these rules:

- `SOURCE_DATE_EPOCH` is required, and the build fails with `plugin-build-epoch-required` without it. It sets the `notBefore` time of the statement and makes the build reproducible: the same files, `--to`, `--key-id` and epoch give a byte-identical layout.
- `--key-id` takes 16 hex digits. When the key id differs from the key that signs the statement, `publish` fails with `signature-invalid`.
- `--to` takes no tag or digest. `publish` tags the artifact with the version from the manifest and with no other tag, `latest` included.
- Keep the secret key outside the plugin directory, because the build packs the files under it. It passes over names that start with a dot and the top-level `target/`, and it refuses with `plugin-input-excluded` when the manifest selects a file there.
- `plugins build` writes to `target/plugin/` and makes no network call.

Before `publish` uses the network, it checks the signature, the statement and the cached revocation list, and it then pushes only the bytes it checked. It reads registry credentials from your Docker config or a credential helper. A refusal with `registry-write-denied` means that those credentials lack write access, for example a GitHub token without the `write:packages` scope. An offline run (`--offline`, `SLOPVAC_OFFLINE=1` or `[network] offline = true`) runs the checks and then stops with `offline-network-needed`, so you can check a release without pushing it.

`publish` checks the tag before it uploads anything. When the tag already names a different artifact, the publish stops with `plugin-version-exists`, and you publish a new version instead. OCI has no create-only tag, so this check is best effort: two publishes of the same version that run at the same time can both find the tag absent, and both succeed. The registry then keeps the later artifact under that tag.

## What consumers see

A consumer pins your publisher key with `slopvac plugins pin`, installs the plugin with `slopvac plugins add <id> --source oci://ghcr.io/<namespace>/<name>`, authorizes it and then lints. Without the pin, the install exits 2 with `signature-invalid`. Give consumers the namespace, the fingerprint and `minisign.pub` through a channel other than the registry, so that someone who controls the registry cannot also replace the key. A pin lets the install verify your signature, and it grants no trust. A data plugin needs authorization before it loads, and a code plugin before it starts: `slopvac plugins trust <id>` on the consumer's machine, or the matching hash in `SLOPVAC_TRUST`, which needs no local record.

Registries and package pages show a description and a source link for a published plugin. A publish to `ghcr.io/slopvac/` uses fixed values for both. A publish to any other destination takes them from the optional `package_description` and `package_source` keys of `slopvac-plugin.toml`, and leaves out an annotation whose key is not set. `package_description` is one line of at most 300 characters. `package_source` is an `https` URL of at most 512 characters. `slopvac plugins build` refuses a value that breaks a limit. The [plugins contract](../contract/plugins.md) states the full rules.

## Rotate or lose a key

You can replace a key without breaking consumers, as long as you still hold the old one. A rotation statement signed by both the old and the new key lets consumers move their pin with `slopvac plugins rotate`. A lost key cannot sign its own revocation, so keep a backup of the secret key. Section 5.3 of threat-model.md covers both cases.

## Release from CI

You can also release from a CI pipeline. [`.github/workflows/plugin-release.yml`](../../.github/workflows/plugin-release.yml) is this repository's own pipeline, and you can use it as a model. It builds the artifact, signs it in a separate job that holds the key, and pushes it from a job that holds only `packages: write`. Keep the signing key out of any job that runs plugin code, so that the plugin cannot read it.
