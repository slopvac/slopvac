<!-- First 44 lines of actions/publish-homebrew/README.md at sjors-agentic/ci-workflows bf029d5ca3af2b2e0dd1c2a54af19fcd371dbef4 (v3.9.0), copied verbatim below this line. -->
# actions/publish-homebrew

Renders a Homebrew formula or cask from the release assets and opens a PR on the tap (design §8.4).
Homebrew gets stable releases only (§8.3), so a prerelease tag fails. The action pushes a branch and
opens a PR. The tap's default branch changes only when that PR merges.

```yaml
publish-homebrew:
  needs: [publish]  # after the release is published, on a stable tag only
  runs-on: ubuntu-latest  # GitHub-hosted: the App key stays off the pool
  permissions:
    contents: read
  steps:
    - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
      with: {persist-credentials: false, sparse-checkout: ".github packaging"}
    - name: Fetch the checksums of the published release
      env:
        GH_TOKEN: ${{ github.token }}
        TAG: ${{ github.ref_name }}
      run: gh release download "$TAG" --repo "$GITHUB_REPOSITORY" -p SHA256SUMS -D dist
    - uses: sjors-agentic/ci-workflows/actions/publish-homebrew@<sha> # vX.Y.Z
      with:
        tap: platevault/homebrew-tap
        kind: cask
        name: platevault
        template: packaging/platevault.rb.tmpl
        tag: ${{ github.ref_name }}
        app-client-id: ${{ vars.HOMEBREW_APP_CLIENT_ID }}
        app-private-key: ${{ secrets.HOMEBREW_APP_PRIVATE_KEY }}
```

`SHA256SUMS` comes from the published release. `attest` writes it after signing, so the
`final-*` artifacts do not hold it. `contents: read` is enough to download it.
Use `dist/SHA256SUMS`, or set `checksums`.

A formula that cargo-dist generated takes `kind: formula` and `formula-file: dist/<name>.rb`
instead of `template`.

## Steps

1. `render` reads the version from the tag. With a families file, it removes the family prefix.
   Without one, it removes a leading `v`. A prerelease tag fails.
   - A runner that is not GitHub-hosted Linux fails, on a dry-run too. An unknown runner fails.
   - `dry-run` must be exactly `true` or `false`. The step outputs the parsed value, and the
