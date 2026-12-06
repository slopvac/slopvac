# Changelog

## [0.2.0](https://github.com/slopvac/slopvac/compare/slopvac-plugin-v0.1.0...slopvac-plugin-v0.2.0) (2026-12-06)


### ⚠ BREAKING CHANGES

* rename the user-facing pack surface to plugin ([#997](https://github.com/slopvac/slopvac/issues/997))
* **contract:** one slopvac plugins group, data and code kinds, reserved core and two compiled keys ([#615](https://github.com/slopvac/slopvac/issues/615))

### Features

* **contract:** one slopvac plugins group, data and code kinds, reserved core and two compiled keys ([#615](https://github.com/slopvac/slopvac/issues/615)) ([d6d9a29](https://github.com/slopvac/slopvac/commit/d6d9a2985d36539be02605abfbbd87acb14b2c7b))
* **plugin:** generated Pydantic v2 models of the protocol behind a models extra ([#942](https://github.com/slopvac/slopvac/issues/942)) ([1178161](https://github.com/slopvac/slopvac/commit/1178161800e5dd172c35fd5a5e86239bebe50c46))
* **plugins:** add the Python plugin SDK and conformance suite ([bda85fb](https://github.com/slopvac/slopvac/commit/bda85fb174dd9d06ca5a6642286b8022ab79fd7d))
* **plugins:** one shared sanitizer for plugin-origin text ([21cb2ed](https://github.com/slopvac/slopvac/commit/21cb2ed096ffdacc45f61affa6b1614f47eccf5a))
* rename the user-facing pack surface to plugin ([#997](https://github.com/slopvac/slopvac/issues/997)) ([1155e40](https://github.com/slopvac/slopvac/commit/1155e407179d1acc507a1ab01313d87689d3b716))


### Bug Fixes

* reject a trailing newline in Python copies of schema patterns ([#702](https://github.com/slopvac/slopvac/issues/702)) ([c042f8a](https://github.com/slopvac/slopvac/commit/c042f8a600741e137402e265b4a4cc99a746f21a))
* **sdk:** reject a trailing newline in schema-copied patterns ([c042f8a](https://github.com/slopvac/slopvac/commit/c042f8a600741e137402e265b4a4cc99a746f21a))


### Refactors

* **plugin:** read SDK patterns from the vendored schemas ([#782](https://github.com/slopvac/slopvac/issues/782)) ([4d66065](https://github.com/slopvac/slopvac/commit/4d6606571c5a0188f347e054a22e41455fe890cf))
