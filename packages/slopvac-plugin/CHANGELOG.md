# Changelog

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
