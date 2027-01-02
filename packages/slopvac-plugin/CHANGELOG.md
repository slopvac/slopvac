# Changelog

## [0.2.2](https://github.com/slopvac/slopvac/compare/slopvac-plugin-v0.2.1...slopvac-plugin-v0.2.2) (2027-01-02)


### Features

* **rules:** a part-of-speech condition for pattern rules ([#1942](https://github.com/slopvac/slopvac/issues/1942)) ([b2b56b1](https://github.com/slopvac/slopvac/commit/b2b56b156023b540106d009ba0240b6811465881))


### Bug Fixes

* **plugins:** contract and schema nits: homepage, API precedence, reserved names, macOS threat-model row ([#1771](https://github.com/slopvac/slopvac/issues/1771)) ([83e20c5](https://github.com/slopvac/slopvac/commit/83e20c5e688fce43c8edfff58fe56e0c347bdb2e))
* **sdk:** ship the patched crates in the SDK sdist, and build a wheel from it before merge ([#1937](https://github.com/slopvac/slopvac/issues/1937)) ([036bd77](https://github.com/slopvac/slopvac/commit/036bd772421f5fa5f23f12389678bb6e1a3f6ce1))
* **sdk:** ship third-party notices in the plugin SDK wheel and sdist ([#1939](https://github.com/slopvac/slopvac/issues/1939)) ([01a6700](https://github.com/slopvac/slopvac/commit/01a670057584f7475e5ac8b8a47c6cdef44b0cf3))


### Documentation

* **contract:** fix the docs council findings in the contract and schemas ([#1893](https://github.com/slopvac/slopvac/issues/1893)) ([3666985](https://github.com/slopvac/slopvac/commit/3666985043d3b59b795723ba48f06a4f3ef646c8))
* fix the docs council findings in the README, examples, packages, action and site ([#1892](https://github.com/slopvac/slopvac/issues/1892)) ([743a152](https://github.com/slopvac/slopvac/commit/743a1524d24752b3c5d44a9c16d3ce7b7148978d))
* fix the rc.17 docs council rows in the contract, migration guide, SECURITY.md and hooks ([#1925](https://github.com/slopvac/slopvac/issues/1925)) ([d8749c6](https://github.com/slopvac/slopvac/commit/d8749c698eef91fb0669323d85a54ee014a769b6))
* fix the rc.17 docs council rows in the README, reference and site, and deploy only released docs ([#1930](https://github.com/slopvac/slopvac/issues/1930)) ([fad39f8](https://github.com/slopvac/slopvac/commit/fad39f830ff1c3d30bb01215b65e8734b2e59419))
* name no pinned version or digest in the user docs (owner rule) ([#1899](https://github.com/slopvac/slopvac/issues/1899)) ([c6e1ca4](https://github.com/slopvac/slopvac/commit/c6e1ca4e84c87653a2ca5f04a334556fe7237f51))
* the README and plugin guides describe the released 3.0.0 ([#1835](https://github.com/slopvac/slopvac/issues/1835)) ([b2ea3ae](https://github.com/slopvac/slopvac/commit/b2ea3ae9f27e60a29f9845bd5a4398603f280375))

## [0.2.1](https://github.com/slopvac/slopvac/compare/slopvac-plugin-v0.2.0...slopvac-plugin-v0.2.1) (2026-12-25)


### Features

* **plugins:** [hooks] config, generic plugin host and route table, data-plugin trust ([#1608](https://github.com/slopvac/slopvac/issues/1608)) ([f721a09](https://github.com/slopvac/slopvac/commit/f721a09038065ab4193806ea49abe2c47bc9c7ef))
* **plugin:** the Rust driver and hook trait API for every hook kind ([#1639](https://github.com/slopvac/slopvac/issues/1639)) ([ba28d91](https://github.com/slopvac/slopvac/commit/ba28d913473eb12ea14e15fb4678a4b4e84555c7))
* **sdk:** the Python plugin SDK on PyO3 over the Rust driver ([#1641](https://github.com/slopvac/slopvac/issues/1641)) ([56ff5b5](https://github.com/slopvac/slopvac/commit/56ff5b55964077cb1e5a4bd28ddc1a63c3c4b419))


### Bug Fixes

* **plugins:** settle every protocol corpus disagreement (host fixes and contract text) ([#1620](https://github.com/slopvac/slopvac/issues/1620)) ([8522b3c](https://github.com/slopvac/slopvac/commit/8522b3ccedc490d9840f9005181edd626e4fe8cf))


### Documentation

* fix the repo's own slopvac findings across the reference and contract docs ([#1691](https://github.com/slopvac/slopvac/issues/1691)) ([4e5f2f3](https://github.com/slopvac/slopvac/commit/4e5f2f3798088ff27e6ba0dd88cb0fb103c76d0a))
* **site:** lint and judgment-review 14 of 26 site pages; rest tracked in slopvac-8l4.24.34 ([#1660](https://github.com/slopvac/slopvac/issues/1660)) ([b97bfeb](https://github.com/slopvac/slopvac/commit/b97bfebae18d1922f5c798e511c4ef50e9de78d8))

## [0.2.0](https://github.com/slopvac/slopvac/compare/slopvac-plugin-v0.1.0...slopvac-plugin-v0.2.0) (2026-12-20)


### ⚠ BREAKING CHANGES

* rename the user-facing pack surface to plugin ([#997](https://github.com/slopvac/slopvac/issues/997))
* **contract:** one slopvac plugins group, data and code kinds, reserved core and two compiled keys ([#615](https://github.com/slopvac/slopvac/issues/615))

### Features

* **contract:** one slopvac plugins group, data and code kinds, reserved core and two compiled keys ([#615](https://github.com/slopvac/slopvac/issues/615)) ([d6d9a29](https://github.com/slopvac/slopvac/commit/d6d9a2985d36539be02605abfbbd87acb14b2c7b))
* **model:** carry an optional origin kind into SARIF ([#1084](https://github.com/slopvac/slopvac/issues/1084)) ([2e1ffa0](https://github.com/slopvac/slopvac/commit/2e1ffa048040dc7a0e36566e4b5a690f32b9e22f))
* **plugin:** generated Pydantic v2 models of the protocol behind a models extra ([#942](https://github.com/slopvac/slopvac/issues/942)) ([1178161](https://github.com/slopvac/slopvac/commit/1178161800e5dd172c35fd5a5e86239bebe50c46))
* **plugins:** add the Python plugin SDK and conformance suite ([bda85fb](https://github.com/slopvac/slopvac/commit/bda85fb174dd9d06ca5a6642286b8022ab79fd7d))
* **plugins:** one shared sanitizer for plugin-origin text ([21cb2ed](https://github.com/slopvac/slopvac/commit/21cb2ed096ffdacc45f61affa6b1614f47eccf5a))
* rename the user-facing pack surface to plugin ([#997](https://github.com/slopvac/slopvac/issues/997)) ([1155e40](https://github.com/slopvac/slopvac/commit/1155e407179d1acc507a1ab01313d87689d3b716))


### Bug Fixes

* **cli:** keep the typed cause on render-failed; drop test missing_docs allows ([#1539](https://github.com/slopvac/slopvac/issues/1539)) ([0371ac1](https://github.com/slopvac/slopvac/commit/0371ac183f66fcc42ca268b3a9d775cdef9f9d2d))
* **cli:** say a trusted code plugin keeps network access under --offline ([#1348](https://github.com/slopvac/slopvac/issues/1348)) ([f24f455](https://github.com/slopvac/slopvac/commit/f24f455159bc2c1d7131e22351cf7e27be96fecc))
* **extract:** forbid U+200E, U+200F and U+061C in locators and labels ([#1316](https://github.com/slopvac/slopvac/issues/1316)) ([6994050](https://github.com/slopvac/slopvac/commit/69940504a00072e095bc1ee20ca5be3b235b7840))
* **plugin-sdk:** give the RELATIVE_PATH dot its ECMA-262 meaning ([#1400](https://github.com/slopvac/slopvac/issues/1400)) ([3964ad7](https://github.com/slopvac/slopvac/commit/3964ad78e3ce6aef1671d45de16487fc17c3f068))
* **plugins:** cap slopvac_api at u32 and bound the manifest schema to the loader ([#1223](https://github.com/slopvac/slopvac/issues/1223)) ([facb889](https://github.com/slopvac/slopvac/commit/facb889ac589cd887297cfee7dedb936a6884d9f))
* reject a trailing newline in Python copies of schema patterns ([#702](https://github.com/slopvac/slopvac/issues/702)) ([c042f8a](https://github.com/slopvac/slopvac/commit/c042f8a600741e137402e265b4a4cc99a746f21a))
* **sdk:** refuse null for 12 more optional non-null members ([#1121](https://github.com/slopvac/slopvac/issues/1121)) ([b99402c](https://github.com/slopvac/slopvac/commit/b99402c4649912c317da0f6c860cda2aae68865b))
* **sdk:** reject a trailing newline in schema-copied patterns ([c042f8a](https://github.com/slopvac/slopvac/commit/c042f8a600741e137402e265b4a4cc99a746f21a))


### Refactors

* **plugin:** read SDK patterns from the vendored schemas ([#782](https://github.com/slopvac/slopvac/issues/782)) ([4d66065](https://github.com/slopvac/slopvac/commit/4d6606571c5a0188f347e054a22e41455fe890cf))
* **schemas:** define CategoryId in common.schema.json ([#1061](https://github.com/slopvac/slopvac/issues/1061)) ([ecb16b6](https://github.com/slopvac/slopvac/commit/ecb16b6b05c7c1ad3990670344b52e9cbf9081e3))
