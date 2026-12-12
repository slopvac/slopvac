# Changelog

## [0.2.0](https://github.com/slopvac/slopvac/compare/slopvac-plugin-v0.1.0...slopvac-plugin-v0.2.0) (2026-12-12)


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

* reject a trailing newline in Python copies of schema patterns ([#702](https://github.com/slopvac/slopvac/issues/702)) ([c042f8a](https://github.com/slopvac/slopvac/commit/c042f8a600741e137402e265b4a4cc99a746f21a))
* **sdk:** refuse null for 12 more optional non-null members ([#1121](https://github.com/slopvac/slopvac/issues/1121)) ([b99402c](https://github.com/slopvac/slopvac/commit/b99402c4649912c317da0f6c860cda2aae68865b))
* **sdk:** reject a trailing newline in schema-copied patterns ([c042f8a](https://github.com/slopvac/slopvac/commit/c042f8a600741e137402e265b4a4cc99a746f21a))


### Refactors

* **plugin:** read SDK patterns from the vendored schemas ([#782](https://github.com/slopvac/slopvac/issues/782)) ([4d66065](https://github.com/slopvac/slopvac/commit/4d6606571c5a0188f347e054a22e41455fe890cf))
* **schemas:** define CategoryId in common.schema.json ([#1061](https://github.com/slopvac/slopvac/issues/1061)) ([ecb16b6](https://github.com/slopvac/slopvac/commit/ecb16b6b05c7c1ad3990670344b52e9cbf9081e3))
