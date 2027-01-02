# Changelog

## 0.1.0 (2027-01-02)


### Features

* **build:** Rust 1.100.1 everywhere and drop Intel macOS ([#1651](https://github.com/slopvac/slopvac/issues/1651)) ([254c448](https://github.com/slopvac/slopvac/commit/254c44888f5c13f0f4110ea8b8ca15806148b4bf))
* **rules:** a part-of-speech condition for pattern rules ([#1942](https://github.com/slopvac/slopvac/issues/1942)) ([b2b56b1](https://github.com/slopvac/slopvac/commit/b2b56b156023b540106d009ba0240b6811465881))
* **sdk:** the Python plugin SDK on PyO3 over the Rust driver ([#1641](https://github.com/slopvac/slopvac/issues/1641)) ([56ff5b5](https://github.com/slopvac/slopvac/commit/56ff5b55964077cb1e5a4bd28ddc1a63c3c4b419))
* **sdk:** the TypeScript plugin SDK on napi-rs over the Rust driver ([#1642](https://github.com/slopvac/slopvac/issues/1642)) ([c22acf4](https://github.com/slopvac/slopvac/commit/c22acf4fdd7e1abd279fc342b4c25851e1136725))


### Bug Fixes

* **plugins:** contract and schema nits: homepage, API precedence, reserved names, macOS threat-model row ([#1771](https://github.com/slopvac/slopvac/issues/1771)) ([83e20c5](https://github.com/slopvac/slopvac/commit/83e20c5e688fce43c8edfff58fe56e0c347bdb2e))
* **plugins:** TypeScript plugins load and exit cleanly (manifest-only size cap, main-thread exit) ([#1648](https://github.com/slopvac/slopvac/issues/1648)) ([358d86e](https://github.com/slopvac/slopvac/commit/358d86e2520e18c879ed5b213f4639946e43f60d))
* **release:** latest release is always an app tag, and self update stops trusting it blindly; CI pin hygiene ([#1782](https://github.com/slopvac/slopvac/issues/1782)) ([bb5888a](https://github.com/slopvac/slopvac/commit/bb5888a5901c0ba8c4a1ab35fe4ac4c14c63d35c))


### Documentation

* **contract:** fix the docs council findings in the contract and schemas ([#1893](https://github.com/slopvac/slopvac/issues/1893)) ([3666985](https://github.com/slopvac/slopvac/commit/3666985043d3b59b795723ba48f06a4f3ef646c8))
* **contract:** R27 states how Bun 1.5 reuses its addon copy; require Bun 1.2.13 or later ([#1889](https://github.com/slopvac/slopvac/issues/1889)) ([24b70fe](https://github.com/slopvac/slopvac/commit/24b70fea4a3bef206e6be8443ae28cf300b38693))
* fix the docs council findings in the README, examples, packages, action and site ([#1892](https://github.com/slopvac/slopvac/issues/1892)) ([743a152](https://github.com/slopvac/slopvac/commit/743a1524d24752b3c5d44a9c16d3ce7b7148978d))
* fix the rc.17 docs council rows in the contract, migration guide, SECURITY.md and hooks ([#1925](https://github.com/slopvac/slopvac/issues/1925)) ([d8749c6](https://github.com/slopvac/slopvac/commit/d8749c698eef91fb0669323d85a54ee014a769b6))
* fix the rc.17 docs council rows in the README, reference and site, and deploy only released docs ([#1930](https://github.com/slopvac/slopvac/issues/1930)) ([fad39f8](https://github.com/slopvac/slopvac/commit/fad39f830ff1c3d30bb01215b65e8734b2e59419))
* name no pinned version or digest in the user docs (owner rule) ([#1899](https://github.com/slopvac/slopvac/issues/1899)) ([c6e1ca4](https://github.com/slopvac/slopvac/commit/c6e1ca4e84c87653a2ca5f04a334556fe7237f51))
* **site:** lint and judgment-review 14 of 26 site pages; rest tracked in slopvac-8l4.24.34 ([#1660](https://github.com/slopvac/slopvac/issues/1660)) ([b97bfeb](https://github.com/slopvac/slopvac/commit/b97bfebae18d1922f5c798e511c4ef50e9de78d8))
* **site:** SDK sections for Rust, Python and TypeScript, generated from rustdoc and the committed stubs ([#1655](https://github.com/slopvac/slopvac/issues/1655)) ([db4e46b](https://github.com/slopvac/slopvac/commit/db4e46b0616526400c57e9b3bc46524efd3bcc78))
* the README and plugin guides describe the released 3.0.0 ([#1835](https://github.com/slopvac/slopvac/issues/1835)) ([b2ea3ae](https://github.com/slopvac/slopvac/commit/b2ea3ae9f27e60a29f9845bd5a4398603f280375))
