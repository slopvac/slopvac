# Signature test vector

A fixed vector for `tests/sign.rs`. Nothing in it comes from the code under test.

- `minisign.pub` and the two signatures come from the `minisign` 0.12 command line
  (`minisign -G -W`, `minisign -S`, and `minisign -S -l` for the legacy format).
  `minisign -V` verifies both signatures with `minisign.pub`.
- `statement.json` was written by Python
  (`json.dumps(..., sort_keys=True, separators=(",", ":"))`), with layer digests from
  `hashlib.sha256` over `{}` (config) and `rules` (the one layer).
- Key id `37A318160944A523` is bytes 2 to 10 of the base64-decoded key, reversed, as hex.
- Fingerprint `e0a6a274617b57019ca719aec15c62032fcc621762e337ae44c31fe7c1187a6c` is
  `hashlib.sha256` over the 42 raw key bytes.
- `statement.minisig` signs the prehashed format (`ED`). `statement.legacy.minisig`
  signs the same bytes in the legacy format (`Ed`), which the verifier must refuse.
