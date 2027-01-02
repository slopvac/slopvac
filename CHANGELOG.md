# Changelog

## [3.0.0-rc.19](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.18...rc/v3.0.0-rc.19) (2027-01-02)


### Features

* **rules:** restore superficial-ing-analysis and add trailing-participle-clause ([#1960](https://github.com/slopvac/slopvac/issues/1960)) ([dfed66f](https://github.com/slopvac/slopvac/commit/dfed66f828d4c0374dcda8aa5d9e399de5e9da24))


### Bug Fixes

* **release:** require a smoke-tested candidate for stable PyPI publish ([#1953](https://github.com/slopvac/slopvac/issues/1953)) ([f8265bd](https://github.com/slopvac/slopvac/commit/f8265bde2dcb21e6c463807d368b12088e7ebabf))
* **rules:** conditional messages for instruction-not-imperative and unclear-antecedent ([#1957](https://github.com/slopvac/slopvac/issues/1957)) ([ebd67b1](https://github.com/slopvac/slopvac/commit/ebd67b150c35defdb85a208a47e60b7e60c0ead7))


### Documentation

* correct the trust, plugin and security contract text found by the docs council ([#1952](https://github.com/slopvac/slopvac/issues/1952)) ([ada5313](https://github.com/slopvac/slopvac/commit/ada531307ef9fb024ff2901d1db49a83c19e6e67))
* fix the docs-council findings in the guides and README ([#1951](https://github.com/slopvac/slopvac/issues/1951)) ([9e4d6a0](https://github.com/slopvac/slopvac/commit/9e4d6a0eb3680f11a3e21f5766545921045f9a61))
* **release:** make the release runbooks match the workflows ([#1949](https://github.com/slopvac/slopvac/issues/1949)) ([65d9544](https://github.com/slopvac/slopvac/commit/65d95444e38616e29574969411b31b16596febb5))
* **release:** say the immutable ruleset covers the SDK tags ([c0c5bea](https://github.com/slopvac/slopvac/commit/c0c5bea86cc1061aea6115805826af93ff9c8e39))
* **release:** SDK release tags are immutable ([#1955](https://github.com/slopvac/slopvac/issues/1955)) ([c0c5bea](https://github.com/slopvac/slopvac/commit/c0c5bea86cc1061aea6115805826af93ff9c8e39))
* **rules:** fix the docs-council findings on the rule reference pages ([#1956](https://github.com/slopvac/slopvac/issues/1956)) ([be2fb03](https://github.com/slopvac/slopvac/commit/be2fb03e7cf2e86059dbdb93ab229dc38bd7f583))

## [3.0.0-rc.18](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.17...rc/v3.0.0-rc.18) (2027-01-02)


### Features

* **rules:** a part-of-speech condition for pattern rules ([#1942](https://github.com/slopvac/slopvac/issues/1942)) ([ba38388](https://github.com/slopvac/slopvac/commit/ba383882e6dc9652e572f28cbf47e38eef0e8d64))
* **rules:** five pattern rules read part-of-speech tags ([#1948](https://github.com/slopvac/slopvac/issues/1948)) ([5b7e7e1](https://github.com/slopvac/slopvac/commit/5b7e7e158115e308bd2337aad0d9244344706674))
* **rules:** move four pattern rules and meta-narration onto part-of-speech tags ([#1945](https://github.com/slopvac/slopvac/issues/1945)) ([8d02df9](https://github.com/slopvac/slopvac/commit/8d02df9905f760f202da379903fe59caf186417e))
* **rules:** move noun-stack, list and adjective metrics onto part-of-speech tags ([#1944](https://github.com/slopvac/slopvac/issues/1944)) ([dcb941d](https://github.com/slopvac/slopvac/commit/dcb941d9320a1eba33295bb28eed88953724fd8e))
* **scripts:** record and compare rule baselines between releases ([#1947](https://github.com/slopvac/slopvac/issues/1947)) ([ec16c4e](https://github.com/slopvac/slopvac/commit/ec16c4e07ef4f1ab962b3fae5dcb338c8ab7672f))


### Bug Fixes

* **cli:** a nested config's reporter refusal names that config ([#1932](https://github.com/slopvac/slopvac/issues/1932)) ([09d510a](https://github.com/slopvac/slopvac/commit/09d510a672115fd2d6ac7180c418b04cf2f13fc3))
* **cli:** print paths inside the project relative to its root ([#1929](https://github.com/slopvac/slopvac/issues/1929)) ([43036ab](https://github.com/slopvac/slopvac/commit/43036ab9d9fcac610a8085ab84777a8a4a482029))
* **docs-site:** pass axe on the built site, repair the API links, and check one page per layout in CI ([#1933](https://github.com/slopvac/slopvac/issues/1933)) ([29c545b](https://github.com/slopvac/slopvac/commit/29c545b1d6d3529b23d6e4c4f68710de688cbf02))
* name the nested config that holds a refusal in a plugin reporter run ([09d510a](https://github.com/slopvac/slopvac/commit/09d510a672115fd2d6ac7180c418b04cf2f13fc3))
* **pcre2:** make case-insensitive matching linear in the interpreter ([#1943](https://github.com/slopvac/slopvac/issues/1943)) ([1304544](https://github.com/slopvac/slopvac/commit/1304544cdd36de9d98bd3a4b07febe77a8670dc6))
* **plugins:** apply allowed words and genre styles for plugin packs, and send the document path to granted hooks ([#1938](https://github.com/slopvac/slopvac/issues/1938)) ([45d8582](https://github.com/slopvac/slopvac/commit/45d858281afc1ca448e02b898a9adf8c1f3e0460))
* rc.18 message and contract findings ([#1936](https://github.com/slopvac/slopvac/issues/1936)) ([960d92d](https://github.com/slopvac/slopvac/commit/960d92de72ab83d4bc364aba69e50f3eedcc1d80))
* **release:** ship generated third-party notices and the model licence in the wheel and archives ([#1935](https://github.com/slopvac/slopvac/issues/1935)) ([38b3f14](https://github.com/slopvac/slopvac/commit/38b3f14c0f7d39ef035be2b912bc10bf82d864b9))
* report an edited managed-Python plugin as untrusted, and name the nested config that holds a refusal ([#1927](https://github.com/slopvac/slopvac/issues/1927)) ([c7c4b72](https://github.com/slopvac/slopvac/commit/c7c4b72f693664b2f9d489bfcd73c0025f2369d0))
* **rst:** refuse a converter whose link chain passes through a project ([#1928](https://github.com/slopvac/slopvac/issues/1928)) ([d04a002](https://github.com/slopvac/slopvac/commit/d04a0023c07d011daf3c528f7f4f76f08a0e67b3))
* **rules:** say why an over-long allowed-words placeholder pattern fails ([#1940](https://github.com/slopvac/slopvac/issues/1940)) ([2b1aaa0](https://github.com/slopvac/slopvac/commit/2b1aaa0f45bd29d616d98f643e3e2e40c711c1f4))
* **sdk:** ship the patched crates in the SDK sdist, and build a wheel from it before merge ([#1937](https://github.com/slopvac/slopvac/issues/1937)) ([036bd77](https://github.com/slopvac/slopvac/commit/036bd772421f5fa5f23f12389678bb6e1a3f6ce1))
* **sdk:** ship third-party notices in the plugin SDK wheel and sdist ([#1939](https://github.com/slopvac/slopvac/issues/1939)) ([01a6700](https://github.com/slopvac/slopvac/commit/01a670057584f7475e5ac8b8a47c6cdef44b0cf3))


### Documentation

* **contract:** cite the test that proves the plugin-tampered boundary ([#1926](https://github.com/slopvac/slopvac/issues/1926)) ([63f8dc7](https://github.com/slopvac/slopvac/commit/63f8dc7d7fd0d89ff0ef4adc49a0d4b71b904be0))
* **contract:** cite the test that proves the plugin-tampered boundary (slopvac-8l4.23.253) ([63f8dc7](https://github.com/slopvac/slopvac/commit/63f8dc7d7fd0d89ff0ef4adc49a0d4b71b904be0))
* fix the rc.17 docs council findings in guides, CI docs, examples and action.yml (bundle B) ([#1923](https://github.com/slopvac/slopvac/issues/1923)) ([bc2eae8](https://github.com/slopvac/slopvac/commit/bc2eae8e08fd8f17fe698d8b7c4a0f2a0fe3f33c))
* fix the rc.17 docs council rows in the contract, migration guide, SECURITY.md and hooks ([#1925](https://github.com/slopvac/slopvac/issues/1925)) ([d8749c6](https://github.com/slopvac/slopvac/commit/d8749c698eef91fb0669323d85a54ee014a769b6))
* fix the rc.17 docs council rows in the README, reference and site, and deploy only released docs ([#1930](https://github.com/slopvac/slopvac/issues/1930)) ([fad39f8](https://github.com/slopvac/slopvac/commit/fad39f830ff1c3d30bb01215b65e8734b2e59419))
* **reference:** show the part of speech that tagged metrics read ([#1946](https://github.com/slopvac/slopvac/issues/1946)) ([e0342c9](https://github.com/slopvac/slopvac/commit/e0342c99b6b3657d3c97956ba8fdf7d05ae43706))

## [3.0.0-rc.17](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.16...rc/v3.0.0-rc.17) (2026-12-31)


### Features

* **rules:** add core:ai-tells-structure.negative-guarantee-nothing ('&lt;verb&gt;s nothing') ([#1905](https://github.com/slopvac/slopvac/issues/1905)) ([0878d1c](https://github.com/slopvac/slopvac/commit/0878d1cfae4bf73e6b631d25d2f01862b84b8b44))
* **rules:** add core:ai-tells-structure.only-verb-restriction for 'only &lt;verb&gt;s' ([#1909](https://github.com/slopvac/slopvac/issues/1909)) ([8d5cb93](https://github.com/slopvac/slopvac/commit/8d5cb93aa55f320d74662b5e5627c95a778bd5ce))
* **rules:** pattern_per_1000_words, blanket-universal-density and [rule_thresholds] ([#1908](https://github.com/slopvac/slopvac/issues/1908)) ([b99538c](https://github.com/slopvac/slopvac/commit/b99538cb0e85a0f089f7dd201a47197f68ba6ee8))
* **rules:** report "no longer" before a verb in a which or that clause ([#1907](https://github.com/slopvac/slopvac/issues/1907)) ([0d17586](https://github.com/slopvac/slopvac/commit/0d17586cdbcdcf0863242e137bf0c12428dbed5c))


### Bug Fixes

* **cases:** never pass or skip a rule case silently (rc.17 coverage findings) ([#1916](https://github.com/slopvac/slopvac/issues/1916)) ([19e3b6a](https://github.com/slopvac/slopvac/commit/19e3b6a33590e20fbb3a48c2c35c4e0f2e2b1eb9))
* **cli:** show the severities lint applies when there is no config, in rules and explain ([#1890](https://github.com/slopvac/slopvac/issues/1890)) ([59419ee](https://github.com/slopvac/slopvac/commit/59419eef6a19a73070bbb36bf2bf303170bc6067))
* **cli:** the CLI findings of the GA walkthrough (validate, terms, comment-mode casing) ([#1894](https://github.com/slopvac/slopvac/issues/1894)) ([9aa6c1d](https://github.com/slopvac/slopvac/commit/9aa6c1d2f4680ee2e6e788aa89e34740a827e1c6))
* **context:** no-longer-change follows history-narration by genre ([#1911](https://github.com/slopvac/slopvac/issues/1911)) ([7af76ec](https://github.com/slopvac/slopvac/commit/7af76ec42af7c8f7c3ca53388dcbb44865ecda02))
* **plugins:** close the publisher-key pinning gaps of the [#839](https://github.com/slopvac/slopvac/issues/839) review ([#1897](https://github.com/slopvac/slopvac/issues/1897)) ([7dc7758](https://github.com/slopvac/slopvac/commit/7dc7758dd2d71497f8cc220beed6728b70c439e3))
* **plugins:** record code-plugin trust under the held pins, and make unlocked recording test-only ([#1913](https://github.com/slopvac/slopvac/issues/1913)) ([f66ff1f](https://github.com/slopvac/slopvac/commit/f66ff1f30ece5b7f0c87fb540227392512847170))
* **plugins:** show the key id, pin command and listed fingerprint on a first-use refusal ([#1900](https://github.com/slopvac/slopvac/issues/1900)) ([f3f850f](https://github.com/slopvac/slopvac/commit/f3f850ffa57a431cb3e8c3313013f109f8286ad8))
* **plugins:** the plugin CLI findings of the GA walkthrough (listing limits, write and revocation errors, plugins new) ([#1902](https://github.com/slopvac/slopvac/issues/1902)) ([afc2004](https://github.com/slopvac/slopvac/commit/afc200436bf981918f3a9c727b81fb815e2a3192))
* stop naming the removed --profile option, and build the docs site for the files it embeds ([#1895](https://github.com/slopvac/slopvac/issues/1895)) ([820476b](https://github.com/slopvac/slopvac/commit/820476bcf68510716cea9dd2dad3bfcebab6a890))
* stop naming the shell installer in user-visible text, and accept the nightly corpus spans ([#1901](https://github.com/slopvac/slopvac/issues/1901)) ([1a22311](https://github.com/slopvac/slopvac/commit/1a22311debd9e072a0549eba8f279310d21571e1))


### Documentation

* **contract:** fix the docs council findings in the contract and schemas ([#1893](https://github.com/slopvac/slopvac/issues/1893)) ([3666985](https://github.com/slopvac/slopvac/commit/3666985043d3b59b795723ba48f06a4f3ef646c8))
* **contract:** R27 states how Bun 1.5 reuses its addon copy; require Bun 1.2.13 or later ([#1889](https://github.com/slopvac/slopvac/issues/1889)) ([24b70fe](https://github.com/slopvac/slopvac/commit/24b70fea4a3bef206e6be8443ae28cf300b38693))
* fix the docs council findings in the guides, CI docs and site routes ([#1896](https://github.com/slopvac/slopvac/issues/1896)) ([d9e3e40](https://github.com/slopvac/slopvac/commit/d9e3e405f76b70b88f9ee1f109a609be6c3468e3))
* fix the docs council findings in the README, examples, packages, action and site ([#1892](https://github.com/slopvac/slopvac/issues/1892)) ([743a152](https://github.com/slopvac/slopvac/commit/743a1524d24752b3c5d44a9c16d3ce7b7148978d))
* fix the rc.17 docs pre-pass findings ([#1914](https://github.com/slopvac/slopvac/issues/1914)) ([1762c3d](https://github.com/slopvac/slopvac/commit/1762c3dae283fea87bc3a892f990295b98685580))
* **journeys:** show the rc.17 claim rules and rule_thresholds, and install the released slopvac ([#1912](https://github.com/slopvac/slopvac/issues/1912)) ([c1fe337](https://github.com/slopvac/slopvac/commit/c1fe337b6609936cecaa9dcfd24ab56cb64b8da5))
* name no pinned version or digest in the user docs (owner rule) ([#1899](https://github.com/slopvac/slopvac/issues/1899)) ([c6e1ca4](https://github.com/slopvac/slopvac/commit/c6e1ca4e84c87653a2ca5f04a334556fe7237f51))
* ship 3.0.0 without the shell installer (owner-approved) ([#1898](https://github.com/slopvac/slopvac/issues/1898)) ([2a23caf](https://github.com/slopvac/slopvac/commit/2a23caf7cc944dee08b8485556fdf8218bbf1791))
* state each '&lt;verb&gt;s nothing' guarantee as the scope its test checks ([#1903](https://github.com/slopvac/slopvac/issues/1903)) ([f070ea5](https://github.com/slopvac/slopvac/commit/f070ea5699ac89fd3d7d04e0680a3f64ccc4854d))

## [3.0.0-rc.16](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.15...rc/v3.0.0-rc.16) (2026-12-30)


### Bug Fixes

* **ci:** grant the release gate caller actions: read so a tag's publish run starts ([#1878](https://github.com/slopvac/slopvac/issues/1878)) ([8bdeece](https://github.com/slopvac/slopvac/commit/8bdeece7a508e56d819b6df9a7a64f3f3854bb25))

## [3.0.0-rc.15](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.14...rc/v3.0.0-rc.15) (2026-12-30)


### Features

* **plugins:** publisher-supplied OCI description and source for third-party destinations ([#1858](https://github.com/slopvac/slopvac/issues/1858)) ([f6c97a5](https://github.com/slopvac/slopvac/commit/f6c97a53da14d06fd3c204c452f5ccf5cb64e18b))
* **release:** smoke-test candidate artifacts, record GA evidence, and fail a release whose docs pin a prerelease ([#1843](https://github.com/slopvac/slopvac/issues/1843)) ([edbd3d2](https://github.com/slopvac/slopvac/commit/edbd3d2233e9f2dd4fed9e8436dd4ed5887479d8))
* **terms:** refuse patterns in the terms commands as lint does; one run-wide pattern byte budget ([#1869](https://github.com/slopvac/slopvac/issues/1869)) ([27418ef](https://github.com/slopvac/slopvac/commit/27418ef59be5f368f34fb47ae31fcc917d21c256))
* **terms:** regex term patterns with a per-document PCRE2 work budget ([#1846](https://github.com/slopvac/slopvac/issues/1846)) ([0c9a2d2](https://github.com/slopvac/slopvac/commit/0c9a2d2d71a9351839d0c4b26d9f9d0f47a7b37a))


### Bug Fixes

* **engine,lint:** skip a rejected config's documents before reading them, and apply exclude to --stdin-filename ([#1832](https://github.com/slopvac/slopvac/issues/1832)) ([37bf28d](https://github.com/slopvac/slopvac/commit/37bf28dde7e66b0f3392a4280ba6590d29c120a0))
* **init:** check every harness before writing anything ([#1848](https://github.com/slopvac/slopvac/issues/1848)) ([78c610a](https://github.com/slopvac/slopvac/commit/78c610a2f02978af84d644b631cf27e5b7f099f9))
* **lint:** one notice for an excluded directory; report a shared renamed key once per run ([#1840](https://github.com/slopvac/slopvac/issues/1840)) ([c57e321](https://github.com/slopvac/slopvac/commit/c57e321eaa30aa91c39aa4afe7de70db7372be0b))
* **parse:** take markdown-rs[#207](https://github.com/slopvac/slopvac/issues/207) and [#219](https://github.com/slopvac/slopvac/issues/219) in the vendored parser ([#1866](https://github.com/slopvac/slopvac/issues/1866)) ([b8b11b0](https://github.com/slopvac/slopvac/commit/b8b11b06508483903d4e292d0e7edbb8cac9d577))
* **parse:** vendor markdown 1.0.0 with the MDX and setext crash fixes ([#1853](https://github.com/slopvac/slopvac/issues/1853)) ([124e505](https://github.com/slopvac/slopvac/commit/124e50509f0e8c13a4c6f67b5bb51d59e961bc16))
* **perf:** kill a hung bench subprocess's process group at a deadline ([772d50a](https://github.com/slopvac/slopvac/commit/772d50a457b1de48c0a3cadbca37011012877ca9))
* **plugins:** a huge protocolVersion is unsupported, not invalid; check the deadline before sorting ([#1850](https://github.com/slopvac/slopvac/issues/1850)) ([967ddda](https://github.com/slopvac/slopvac/commit/967ddda001f431f136d2d0504889aca2f3adc865))
* **plugins:** extract, seal and remove store trees through directory handles ([#1859](https://github.com/slopvac/slopvac/issues/1859)) ([f4c21f7](https://github.com/slopvac/slopvac/commit/f4c21f7b12b31f96d3fbd8fe875ab4d76f395c36))
* **plugins:** first-party plugin pages show a description and source; restructure engineering.md ([#1845](https://github.com/slopvac/slopvac/issues/1845)) ([2926954](https://github.com/slopvac/slopvac/commit/29269549174a0544be46ff63ac0737cba6adc951))
* **plugins:** plugins add installs the tree its check staged ([#1855](https://github.com/slopvac/slopvac/issues/1855)) ([229c942](https://github.com/slopvac/slopvac/commit/229c9422307c397a2039ae430cf353fd185a11f8))
* **plugins:** the exit timer covers the plugin's own exit, not the host's cleanup ([#1849](https://github.com/slopvac/slopvac/issues/1849)) ([add5fe2](https://github.com/slopvac/slopvac/commit/add5fe24b0a030cab0fd298d603951ae97d86629))
* **rules:** contrastive-inversion frames and related rule false results ([#1839](https://github.com/slopvac/slopvac/issues/1839)) ([cf7c1d4](https://github.com/slopvac/slopvac/commit/cf7c1d41404810f2a1c689ae15039c0c97ae14f8))
* **rules:** narrow false positives in cataphoric lead-ins, bracketed hedges and negative inventories ([#1847](https://github.com/slopvac/slopvac/issues/1847)) ([160584b](https://github.com/slopvac/slopvac/commit/160584b4cb250c514cb1293a971b2f1b06398380))
* **rules:** prerelease version ids and version-only parentheses read as named objects ([#1841](https://github.com/slopvac/slopvac/issues/1841)) ([ddc2b74](https://github.com/slopvac/slopvac/commit/ddc2b74511ba63fb27f7e815243812b3f7982751))
* **rules:** rc.15 rule bundle: recall, genre tags and Rust doc comment fixes ([#1862](https://github.com/slopvac/slopvac/issues/1862)) ([b9d7fad](https://github.com/slopvac/slopvac/commit/b9d7fad544aa89bb87648ff4896a72c28badd143))
* **rules:** withhold the core fixes that change what a sentence says ([#1831](https://github.com/slopvac/slopvac/issues/1831)) ([a40fbf3](https://github.com/slopvac/slopvac/commit/a40fbf306276a381293c36cb0597c3fc46983621))
* **rules:** withhold the or-newer rewrite and compound-preposition swaps; add prerelease-reference ([#1867](https://github.com/slopvac/slopvac/issues/1867)) ([3decd3a](https://github.com/slopvac/slopvac/commit/3decd3a568c37311be4759ddb7cca514fb3cd664))
* sync names the kind of a failed tool step; a README with a Changelog heading stays consumer ([#1860](https://github.com/slopvac/slopvac/issues/1860)) ([441ef22](https://github.com/slopvac/slopvac/commit/441ef226ebaee180c0901762a6a0a77491ba44a1))


### Performance

* **engine:** remove four O(line)-per-match steps ([#1834](https://github.com/slopvac/slopvac/issues/1834)) ([8d16e70](https://github.com/slopvac/slopvac/commit/8d16e705e47af6b5b5541e86229a4678023d72b7))
* **rules:** compile the core rules once per purpose and share them ([#1863](https://github.com/slopvac/slopvac/issues/1863)) ([070e5d9](https://github.com/slopvac/slopvac/commit/070e5d95be77f537f3089326eb444246b4fa4bfb))
* **text:** skip collapsing passes that cannot match and scan whole texts on the PCRE2 JIT ([#1868](https://github.com/slopvac/slopvac/issues/1868)) ([abe0485](https://github.com/slopvac/slopvac/commit/abe048513f181792083777f53313d845d7cb8ccd))


### Refactors

* rename internal pack identifiers to plugin ([#1872](https://github.com/slopvac/slopvac/issues/1872)) ([c5dc87e](https://github.com/slopvac/slopvac/commit/c5dc87e2e8d2ded3fc31cac9be8052ce53ddfce7))


### Documentation

* **journeys:** J01 and J02 use the merged rule id core:prose-inflation.slop-lexicon ([#1851](https://github.com/slopvac/slopvac/issues/1851)) ([91e2fa2](https://github.com/slopvac/slopvac/commit/91e2fa24888013ba3cf06caa1cb66deb3bc27b68))
* **journeys:** J02, J09, J15, J17 and J19 match the shipped behaviour ([#1864](https://github.com/slopvac/slopvac/issues/1864)) ([b98bdfb](https://github.com/slopvac/slopvac/commit/b98bdfbf37d98ad81fd94c5f7ddba37b493e4961))
* pre-pass fixes for the directory notice, --stdin-filename help and shared-config renames ([#1856](https://github.com/slopvac/slopvac/issues/1856)) ([2ce47d2](https://github.com/slopvac/slopvac/commit/2ce47d219d475eb49b8bfbe855d3abfc2debc7c1))
* rc.15 cut-sweep fixes for the guides, journeys and landing rule counts ([#1874](https://github.com/slopvac/slopvac/issues/1874)) ([2dd69fc](https://github.com/slopvac/slopvac/commit/2dd69fcced4ea100ecab9a886dc4592c516436a8))
* **site:** publish the validation-plugins guide per SDK language ([#1865](https://github.com/slopvac/slopvac/issues/1865)) ([4d820e4](https://github.com/slopvac/slopvac/commit/4d820e4554ea90c08f02f62c35f223f414691faf))
* the README and plugin guides describe the released 3.0.0 ([#1835](https://github.com/slopvac/slopvac/issues/1835)) ([b2ea3ae](https://github.com/slopvac/slopvac/commit/b2ea3ae9f27e60a29f9845bd5a4398603f280375))

## [3.0.0-rc.14](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.13...rc/v3.0.0-rc.14) (2026-12-29)


### Bug Fixes

* rc.13 code fixes to status, migrate blockers, the Rust frontmatter budget and the LSP re-read ([#1827](https://github.com/slopvac/slopvac/issues/1827)) ([c6c0c21](https://github.com/slopvac/slopvac/commit/c6c0c2144ca99bd83ef05f3f2dbf118da1126268))
* **rules,engine:** level-up and public-identifier false results from rc.13 ([#1822](https://github.com/slopvac/slopvac/issues/1822)) ([2ef8e4e](https://github.com/slopvac/slopvac/commit/2ef8e4e97e9498e9b9c51538838ba60820edc41b))

## [3.0.0-rc.13](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.12...rc/v3.0.0-rc.13) (2026-12-29)


### Features

* **comments:** read Rust as rustc_lexer does, for lint; fixes stay off ([#1813](https://github.com/slopvac/slopvac/issues/1813)) ([a7c7e24](https://github.com/slopvac/slopvac/commit/a7c7e247f7a1d157fb3af930ee0de0ad1376b3ce))
* **config:** per-file config slice 4b: hooks, formats, reporter, network and fixer protection per config ([#1751](https://github.com/slopvac/slopvac/issues/1751)) ([b2f4886](https://github.com/slopvac/slopvac/commit/b2f4886280a5d365fca5928035adf2d550b9c35f))
* **config:** per-file config slice 5: stdin, review and terms follow their file's config ([#1796](https://github.com/slopvac/slopvac/issues/1796)) ([3df3c24](https://github.com/slopvac/slopvac/commit/3df3c24306456dafa139b0698af53e77a454febb))
* **config:** per-file mode: a nested config's mode applies to its own files ([#1797](https://github.com/slopvac/slopvac/issues/1797)) ([05704e4](https://github.com/slopvac/slopvac/commit/05704e4bb82ec5e980a1817aa4cf13c54ab662b2))
* **config:** visible default excludes with a pruned walk, and nested configs use the root's plugins ([#1746](https://github.com/slopvac/slopvac/issues/1746)) ([59584f5](https://github.com/slopvac/slopvac/commit/59584f5e96d17d9598837688113ffb66ccbe6809))
* **doctor:** name causes, list reviewers and the revocation list, agree with lint on budgets and paths ([#1766](https://github.com/slopvac/slopvac/issues/1766)) ([53859f3](https://github.com/slopvac/slopvac/commit/53859f3a2a8ee5a3444c4586ecb99ff1b1544760))
* **fix:** lint --fix edits Go comments, behind the boundary guards ([#1760](https://github.com/slopvac/slopvac/issues/1760)) ([2221624](https://github.com/slopvac/slopvac/commit/2221624996af2da104ac9bd9e0beed67f336b615))
* **genres:** a decision-record genre for ADRs ([#1739](https://github.com/slopvac/slopvac/issues/1739)) ([16fb11d](https://github.com/slopvac/slopvac/commit/16fb11d78ca0bae124ea1f30fd29a859d03a41de))
* **lsp:** per-file config slice 6, a bounded catalogue cache per config ([#1786](https://github.com/slopvac/slopvac/issues/1786)) ([481076c](https://github.com/slopvac/slopvac/commit/481076c7fe1ea6b462f81e386df54404fc9d8bd7))
* **migrate:** --format json; ci: tier the Rust tests by the challenge verdicts; fix the weekly pin check ([#1769](https://github.com/slopvac/slopvac/issues/1769)) ([426d64a](https://github.com/slopvac/slopvac/commit/426d64a16cf9e19e142f66029b9a7df159a9c520))
* **plugins:** an env allow-list for code plugins, and sweep empty lockless run copies ([#1777](https://github.com/slopvac/slopvac/issues/1777)) ([c9a96bf](https://github.com/slopvac/slopvac/commit/c9a96bf5c5f05c1e634a0945cfd32c692e0b79d5))
* **rules:** flag superseded-document references and more history phrasing in a doc body ([#1726](https://github.com/slopvac/slopvac/issues/1726)) ([24f5b44](https://github.com/slopvac/slopvac/commit/24f5b442531c2f2c8b8a5a17b42aa11ff1f64cb2))
* **rules:** merge rules 43, 31 and 125 into their survivors and ship the diagram rules on ([#1763](https://github.com/slopvac/slopvac/issues/1763)) ([0d4409d](https://github.com/slopvac/slopvac/commit/0d4409da6c2e7067ab7c6c81fd9a485e420855df))
* **rules:** owner rule text for rules 128 to 243 ([#1737](https://github.com/slopvac/slopvac/issues/1737)) ([b0d412d](https://github.com/slopvac/slopvac/commit/b0d412d71c97a7d499f02d25594e3450df99ee98))
* **rules:** remove rule 134, spelling.locale-variant ([#1773](https://github.com/slopvac/slopvac/issues/1773)) ([52cb7de](https://github.com/slopvac/slopvac/commit/52cb7de769d821b610365918f7109cc805187406))


### Bug Fixes

* **accuracy:** re-record the baseline after [#1749](https://github.com/slopvac/slopvac/issues/1749) moved the self-reference human findings ([8e331b1](https://github.com/slopvac/slopvac/commit/8e331b12f30f461ab48cb8f9e02504ecddc2b405))
* **accuracy:** re-record the baseline after the rule PRs since 23658a8ab ([#1784](https://github.com/slopvac/slopvac/issues/1784)) ([8e331b1](https://github.com/slopvac/slopvac/commit/8e331b12f30f461ab48cb8f9e02504ecddc2b405))
* **agents:** deep-project removal, Codex override naming, claims tokenizing, rc.13 init fixtures ([#1754](https://github.com/slopvac/slopvac/issues/1754)) ([fd807ee](https://github.com/slopvac/slopvac/commit/fd807ee3e61105080645d06478c065896b4b4605))
* **ci:** aqua registry cached, macOS dead-code gate, and plugins start after a binary is replaced ([#1785](https://github.com/slopvac/slopvac/issues/1785)) ([1f2b3ce](https://github.com/slopvac/slopvac/commit/1f2b3ce998d69bc4eecba661f50c1a66a6b229d9))
* **cli:** name the plugin in the untrusted hint, refuse unknown rule categories, and document output budgets ([#1752](https://github.com/slopvac/slopvac/issues/1752)) ([a54dd33](https://github.com/slopvac/slopvac/commit/a54dd3397917a0c5f18378f378bebf36ef95bcd8))
* **cli:** one-line config notices, relative explain-config paths above the cwd, and excluded inputs said out loud ([#1758](https://github.com/slopvac/slopvac/issues/1758)) ([be964fb](https://github.com/slopvac/slopvac/commit/be964fb5c6208353d33a303e1d39079848e3ea4a))
* config level spellings from one type, checked locator arithmetic, case-alias limit documented ([#1779](https://github.com/slopvac/slopvac/issues/1779)) ([6ba5fff](https://github.com/slopvac/slopvac/commit/6ba5fffa6a41bd3aa0841211a847cc2032cd178d))
* **config:** per-file config follow-ups ([#1815](https://github.com/slopvac/slopvac/issues/1815)) ([7810f27](https://github.com/slopvac/slopvac/commit/7810f27c543e979579aaa5d895e5c7ea748e9626))
* **diagrams:** br-opener conversion, chart parts read, thresholds guide, adapter routing ([#1778](https://github.com/slopvac/slopvac/issues/1778)) ([ea86d7f](https://github.com/slopvac/slopvac/commit/ea86d7f7bccfb5a82b9714fca5aa4c6c057b7273))
* **doctor:** check the plugin-hosts limit for routes, and an update line that holds when checks are off ([#1794](https://github.com/slopvac/slopvac/issues/1794)) ([9c8629c](https://github.com/slopvac/slopvac/commit/9c8629c422f1edf6ee12c720419b21046dbe5f34))
* **fs:** read macOS ACLs through the open descriptor ([#1761](https://github.com/slopvac/slopvac/issues/1761)) ([7b92ccd](https://github.com/slopvac/slopvac/commit/7b92ccde1fb897dddd7cc8a1cdc78a8acdfac16a))
* **genres:** refuse enum map forms, classify like lint, split quoted spans like the count ([#1768](https://github.com/slopvac/slopvac/issues/1768)) ([4bd3580](https://github.com/slopvac/slopvac/commit/4bd3580c7f8a255d81e1512517b4fd4ecce39469))
* **hooks:** read renamed rule ids in [[hooks.fixers]] rules; journeys after the rule merges ([#1825](https://github.com/slopvac/slopvac/issues/1825)) ([46d2a89](https://github.com/slopvac/slopvac/commit/46d2a8997630ef8a3797b028a7217a25bb3f3d21))
* **lint:** spacing ignores masked comments, stable fix-failed I/O reasons, stricter golden deltas ([#1783](https://github.com/slopvac/slopvac/issues/1783)) ([9dc92ad](https://github.com/slopvac/slopvac/commit/9dc92ad42fb4ee76fea8ed288752cf8a3a424316))
* **lint:** the built-in excludes apply to a named file when no config exists ([#1818](https://github.com/slopvac/slopvac/issues/1818)) ([3b30fb1](https://github.com/slopvac/slopvac/commit/3b30fb148e6112bf0f2904eca20585acef934ea6))
* **lsp:** exit after shutdown while the client stopped reading stdout ([#1800](https://github.com/slopvac/slopvac/issues/1800)) ([962fffd](https://github.com/slopvac/slopvac/commit/962fffdf09e7fac1b110d5b6c4fac214a3579593))
* **lsp:** watch revocation, floors and retargeted trust links; never use stale plugin state ([#1805](https://github.com/slopvac/slopvac/issues/1805)) ([78cbde0](https://github.com/slopvac/slopvac/commit/78cbde041e8ea23e7d60fb375b7b2fea14b982cc))
* **migrate:** contain parser panics, and apply excludes from configs above the migration root ([#1740](https://github.com/slopvac/slopvac/issues/1740)) ([b2e91c3](https://github.com/slopvac/slopvac/commit/b2e91c376a2eff9d3f46acd80c28a8e5791e2865))
* narrow rule 78 ing uses after light verbs, correct the diagrams prime topic and the ([0d4409d](https://github.com/slopvac/slopvac/commit/0d4409da6c2e7067ab7c6c81fd9a485e420855df))
* **plugins:** contract and schema nits: homepage, API precedence, reserved names, macOS threat-model row ([#1771](https://github.com/slopvac/slopvac/issues/1771)) ([83e20c5](https://github.com/slopvac/slopvac/commit/83e20c5e688fce43c8edfff58fe56e0c347bdb2e))
* **plugins:** nested env warnings survive a refusal and print once ([#1803](https://github.com/slopvac/slopvac/issues/1803)) ([3f2f579](https://github.com/slopvac/slopvac/commit/3f2f57905aa5c2a15f507005d0cfdac85b0ac76d))
* **plugins:** path-directory plugins are used in place, not content-locked ([#1776](https://github.com/slopvac/slopvac/issues/1776)) ([75a06dd](https://github.com/slopvac/slopvac/commit/75a06dd794e0205f0d08b4348819e3c40e2e1f2e))
* **plugins:** print the SLOPVAC_TRUST hash of an in-place path data plugin; journey text fixes ([#1820](https://github.com/slopvac/slopvac/issues/1820)) ([5a4a73d](https://github.com/slopvac/slopvac/commit/5a4a73d905be17e2b50bfb43e5eccfa40a91bd3d))
* **process:** every child spawn takes the shared fork fence ([#1734](https://github.com/slopvac/slopvac/issues/1734)) ([ff7d876](https://github.com/slopvac/slopvac/commit/ff7d876426423525d5479d4fe7a80859a73e936a))
* **release:** a green-nightly cut gate, nightly failure issues, SDK releases published, stale accuracy baselines fail ([#1738](https://github.com/slopvac/slopvac/issues/1738)) ([a3a324a](https://github.com/slopvac/slopvac/commit/a3a324ad01d3aec9a7815ee3e5df40967e07fd9d))
* **release:** installed-binary budgets drop wall-clock ceilings and add an output size budget ([#1793](https://github.com/slopvac/slopvac/issues/1793)) ([73a94b5](https://github.com/slopvac/slopvac/commit/73a94b5d039b758dbc4778e4e36ee67bb7b8cfe2))
* **release:** latest release is always an app tag, and self update stops trusting it blindly; CI pin hygiene ([#1782](https://github.com/slopvac/slopvac/issues/1782)) ([bb5888a](https://github.com/slopvac/slopvac/commit/bb5888a5901c0ba8c4a1ab35fe4ac4c14c63d35c))
* report and release nits, and the fuzz crate checked in PR CI ([#1774](https://github.com/slopvac/slopvac/issues/1774)) ([c043468](https://github.com/slopvac/slopvac/commit/c043468ec826bcf9f7858d38f3c943658f415d2c))
* **report:** messages lose the doubled space, and JSON findings carry help_url ([#1788](https://github.com/slopvac/slopvac/issues/1788)) ([dc92a33](https://github.com/slopvac/slopvac/commit/dc92a3347e61a5af38a823256e6cd649f1bf34bf))
* **report:** text output leads with the verdict and counts, metric findings carry their unit span, binary documents count dashes ([#1791](https://github.com/slopvac/slopvac/issues/1791)) ([53dd825](https://github.com/slopvac/slopvac/commit/53dd82576d78383a9c3f0a564f40742525c243e5))
* **rules,diagrams:** drop two false-friend pairs and word rule 195 as recurring label words (slopvac-sc49) ([#1753](https://github.com/slopvac/slopvac/issues/1753)) ([4f844f9](https://github.com/slopvac/slopvac/commit/4f844f9085bc134144c6c3b0d055db60cbcf3e21))
* **rules:** eight dogfood false positives (A) ([#1749](https://github.com/slopvac/slopvac/issues/1749)) ([4bfa87c](https://github.com/slopvac/slopvac/commit/4bfa87c4128a89b682b3a2ba44e153d6712f7874))
* **rules:** eight dogfood false positives (B), and no doubled space at a hard break ([#1750](https://github.com/slopvac/slopvac/issues/1750)) ([a6730ec](https://github.com/slopvac/slopvac/commit/a6730ec8dc58d96e829373cb0953ab95c83ffe92))
* **rules:** gerund headings skip listed topics, table pointers aren't directional, and bare-noun contrast frames ([#1792](https://github.com/slopvac/slopvac/issues/1792)) ([01625b3](https://github.com/slopvac/slopvac/commit/01625b3dfb6ff66c51deb3054ec0c50db53b5da6))
* **rules:** nominalized-verb skips 'take precedence'; raise the comments output budget ([#1824](https://github.com/slopvac/slopvac/issues/1824)) ([b49f82b](https://github.com/slopvac/slopvac/commit/b49f82b9334f25055217ce0d7a1323ebf309e3bf))
* **rules:** reword the content-shape category description ([#1806](https://github.com/slopvac/slopvac/issues/1806)) ([bc9816d](https://github.com/slopvac/slopvac/commit/bc9816d99ff48183c5c4e9e0360e5b0bfa78ef53))
* **rules:** reword the content-shape category description to 'rationale the reader did not request' ([bc9816d](https://github.com/slopvac/slopvac/commit/bc9816d99ff48183c5c4e9e0360e5b0bfa78ef53))
* **rules:** rule 54 allows one ', then' join, and rejected-alternative skips a named version ([#1816](https://github.com/slopvac/slopvac/issues/1816)) ([d38606b](https://github.com/slopvac/slopvac/commit/d38606b05146d90c46397a0dabc34dbf35876581))
* **rules:** versions keeps plurals and leaves 'older or newer than' comparisons alone ([#1781](https://github.com/slopvac/slopvac/issues/1781)) ([e6488cd](https://github.com/slopvac/slopvac/commit/e6488cd4d2306219c3ffb8624253006532591b58))
* **terms:** read exactly the approved source; doctor and config hint follow-ups ([#1804](https://github.com/slopvac/slopvac/issues/1804)) ([8eb9b02](https://github.com/slopvac/slopvac/commit/8eb9b021f795035a7280e5db9526477c0ae92d23))
* **tests:** fork-fence tests run on their own fences, and the prose gate builds in its own target dir ([#1780](https://github.com/slopvac/slopvac/issues/1780)) ([882cd1f](https://github.com/slopvac/slopvac/commit/882cd1f0fa031db709ffbfcac8eb3c1a9f3c998f))


### Refactors

* **contract:** the contract crates on the coding standards, and registry hosts on key pins ([#1755](https://github.com/slopvac/slopvac/issues/1755)) ([c67a618](https://github.com/slopvac/slopvac/commit/c67a618b2379c4e9047b6df7ee65e1ed16b88f6f))
* **deps:** workspace dependency and JSON policy, and audit fixes ([#1765](https://github.com/slopvac/slopvac/issues/1765)) ([e54ebb3](https://github.com/slopvac/slopvac/commit/e54ebb39858056e4c3c26280ec5f27894891fdc7))
* **messages:** move the remaining context, rules and migrate literals into the message registry ([#1759](https://github.com/slopvac/slopvac/issues/1759)) ([539bcdb](https://github.com/slopvac/slopvac/commit/539bcdb52d1e4edba8f743dd5a3fcccc2e9f983a))
* **plugins:** drop the unproducible changed-after-trust state, and small plugin tidy-ups ([#1775](https://github.com/slopvac/slopvac/issues/1775)) ([64cbb71](https://github.com/slopvac/slopvac/commit/64cbb710259152a56511b68c6f6fe4e49cd3db5b))
* run mode through LintRequest, CLI errors through catalog entries, a clearer uv-not-found message ([#1743](https://github.com/slopvac/slopvac/issues/1743)) ([70f8d6f](https://github.com/slopvac/slopvac/commit/70f8d6f9073ae7c42ac059274577b6761c6f7d77))


### Documentation

* **contract:** the compat matrix describes setup ownership by marker ([#1810](https://github.com/slopvac/slopvac/issues/1810)) ([1bc07b1](https://github.com/slopvac/slopvac/commit/1bc07b16f10447b438f58e589289bcd60d6c8b18))
* fix the rc.12 sweep findings in docs and journeys ([#1801](https://github.com/slopvac/slopvac/issues/1801)) ([f0e3caa](https://github.com/slopvac/slopvac/commit/f0e3caa72f5b71f7a02459dd86ce3569655e62c0))
* journeys follow the 3.0 config decisions, and engineering.md gets sections ([#1745](https://github.com/slopvac/slopvac/issues/1745)) ([9e7b9a2](https://github.com/slopvac/slopvac/commit/9e7b9a23e939611a288052c233da0f5c35079676))
* migrate guide review fixes, output budget, --explain-config paths, plugins trust id ([#1811](https://github.com/slopvac/slopvac/issues/1811)) ([c435703](https://github.com/slopvac/slopvac/commit/c435703288a4a4b1eced9eb6a8d1ff6f0d4589a7))
* path-plugin trust, doctor's report and migrate --format json in the guides ([#1817](https://github.com/slopvac/slopvac/issues/1817)) ([f3a4bb0](https://github.com/slopvac/slopvac/commit/f3a4bb09a3e8b504717a1ea6acb7e6a90a23db69))
* **release:** a plugin Release-As footer on a root path retargets the candidate ([#1826](https://github.com/slopvac/slopvac/issues/1826)) ([a9644b6](https://github.com/slopvac/slopvac/commit/a9644b6dce3f90e7cbb575edf28a62370cc009e5))
* **site:** an API index, a configuration guide, a generated plugins table and a wrapping quick-start input ([#1741](https://github.com/slopvac/slopvac/issues/1741)) ([f95e451](https://github.com/slopvac/slopvac/commit/f95e45165649e29dd876e60520425b60b53c73b4))
* **terms:** note that 0.1.0 was tagged but never published ([#1757](https://github.com/slopvac/slopvac/issues/1757)) ([574720a](https://github.com/slopvac/slopvac/commit/574720a98a0a6e0ba9c9246a13ecc3b045f2f5e8))

## [3.0.0-rc.12](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.11...rc/v3.0.0-rc.12) (2026-12-25)


### Features

* **config:** per-file config slice 4a, launch pin, one output budget per run, plugin-hosts limit ([#1724](https://github.com/slopvac/slopvac/issues/1724)) ([f300df6](https://github.com/slopvac/slopvac/commit/f300df6ed51b8a5e173e85e8616492c4b7d9e81d))
* **rules:** the owner-reviewed what, why, message, fix and examples for rules 1 to 127 ([#1723](https://github.com/slopvac/slopvac/issues/1723)) ([56bb3dc](https://github.com/slopvac/slopvac/commit/56bb3dcf111b81b2928b86b66e6c404bf566e8c8))


### Bug Fixes

* **ci:** the rc.11 publish fixes, combined (managed-python uv, arm conformance, macOS tests, insta tier) ([#1735](https://github.com/slopvac/slopvac/issues/1735)) ([3ee5118](https://github.com/slopvac/slopvac/commit/3ee5118024ec4b66106e5654f24083c09f22c6e3))
* **config:** init leaves profile unset, root excludes reach everywhere, relative parent paths, terms skip hyphenated names ([#1731](https://github.com/slopvac/slopvac/issues/1731)) ([025fe9b](https://github.com/slopvac/slopvac/commit/025fe9bd5aeb99a1a1d60d001561510c7bcb058d))
* **evals:** the accuracy harness applies genre levels like lint ([#1729](https://github.com/slopvac/slopvac/issues/1729)) ([e8927e3](https://github.com/slopvac/slopvac/commit/e8927e3e9a9de3b81dafe27478106331207dcc77))
* **release:** build only the slopvac package in the dist archives ([#1727](https://github.com/slopvac/slopvac/issues/1727)) ([668ba9b](https://github.com/slopvac/slopvac/commit/668ba9bd05946e0eabd198cd1bffe10b4f1e794b))

## [3.0.0-rc.11](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.10...rc/v3.0.0-rc.11) (2026-12-25)


### Features

* **build:** Rust 1.100.1 everywhere and drop Intel macOS ([#1651](https://github.com/slopvac/slopvac/issues/1651)) ([254c448](https://github.com/slopvac/slopvac/commit/254c44888f5c13f0f4110ea8b8ca15806148b4bf))
* **config:** a file under no config gets the core defaults, whatever the working directory ([#1694](https://github.com/slopvac/slopvac/issues/1694)) ([558e1e2](https://github.com/slopvac/slopvac/commit/558e1e2a0bdf9c3ef2a3527103e1543f7077f0fb))
* **config:** a notice for an excluded named input, the nearest-config rule documented, and the compat styles listed ([#1690](https://github.com/slopvac/slopvac/issues/1690)) ([26fdfce](https://github.com/slopvac/slopvac/commit/26fdfce1f64e135b9e3515002e65d9c42a3a6a51))
* **config:** per-file config slice 3, plugin sets per config ([#1712](https://github.com/slopvac/slopvac/issues/1712)) ([0753993](https://github.com/slopvac/slopvac/commit/0753993f2474dfe2202d84eca8de0461eeda1e1e))
* **examples:** Python SDK validation plugins, two or more per decorator ([#1647](https://github.com/slopvac/slopvac/issues/1647)) ([59abcc3](https://github.com/slopvac/slopvac/commit/59abcc3a8d547a0050fc7d838a7331a9fc378608))
* **examples:** validation plugins for every type (data packs, Rust and TypeScript SDK) ([#1646](https://github.com/slopvac/slopvac/issues/1646)) ([988a3d7](https://github.com/slopvac/slopvac/commit/988a3d770012082e53289648f0995db581fa855c))
* **hooks:** wire the fixer hook into lint --fix (S4) ([#1621](https://github.com/slopvac/slopvac/issues/1621)) ([609e14a](https://github.com/slopvac/slopvac/commit/609e14aee0d56ec6a9bbc51c9f6238784bb04559))
* **hooks:** wire the tagger and scorer hooks into lint (S2, partial) ([#1610](https://github.com/slopvac/slopvac/issues/1610)) ([2036212](https://github.com/slopvac/slopvac/commit/2036212f5bbc2c718debb7ec782520626bcdead8))
* **lint:** hook wiring S3, reporter (--format plugin:&lt;plugin&gt;:&lt;hook&gt;) ([#1616](https://github.com/slopvac/slopvac/issues/1616)) ([5a98b13](https://github.com/slopvac/slopvac/commit/5a98b13f9ac23ca5819fc1012268abf9ad754458))
* **plugin:** one slopvac-plugin core crate shared by the host and the SDKs ([#1625](https://github.com/slopvac/slopvac/issues/1625)) ([9fc0576](https://github.com/slopvac/slopvac/commit/9fc0576f27cb90c80a5b90f1cd52741c08821102))
* **plugins:** [hooks] config, generic plugin host and route table, data-plugin trust ([#1608](https://github.com/slopvac/slopvac/issues/1608)) ([f721a09](https://github.com/slopvac/slopvac/commit/f721a09038065ab4193806ea49abe2c47bc9c7ef))
* **plugins:** JSON Pointers in live host errors, test-only git memory seam, trusted_path owner tests ([#1658](https://github.com/slopvac/slopvac/issues/1658)) ([263ba0d](https://github.com/slopvac/slopvac/commit/263ba0d2c00ecb577a206172fbc3cb1cda1ebd14))
* **plugin:** the Rust driver and hook trait API for every hook kind ([#1639](https://github.com/slopvac/slopvac/issues/1639)) ([ba28d91](https://github.com/slopvac/slopvac/commit/ba28d913473eb12ea14e15fb4678a4b4e84555c7))
* **rules:** what and why fields in rule data, explain, the docs page and findings ([#1717](https://github.com/slopvac/slopvac/issues/1717)) ([e1dca1b](https://github.com/slopvac/slopvac/commit/e1dca1b765a11679cb22c729583923c7683e7388))
* **sdk:** per-hook reply validators and wire types in slopvac-plugin core ([#1661](https://github.com/slopvac/slopvac/issues/1661)) ([8e22a75](https://github.com/slopvac/slopvac/commit/8e22a754f2ebb58609c6e2712d0276ac0080de6c))
* **sdk:** the Python plugin SDK on PyO3 over the Rust driver ([#1641](https://github.com/slopvac/slopvac/issues/1641)) ([56ff5b5](https://github.com/slopvac/slopvac/commit/56ff5b55964077cb1e5a4bd28ddc1a63c3c4b419))
* **sdk:** the TypeScript plugin SDK on napi-rs over the Rust driver ([#1642](https://github.com/slopvac/slopvac/issues/1642)) ([c22acf4](https://github.com/slopvac/slopvac/commit/c22acf4fdd7e1abd279fc342b4c25851e1136725))
* **setup:** hook wiring S5, setup safety for plugin recipes ([#1611](https://github.com/slopvac/slopvac/issues/1611)) ([be954e7](https://github.com/slopvac/slopvac/commit/be954e71a129ed4033e511cf34045ee4742490c2))
* **setup:** hook wiring S6, setup apply for plugin recipes ([#1618](https://github.com/slopvac/slopvac/issues/1618)) ([90ee551](https://github.com/slopvac/slopvac/commit/90ee551f7629d76f3a01909b907a17cb00ed68ee))
* **setup:** name the pi harness, and add an input and output formats page ([#1702](https://github.com/slopvac/slopvac/issues/1702)) ([419721c](https://github.com/slopvac/slopvac/commit/419721c6f558d63cf44d797ac1e3261f3bde801e))


### Bug Fixes

* **ci:** build the PyO3 Python SDK before the release gate's Python rows ([#1662](https://github.com/slopvac/slopvac/issues/1662)) ([986e656](https://github.com/slopvac/slopvac/commit/986e6560d9330830b66536dc34481461021b7fa3))
* **config:** one bad nested config fails only its files; name config files; count real dashes; explain-config thresholds and keys ([#1679](https://github.com/slopvac/slopvac/issues/1679)) ([0647d0a](https://github.com/slopvac/slopvac/commit/0647d0ae9fe9415f627964deba11a17d9825fa52))
* **config:** read the mode key once per run from the root config; --mode overrides it ([#1700](https://github.com/slopvac/slopvac/issues/1700)) ([d51c26e](https://github.com/slopvac/slopvac/commit/d51c26e44d8e99fc5df462911b68eb2068e13b5c))
* **contract:** an annotation-only change under an applicator no longer breaks the schema check ([#1701](https://github.com/slopvac/slopvac/issues/1701)) ([1687c9c](https://github.com/slopvac/slopvac/commit/1687c9c620bad3a4f5c893b602289e1fe0ebb6d0))
* **docs:** accept the Pages domain redirect in the post-deploy probe ([#1628](https://github.com/slopvac/slopvac/issues/1628)) ([ceeabe7](https://github.com/slopvac/slopvac/commit/ceeabe79a3feb74f4528f7e4ea93c0cd9be17140))
* **explain:** label path-setting values from a closed classification of the configured text ([#1669](https://github.com/slopvac/slopvac/issues/1669)) ([2bebb5d](https://github.com/slopvac/slopvac/commit/2bebb5de9f9868829f578235eb56cebbfd1a43ff))
* **init,terms:** a fresh init lints clean, and terms add, suggest and remove behave ([#1721](https://github.com/slopvac/slopvac/issues/1721)) ([56e4088](https://github.com/slopvac/slopvac/commit/56e4088c5ea70b0650c65b69f65531e0577892c2))
* **plugins:** build and use the managed Python environment from every CLI path ([#1649](https://github.com/slopvac/slopvac/issues/1649)) ([4063f53](https://github.com/slopvac/slopvac/commit/4063f531874125df5c98742f9915e87ac9967d87))
* **plugins:** fence run-copy writes against concurrent spawns so exec never sees ETXTBSY ([#1722](https://github.com/slopvac/slopvac/issues/1722)) ([3cc1054](https://github.com/slopvac/slopvac/commit/3cc1054bd5535c743fca8612a574a2701a889f40))
* **plugins:** settle every protocol corpus disagreement (host fixes and contract text) ([#1620](https://github.com/slopvac/slopvac/issues/1620)) ([8522b3c](https://github.com/slopvac/slopvac/commit/8522b3ccedc490d9840f9005181edd626e4fe8cf))
* **plugins:** TypeScript plugins load and exit cleanly (manifest-only size cap, main-thread exit) ([#1648](https://github.com/slopvac/slopvac/issues/1648)) ([358d86e](https://github.com/slopvac/slopvac/commit/358d86e2520e18c879ed5b213f4639946e43f60d))
* rc.11 correctness: orphan hooks options, terms.toml default, LSP oversize, docs base, inactive category weight ([#1644](https://github.com/slopvac/slopvac/issues/1644)) ([578496a](https://github.com/slopvac/slopvac/commit/578496a7c1ae783865f4cb15296fa51f847d538a))
* rc.12 CLI and config polish, part 2 (help line, parser-failure rendering) ([#1659](https://github.com/slopvac/slopvac/issues/1659)) ([462d16b](https://github.com/slopvac/slopvac/commit/462d16b34e5e4c983f7fe0460d5e0f66ff9fdf66))
* rc.12 plugin and config polish (key pin at load, typed TOML errors) ([#1656](https://github.com/slopvac/slopvac/issues/1656)) ([917697a](https://github.com/slopvac/slopvac/commit/917697a2f47369da6822aa54281ddaaf1c62af57))
* **release:** refuse removed 2.x Action inputs, check release.yml against dist, pin candidate tools ([#1703](https://github.com/slopvac/slopvac/issues/1703)) ([f408f9f](https://github.com/slopvac/slopvac/commit/f408f9fad12a796a61e85365700d1a2bbff73050))
* **report:** sanitize plugin text in SARIF output like the JSON report ([#1687](https://github.com/slopvac/slopvac/issues/1687)) ([e1c9f20](https://github.com/slopvac/slopvac/commit/e1c9f2078c49263929383df00c0f557a9c33123e))
* **rules:** close the matching gaps found in the owner rule review ([#1720](https://github.com/slopvac/slopvac/issues/1720)) ([abe36fc](https://github.com/slopvac/slopvac/commit/abe36fcb71e498f422bb1174e4f7637c19419f6b))
* **rules:** contrastive-appositive and negative-guarantee-core say why they fired ([#1698](https://github.com/slopvac/slopvac/issues/1698)) ([290d057](https://github.com/slopvac/slopvac/commit/290d0571f3473fedeb506c8230eed71cc0a73b29))
* **rules:** dogfood rule fixes F5-F9, F11, F12 and negative-inventory-core ([#1685](https://github.com/slopvac/slopvac/issues/1685)) ([b3941c9](https://github.com/slopvac/slopvac/commit/b3941c94fab22a82c276e128d59e9f9d6ede57ed))
* **rules:** split table cells into sentences; omitted-conjunction-that needs a following clause ([#1681](https://github.com/slopvac/slopvac/issues/1681)) ([5baa68a](https://github.com/slopvac/slopvac/commit/5baa68aa00284ed6cdba43b098a8383ef6ad1b4e))
* **terms:** name where a terms or blocklist refusal is, never quote the file's text ([#1704](https://github.com/slopvac/slopvac/issues/1704)) ([41799ab](https://github.com/slopvac/slopvac/commit/41799ab79215d63c9ec1ceed89474e9f9afdec52))
* **text:** end a sentence before a numbered point or a lowercase name ([#1699](https://github.com/slopvac/slopvac/issues/1699)) ([3dbf4a7](https://github.com/slopvac/slopvac/commit/3dbf4a7d79861d47af7027f67ae501f61b5517d0))


### Refactors

* **engine:** split the lint-path functions under the complexity limit, behind a characterization gate ([#1693](https://github.com/slopvac/slopvac/issues/1693)) ([0f9f715](https://github.com/slopvac/slopvac/commit/0f9f71524458724156ebf7d0c5fffcb291431681))
* remove dead code and allowlist vulture and cargo-shear false positives ([#1666](https://github.com/slopvac/slopvac/issues/1666)) ([5bf9549](https://github.com/slopvac/slopvac/commit/5bf954960792c15a09ce391c66a6a26abb51fb7d))
* simplify four eval functions and add a complexity baseline ([#1668](https://github.com/slopvac/slopvac/issues/1668)) ([f7fb514](https://github.com/slopvac/slopvac/commit/f7fb514fa3e3b6d355e4fd42e7a373f2aef989a1))


### Documentation

* **agents:** tell agents to read why a rule fired before rewriting or suppressing ([912fded](https://github.com/slopvac/slopvac/commit/912fdedeb970f9a6e9a9856abe31881e6ffbddbf))
* **agents:** tell agents to read why a rule fired before they rewrite ([#1706](https://github.com/slopvac/slopvac/issues/1706)) ([912fded](https://github.com/slopvac/slopvac/commit/912fdedeb970f9a6e9a9856abe31881e6ffbddbf))
* **contract:** move the schema $id base from https://slopvac.github.io/slopvac/schemas/v3/ to https://slopvac.dev/schemas/v3/; see migrate-2-to-3.md section 7 ([6a919a0](https://github.com/slopvac/slopvac/commit/6a919a0b5ae6d3fff982cb917fd4209f39527c85))
* **contract:** state invariants directly instead of as contrasts and negations ([#1697](https://github.com/slopvac/slopvac/issues/1697)) ([27fb8cd](https://github.com/slopvac/slopvac/commit/27fb8cd14406206f1d33a373dd45ec436ebe8c74))
* fix the repo's own slopvac findings across the reference and contract docs ([#1691](https://github.com/slopvac/slopvac/issues/1691)) ([4e5f2f3](https://github.com/slopvac/slopvac/commit/4e5f2f3798088ff27e6ba0dd88cb0fb103c76d0a))
* **guides:** link the Install page for installing ([#1695](https://github.com/slopvac/slopvac/issues/1695)) ([425deef](https://github.com/slopvac/slopvac/commit/425deef71f176157b595ec934355f7a259858aa5))
* **guides:** rewrite the guides as full, explained prose ([#1692](https://github.com/slopvac/slopvac/issues/1692)) ([2af3a64](https://github.com/slopvac/slopvac/commit/2af3a6451a48f950ca1710cc42eb15c3525245e8))
* **journeys:** a network-deny sandbox that keeps real directory owners ([#1707](https://github.com/slopvac/slopvac/issues/1707)) ([3a56bf9](https://github.com/slopvac/slopvac/commit/3a56bf9c3d4b5e14b7fe6c01b72a26d57e3cf286))
* **journeys:** follow the rc.11 features in the journeys ([#1708](https://github.com/slopvac/slopvac/issues/1708)) ([1b19c53](https://github.com/slopvac/slopvac/commit/1b19c53505c7ca9777522835fd7a3e55d575cf4b))
* **journeys:** J01 to J06 checked and rewritten for 3.0 ([#1636](https://github.com/slopvac/slopvac/issues/1636)) ([09a4985](https://github.com/slopvac/slopvac/commit/09a4985fc5aae19829145ab24f77a07bdb59ace4))
* **journeys:** J01 to J19 describe slopvac 3.0 as it will ship ([#1650](https://github.com/slopvac/slopvac/issues/1650)) ([478014a](https://github.com/slopvac/slopvac/commit/478014a9cd1a6c3de4693b2fc2f86f9dc2a9a6ee))
* **journeys:** J07 to J12 checked and rewritten for 3.0 ([#1638](https://github.com/slopvac/slopvac/issues/1638)) ([dbb0b2f](https://github.com/slopvac/slopvac/commit/dbb0b2fc044a7fb7cd140a66150f00966ce62933))
* **journeys:** J13 to J17 checked and rewritten for 3.0 ([#1633](https://github.com/slopvac/slopvac/issues/1633)) ([f531840](https://github.com/slopvac/slopvac/commit/f5318403a5698c45ff69e69ac914b57bad88c2d3))
* **journeys:** new journeys J18 to J19 checked and rewritten for 3.0 ([#1634](https://github.com/slopvac/slopvac/issues/1634)) ([af6b810](https://github.com/slopvac/slopvac/commit/af6b81071396b8bb34e9617c336bcc6ced1449a3))
* **journeys:** rc.11 steps for config, plugins, output and site (J03, J05, J07, J08, J10, J18, J19) ([1b19c53](https://github.com/slopvac/slopvac/commit/1b19c53505c7ca9777522835fd7a3e55d575cf4b))
* **journeys:** steps for the rc.11 changes no journey covered ([#1718](https://github.com/slopvac/slopvac/issues/1718)) ([d79bfab](https://github.com/slopvac/slopvac/commit/d79bfab7e139e2fb186b1e680cf8ede6758e7af7))
* **journeys:** sweep every journey against rc.11 before the cut ([#1715](https://github.com/slopvac/slopvac/issues/1715)) ([a1b9cb4](https://github.com/slopvac/slopvac/commit/a1b9cb4dd4ef3cf100431220ffd89ee05f4ad7dd))
* **plugins:** a Bun-compiled plugin is a native entry hashed whole, with a threat-model note ([e15dd20](https://github.com/slopvac/slopvac/commit/e15dd20f644fdb93d2b322df5ad037d12cebb8c4))
* **plugins:** Bun-compiled plugins as native entries in the contract and the threat model ([#1709](https://github.com/slopvac/slopvac/issues/1709)) ([e15dd20](https://github.com/slopvac/slopvac/commit/e15dd20f644fdb93d2b322df5ad037d12cebb8c4))
* **release:** carry the unpinned 2.x Action warning into the 3.0.0 notes ([#1711](https://github.com/slopvac/slopvac/issues/1711)) ([083f9bf](https://github.com/slopvac/slopvac/commit/083f9bf5a7b0f4edbcc2ffd9924b44c9086ebafd))
* rewrite the quick start as a step-by-step guide ([#1680](https://github.com/slopvac/slopvac/issues/1680)) ([32fb70e](https://github.com/slopvac/slopvac/commit/32fb70e1d6e48f029e12bad418795cd155b46936))
* **scenarios:** the binary-extractor example reports the paragraph's bytes, not the ZIP entry ([#1671](https://github.com/slopvac/slopvac/issues/1671)) ([e3bc36e](https://github.com/slopvac/slopvac/commit/e3bc36ef919f54848d0603c41580edbb6ac1551b))
* **site:** a landing page for slopvac.dev, generated from the catalog and the binary ([#1635](https://github.com/slopvac/slopvac/issues/1635)) ([b0840ce](https://github.com/slopvac/slopvac/commit/b0840ce6f78fbe1a22a0fb5943f3a64b0829a3ce))
* **site:** judgment-review the remaining 12 site pages ([#1683](https://github.com/slopvac/slopvac/issues/1683)) ([ade1a0e](https://github.com/slopvac/slopvac/commit/ade1a0ee5413f9f6302033ca9b74fdfd82cc6349))
* **site:** landing-page theme and a reader-ordered, generated navigation ([#1688](https://github.com/slopvac/slopvac/issues/1688)) ([44923df](https://github.com/slopvac/slopvac/commit/44923dfc52b83eec3fce98fdca57433da3ddb374))
* **site:** light is the default theme on a first visit ([#1696](https://github.com/slopvac/slopvac/issues/1696)) ([b6552b8](https://github.com/slopvac/slopvac/commit/b6552b8864975102117d3545644ab67cd7cac044))
* **site:** lint and judgment-review 14 of 26 site pages; rest tracked in slopvac-8l4.24.34 ([#1660](https://github.com/slopvac/slopvac/issues/1660)) ([b97bfeb](https://github.com/slopvac/slopvac/commit/b97bfebae18d1922f5c798e511c4ef50e9de78d8))
* **site:** move the site and schema ids to slopvac.dev ([6a919a0](https://github.com/slopvac/slopvac/commit/6a919a0b5ae6d3fff982cb917fd4209f39527c85))
* **site:** scenario runner, generated fragments, llms files and the 3.0 guides ([#1612](https://github.com/slopvac/slopvac/issues/1612)) ([8befa30](https://github.com/slopvac/slopvac/commit/8befa30ad14b4d884536b1825bbd4d7576dd05fb))
* **site:** scenarios for every hook kind and the recipe sections, gated on host tests ([#1657](https://github.com/slopvac/slopvac/issues/1657)) ([88b2244](https://github.com/slopvac/slopvac/commit/88b2244fff947ed79454dbf16ac7d509deab8f68))
* **site:** SDK sections for Rust, Python and TypeScript, generated from rustdoc and the committed stubs ([#1655](https://github.com/slopvac/slopvac/issues/1655)) ([db4e46b](https://github.com/slopvac/slopvac/commit/db4e46b0616526400c57e9b3bc46524efd3bcc78))

## [3.0.0-rc.10](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.9...rc/v3.0.0-rc.10) (2026-12-22)


### Features

* **agents:** prime lists the rescored rewrite reviewers ([#1590](https://github.com/slopvac/slopvac/issues/1590)) ([0afaa85](https://github.com/slopvac/slopvac/commit/0afaa85211fa1869f178e82753e44f87d0179645))
* plugins list --format json for the docs inventory; docs routing for plugins/** ([#1602](https://github.com/slopvac/slopvac/issues/1602)) ([4c1ddde](https://github.com/slopvac/slopvac/commit/4c1ddde7382e8c22d56b212286d4e0020efbc1b1))


### Bug Fixes

* **deps:** bump the docutils dev pin to 0.23.2 for two advisories ([#1603](https://github.com/slopvac/slopvac/issues/1603)) ([2a101db](https://github.com/slopvac/slopvac/commit/2a101dbb3dde1099e3ebaa59b83c2076d252bc78))
* escape C1 and bidi characters in JSON paths; pin the Action's default install ([#1605](https://github.com/slopvac/slopvac/issues/1605)) ([8dfbce5](https://github.com/slopvac/slopvac/commit/8dfbce5ae5918a7b5cba996e01ba20f76df42cef))
* **migrate:** reopen a directory another run created during a path walk ([#1601](https://github.com/slopvac/slopvac/issues/1601)) ([9459059](https://github.com/slopvac/slopvac/commit/94590597f0424d3ce5bafd8defff8c718c120548))

## [3.0.0-rc.9](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.8...rc/v3.0.0-rc.9) (2026-12-21)


### Features

* **agents:** prime lists the measured mechanical and update reviewers ([#1583](https://github.com/slopvac/slopvac/issues/1583)) ([63a6094](https://github.com/slopvac/slopvac/commit/63a6094744ee02934fe5c1c7edfbab88a4340763))


### Bug Fixes

* **evals:** one frozen pool, family-aware reviewer pairs, and a meaning-level fact oracle ([#1584](https://github.com/slopvac/slopvac/issues/1584)) ([7ee868c](https://github.com/slopvac/slopvac/commit/7ee868ce68e22c12459532b673230301b3d58529))


### Performance

* literal-first guards on core patterns that skip the JIT ([#1571](https://github.com/slopvac/slopvac/issues/1571)) ([b104a98](https://github.com/slopvac/slopvac/commit/b104a988afb16c5f0ce6c7a81f4320fe5862660d))


### Documentation

* **security:** describe the Rust program in THREAT_MODEL.md and state the same-user clauses ([#1564](https://github.com/slopvac/slopvac/issues/1564)) ([9432289](https://github.com/slopvac/slopvac/commit/9432289bd1964f17214dbf13f10ea9a6ead9a29c))

## [3.0.0-rc.8](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.7...rc/v3.0.0-rc.8) (2026-12-21)


### Bug Fixes

* **cli:** keep the typed cause on render-failed; drop test missing_docs allows ([#1539](https://github.com/slopvac/slopvac/issues/1539)) ([0371ac1](https://github.com/slopvac/slopvac/commit/0371ac183f66fcc42ca268b3a9d775cdef9f9d2d))
* **parse,cases:** read a literal NUL as U+FFFD and judge meta-reference cases beside unread diagrams ([#1528](https://github.com/slopvac/slopvac/issues/1528)) ([9a5889c](https://github.com/slopvac/slopvac/commit/9a5889c0cd7d9f3b91da81922c30b5f9a0df9375))
* **plugins:** redact cache, tree and PATH paths; pin linked in-place load; test real read errors ([#1546](https://github.com/slopvac/slopvac/issues/1546)) ([b9a7db0](https://github.com/slopvac/slopvac/commit/b9a7db04bc44463a36d35d8c53e48b8fff05336f))
* **plugins:** typed program path and redacted Debug in trust refusals ([#1538](https://github.com/slopvac/slopvac/issues/1538)) ([5a2f5e3](https://github.com/slopvac/slopvac/commit/5a2f5e32e95b5f681b604e28477a723ac9aaa934))
* **rules:** rule-accuracy bundle (8l4.6.17, .18, .19, .20) ([#1542](https://github.com/slopvac/slopvac/issues/1542)) ([2748abd](https://github.com/slopvac/slopvac/commit/2748abd777398f67f3b4c7e5163426577f56dff1))
* **rules:** spelling ships off; document no-unicode-dash next to em-dash-density ([#1562](https://github.com/slopvac/slopvac/issues/1562)) ([9c1cd2d](https://github.com/slopvac/slopvac/commit/9c1cd2d0cfc6ff4907dfbaaafe1866ef55e5094c))
* section 4 row R2 (document labels in trace records; R3 event added, still ungated) ([#1547](https://github.com/slopvac/slopvac/issues/1547)) ([3b51d66](https://github.com/slopvac/slopvac/commit/3b51d660bfd90ebe138296ba70c3c8a65bee05e4))
* typed cache env error, typed probe cause, single terms-file-too-large code ([#1537](https://github.com/slopvac/slopvac/issues/1537)) ([a5a29ef](https://github.com/slopvac/slopvac/commit/a5a29efa98eca7c33f5e9faff6265398420ef8fc))

## [3.0.0-rc.7](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.6...rc/v3.0.0-rc.7) (2026-12-20)


### ⚠ BREAKING CHANGES

* **rules:** move the spelling rule into its own core category ([#1229](https://github.com/slopvac/slopvac/issues/1229))

### Features

* **config:** accept the old spelling rule id as an alias ([#1235](https://github.com/slopvac/slopvac/issues/1235)) ([b9b1799](https://github.com/slopvac/slopvac/commit/b9b1799c08d7da8bb9f6a215069ac2fed5ddca8b))
* **docs:** publish docs/guides as /v3/guides/ pages ([#1423](https://github.com/slopvac/slopvac/issues/1423)) ([c9c62b7](https://github.com/slopvac/slopvac/commit/c9c62b74e4b6ac2be227f829429b8be6196ea083))
* **evals:** check a scorecard against the release-validation thresholds ([#1210](https://github.com/slopvac/slopvac/issues/1210)) ([7edbe69](https://github.com/slopvac/slopvac/commit/7edbe69a7ac3dab047bfaf6855eb62e4d0248fb1))
* **evals:** check lint --fix idempotence and output-format agreement ([#1209](https://github.com/slopvac/slopvac/issues/1209)) ([8976e2d](https://github.com/slopvac/slopvac/commit/8976e2d50f2057433781898c258780fa4c915539))
* **evals:** record the model twins of the first round ([#1193](https://github.com/slopvac/slopvac/issues/1193)) ([e0459d6](https://github.com/slopvac/slopvac/commit/e0459d693492c1893259c2cdb2dc41fcabac2f46))
* **evals:** record the prepass judge labels ([#1225](https://github.com/slopvac/slopvac/issues/1225)) ([ca48e22](https://github.com/slopvac/slopvac/commit/ca48e228a8fbb17ca145f314c2d6a96a18ce8854))
* **evals:** run the mechanical and update reviewer evals with a --task filter ([#1506](https://github.com/slopvac/slopvac/issues/1506)) ([f945753](https://github.com/slopvac/slopvac/commit/f945753a93af7306bf63776cd810855a4ecf987d))
* **fuzz:** add the config, pack, lock, index, trust and plugin frame targets ([#1217](https://github.com/slopvac/slopvac/issues/1217)) ([815222f](https://github.com/slopvac/slopvac/commit/815222f18fbd759b3e97221d3a58de1f3b7da36d))
* **fuzz:** add the extract reply, diagram, office, terms, migrate and claims targets ([#1219](https://github.com/slopvac/slopvac/issues/1219)) ([3d92f8a](https://github.com/slopvac/slopvac/commit/3d92f8ac5f6f684876f976f103b6a740d6b9c1b8))
* **fuzz:** add the lsp_wire and lsp_session targets and the lsp pipe check ([#1221](https://github.com/slopvac/slopvac/issues/1221)) ([46dc7f6](https://github.com/slopvac/slopvac/commit/46dc7f6a185c636f5779a16c9d1aba16616b2b55))
* **lint:** scope findings to changed lines with --diff-base and --diff-working-tree ([#1199](https://github.com/slopvac/slopvac/issues/1199)) ([1c63736](https://github.com/slopvac/slopvac/commit/1c63736ee1b7b6249915c7ae72a067ea83a040b0))
* **rules:** move the spelling rule into its own core category ([#1229](https://github.com/slopvac/slopvac/issues/1229)) ([57aeebd](https://github.com/slopvac/slopvac/commit/57aeebd87206dd53b87039304afd6e5a77d5fa6f))


### Bug Fixes

* **action:** keep exit 2 when a renderer fails and the output sink is unwritable ([#1429](https://github.com/slopvac/slopvac/issues/1429)) ([d132bcc](https://github.com/slopvac/slopvac/commit/d132bcccc1dfd57a366bb33bec6904e9aa6f046a))
* **action:** refuse changed-files-only on a base-only checkout and widen the read-test watchdog ([#1215](https://github.com/slopvac/slopvac/issues/1215)) ([2cfe8be](https://github.com/slopvac/slopvac/commit/2cfe8be80b46a8a8711916b33f71234296fe8c09))
* **action:** write passed=false on every lint exit 2 ([#1421](https://github.com/slopvac/slopvac/issues/1421)) ([da461c0](https://github.com/slopvac/slopvac/commit/da461c0188c8fd053f54f934e30a3006f7f3e51d))
* **agents:** break tied claim-segment pairings the same way in both aligners ([#1218](https://github.com/slopvac/slopvac/issues/1218)) ([42afdde](https://github.com/slopvac/slopvac/commit/42afdde4681e0c454e9c1154a7aec8e0b5f50911))
* **agents:** check every setup target before writing, and keep agents errors and reads safe ([#1203](https://github.com/slopvac/slopvac/issues/1203)) ([ec11c18](https://github.com/slopvac/slopvac/commit/ec11c18eea9aabb5bcac2bea7d529ada5b42b051))
* **agents:** escape document text in claims text output ([#1251](https://github.com/slopvac/slopvac/issues/1251)) ([bf7029a](https://github.com/slopvac/slopvac/commit/bf7029a0919e9df4f74772e7122781fdba65575a))
* **agents:** keep a shared skill another harness uses on setup --no-skill ([#1515](https://github.com/slopvac/slopvac/issues/1515)) ([2acb47e](https://github.com/slopvac/slopvac/commit/2acb47ea56c04a198bc8fe7459ec3a6b39a86ca7))
* **agents:** keep removing when an untouched peer steering file loops ([#1257](https://github.com/slopvac/slopvac/issues/1257)) ([7c04e17](https://github.com/slopvac/slopvac/commit/7c04e17342debd9b41e214347ca86362fb6f511b))
* **agents:** keep removing when the shared skill's SKILL.md loops ([#1260](https://github.com/slopvac/slopvac/issues/1260)) ([6a74580](https://github.com/slopvac/slopvac/commit/6a7458097691baf4ef8beb7b0baa440c565bf70b))
* **agents:** neutralise workflow commands in review provider replies ([#1252](https://github.com/slopvac/slopvac/issues/1252)) ([601b9ee](https://github.com/slopvac/slopvac/commit/601b9ee0e5450bbc3c5758000f9a400ab8b3ed5e))
* **agents:** read the no-config guidance defaults from the shared constants ([#1381](https://github.com/slopvac/slopvac/issues/1381)) ([74aca7c](https://github.com/slopvac/slopvac/commit/74aca7c83befdd2de884193bf7005ca0929431cf))
* **agents:** refuse setup --remove when a shared-skill user's steering cannot be read ([#1253](https://github.com/slopvac/slopvac/issues/1253)) ([762d20c](https://github.com/slopvac/slopvac/commit/762d20cec12c0d03eeaa1f4370bbbcd24c39cf48))
* **apply:** classify harness paths through the shared collision keys ([#1386](https://github.com/slopvac/slopvac/issues/1386)) ([0b96879](https://github.com/slopvac/slopvac/commit/0b96879e298ed0f1e9a8f99bea736731dc710e43))
* **ci:** close the cfg-token and #[path] bypasses of the no-hand-json exemptions ([#1418](https://github.com/slopvac/slopvac/issues/1418)) ([8c0682a](https://github.com/slopvac/slopvac/commit/8c0682ac2e69a49567c25c4897aa147403fd65c3))
* **ci:** harden the prime gate script and its routing tests ([#1296](https://github.com/slopvac/slopvac/issues/1296)) ([9998315](https://github.com/slopvac/slopvac/commit/9998315ce563fc3d4ee6c9fae01f64af79fbc08c))
* **ci:** pass the host target to cargo fuzz ([#1228](https://github.com/slopvac/slopvac/issues/1228)) ([5a84462](https://github.com/slopvac/slopvac/commit/5a844626ab043a7b59fa9244cf98a33d94f231f3))
* **ci:** publish the GitHub prerelease for every candidate tag ([#1238](https://github.com/slopvac/slopvac/issues/1238)) ([1922277](https://github.com/slopvac/slopvac/commit/1922277858cabed4bdd501817d4db5c387f5b9d5))
* **ci:** refuse ast-grep suppression comments other than user-text-literal ([#1334](https://github.com/slopvac/slopvac/issues/1334)) ([fc3ad78](https://github.com/slopvac/slopvac/commit/fc3ad78a24ba702899ad4d99bbcd4b8ae5c7e529))
* **ci:** reject empty settings and a malformed min_score source in the markdown audit ([#1357](https://github.com/slopvac/slopvac/issues/1357)) ([4dee971](https://github.com/slopvac/slopvac/commit/4dee9716800cb319899cbd502cebe7353e5c5b10))
* **ci:** reviewdog skips unknown artifacts and bounds each download ([#1356](https://github.com/slopvac/slopvac/issues/1356)) ([3f1ba75](https://github.com/slopvac/slopvac/commit/3f1ba75803c4bca9dae3e60a69a486fd977a7f2f))
* **ci:** run the whole workspace when RUST_SCOPE_TIMEOUT is not a bounded number ([#1397](https://github.com/slopvac/slopvac/issues/1397)) ([30d0aba](https://github.com/slopvac/slopvac/commit/30d0aba6d09ea3619251140c7372d1434244eaef))
* **ci:** validate lsp_pipe_check --timeout like --probe-timeout ([#1503](https://github.com/slopvac/slopvac/issues/1503)) ([0223eb3](https://github.com/slopvac/slopvac/commit/0223eb38c0316327d509e90d8d45046cf9790e02))
* **claims:** refuse a dangling symlink input as not found ([#1299](https://github.com/slopvac/slopvac/issues/1299)) ([815d4b6](https://github.com/slopvac/slopvac/commit/815d4b60be6b609727dea4a320ef9e5b4e92a5a0))
* **cli:** answer prime --rules-dir and doctor --binary with removed-option ([#1263](https://github.com/slopvac/slopvac/issues/1263)) ([948b435](https://github.com/slopvac/slopvac/commit/948b435f6a24b1553a39d06e20c449535a08fffb))
* **cli:** apply the output-path link rule to lint --out and init ([#1201](https://github.com/slopvac/slopvac/issues/1201)) ([890fd3b](https://github.com/slopvac/slopvac/commit/890fd3ba95885ee71363835a87bef33cb3bb57f7))
* **cli:** bundle of CLI internals fixes (finish_failed, config label, ACL event, OCI cutoff) ([#1526](https://github.com/slopvac/slopvac/issues/1526)) ([0f23bd9](https://github.com/slopvac/slopvac/commit/0f23bd942c1c5348228931b8ff6ac253c7c15d64))
* **cli:** escape plugin and config file names once in CLI messages ([#1519](https://github.com/slopvac/slopvac/issues/1519)) ([fe771cf](https://github.com/slopvac/slopvac/commit/fe771cfd9acd1e10532c036bbaa001d5aba05614))
* **cli:** handle discarded warning writes and non-UTF-8 directory variables ([#1524](https://github.com/slopvac/slopvac/issues/1524)) ([1abcd63](https://github.com/slopvac/slopvac/commit/1abcd63a00dbc34ced087531e112de7a6f3aff28))
* **cli:** keep removed 2.x options out of completion and refuse them before the config preflight ([#1274](https://github.com/slopvac/slopvac/issues/1274)) ([e351c98](https://github.com/slopvac/slopvac/commit/e351c988fd45b1fa5591e2abb25523888e20d62a))
* **cli:** pass the resolved path to init's harness root and lint --open ([#1304](https://github.com/slopvac/slopvac/issues/1304)) ([dde7775](https://github.com/slopvac/slopvac/commit/dde77759ba532fab6f5a96ff8912445ade446812))
* **cli:** rules --genre lists categories that ship off ([#1265](https://github.com/slopvac/slopvac/issues/1265)) ([568527d](https://github.com/slopvac/slopvac/commit/568527dc7991a15772352e86e3de0a6dc0b0ad6f))
* **cli:** say a trusted code plugin keeps network access under --offline ([#1348](https://github.com/slopvac/slopvac/issues/1348)) ([f24f455](https://github.com/slopvac/slopvac/commit/f24f455159bc2c1d7131e22351cf7e27be96fecc))
* **comments:** read a Rust inner attribute as the toolchain does ([#1332](https://github.com/slopvac/slopvac/issues/1332)) ([b4fb0d8](https://github.com/slopvac/slopvac/commit/b4fb0d897519ca92a556e721ee5a86a83b5759a1))
* **compat:** report a root allOf conditional at its own entry ([#1412](https://github.com/slopvac/slopvac/issues/1412)) ([5d7bb54](https://github.com/slopvac/slopvac/commit/5d7bb54961f70cb6674fc78346b033d4c12d583e))
* **compat:** report members added during a list reorder ([#1466](https://github.com/slopvac/slopvac/issues/1466)) ([b553daa](https://github.com/slopvac/slopvac/commit/b553daa4f44a0633d346a5e73ee99a5b374b6fb4))
* **config:** contain third-party TOML parse panics ([#1237](https://github.com/slopvac/slopvac/issues/1237)) ([331fc05](https://github.com/slopvac/slopvac/commit/331fc0584ac0380ff58f0e26d0c8a3694df0884f))
* **config:** skip the ambiguity check for a losing spelling alias ([#1250](https://github.com/slopvac/slopvac/issues/1250)) ([c4435a0](https://github.com/slopvac/slopvac/commit/c4435a022f67e736b30e7f9d5ebf95df0d4c8664))
* **config:** validate reports a contained front-matter parser failure as incomplete ([#1283](https://github.com/slopvac/slopvac/issues/1283)) ([0c83b6b](https://github.com/slopvac/slopvac/commit/0c83b6b688a4321b97ac5440e746ed24c7111817))
* **context:** count noun-dominant enforcement words only after a verb cue ([#1216](https://github.com/slopvac/slopvac/issues/1216)) ([5277a2e](https://github.com/slopvac/slopvac/commit/5277a2e71fe0174dfb1e43aca17e7a940b79d409))
* **contract:** read spaced cfg and cfg_attr in the section 4 marker checker ([#1371](https://github.com/slopvac/slopvac/issues/1371)) ([133341c](https://github.com/slopvac/slopvac/commit/133341cfccd68df648bdde3dae6be3b20bd9bf2c))
* **docs:** give the reference examples unique names ([#1409](https://github.com/slopvac/slopvac/issues/1409)) ([f2d4879](https://github.com/slopvac/slopvac/commit/f2d48791a3976ca5b07f160459f7d1ee3c07db62))
* **docs:** harden rule url parsing, share the schema registry, show citation notes ([#1333](https://github.com/slopvac/slopvac/issues/1333)) ([b09d38e](https://github.com/slopvac/slopvac/commit/b09d38e7389ba02a56a7280591d37ad601ed7bc1))
* **docs:** list the contents of each pack on its page ([#1365](https://github.com/slopvac/slopvac/issues/1365)) ([5d129aa](https://github.com/slopvac/slopvac/commit/5d129aaa7651f30c336944301ae5b7c04b8bb852))
* **engine:** exempt declared terms in fenced code for raw rules ([#1196](https://github.com/slopvac/slopvac/issues/1196)) ([a8fe3d6](https://github.com/slopvac/slopvac/commit/a8fe3d624738497116e6373c2c1c269b3a94e6cf))
* **engine:** harden the diagram_eval example and share the colon scanner ([#1468](https://github.com/slopvac/slopvac/issues/1468)) ([50e53c1](https://github.com/slopvac/slopvac/commit/50e53c17cbec9bc12fc26d68e4dc6f556bb0eccd))
* **engine:** offer no fix for comment-mode findings anywhere ([#1192](https://github.com/slopvac/slopvac/issues/1192)) ([6fab782](https://github.com/slopvac/slopvac/commit/6fab78223942dfb11542e12b51efe4849c3dc74c))
* **engine:** report a contained front-matter parser failure as incomplete ([#1249](https://github.com/slopvac/slopvac/issues/1249)) ([463e509](https://github.com/slopvac/slopvac/commit/463e5090dceee60e21f081b0f9982b0f66e46ae1))
* **engine:** stop engine discovery excludes at the first path or directory a pattern matches ([#1449](https://github.com/slopvac/slopvac/issues/1449)) ([44c63dc](https://github.com/slopvac/slopvac/commit/44c63dc2d9307938f422714125f518425688c2cf))
* evals check refuses a non-object results file; strip SLOPVAC_LOG in CLI harnesses ([#1516](https://github.com/slopvac/slopvac/issues/1516)) ([52d5ef3](https://github.com/slopvac/slopvac/commit/52d5ef35d4519890f1068caebfa5a24791d963f4))
* **evals:** check each differential reader's severity words against the contract ([#1351](https://github.com/slopvac/slopvac/issues/1351)) ([21886de](https://github.com/slopvac/slopvac/commit/21886deb96f912e4633ce1de7b2f7b7fcc2765c5))
* **evals:** close the element en_EN.json line slice as valid JSON ([#1493](https://github.com/slopvac/slopvac/issues/1493)) ([ab2dd21](https://github.com/slopvac/slopvac/commit/ab2dd21afd2dd0fdd0ce6fc4cd775e321c74e037))
* **evals:** cluster labelled precision by root parent; read sectionless INI keys ([#1330](https://github.com/slopvac/slopvac/issues/1330)) ([d612f33](https://github.com/slopvac/slopvac/commit/d612f331f599732e2af3fb9fbbb6c17c997eb0e3))
* **evals:** fail early on missing credentials, provider timeouts and missing twin texts ([#1318](https://github.com/slopvac/slopvac/issues/1318)) ([17de952](https://github.com/slopvac/slopvac/commit/17de95245ae81f68bbd975b9e5ed65e4adbd6b22))
* **evals:** give same-rule findings on one line distinct label item ids ([#1270](https://github.com/slopvac/slopvac/issues/1270)) ([165a897](https://github.com/slopvac/slopvac/commit/165a89785048c58007f41681a3b6b8e03d35fe0f))
* **evals:** label follow-ups: merge before score, reject empty --primary, document revisions removal row ([#1487](https://github.com/slopvac/slopvac/issues/1487)) ([7d1e637](https://github.com/slopvac/slopvac/commit/7d1e63778c298858f8f68077372be7868d4d876a))
* **evals:** re-sample the nine label items the id migration removed ([#1314](https://github.com/slopvac/slopvac/issues/1314)) ([4c7e866](https://github.com/slopvac/slopvac/commit/4c7e866c7c20b9d66ea90e4df531041adab05e78))
* **evals:** record provider token usage in label judge rows and ledger ([#1275](https://github.com/slopvac/slopvac/issues/1275)) ([5ff7d05](https://github.com/slopvac/slopvac/commit/5ff7d05fbb289bf86cb4c4e4f9a082b8f3ac3b75))
* **evals:** redact vendor key formats, bare bearer values and random tokens ([#1368](https://github.com/slopvac/slopvac/issues/1368)) ([8517096](https://github.com/slopvac/slopvac/commit/8517096db9cdb657a80dd0effe6c1b870f768de6))
* **evals:** refuse blanked twins and bool counts, and type the run selector ([#1514](https://github.com/slopvac/slopvac/issues/1514)) ([464e549](https://github.com/slopvac/slopvac/commit/464e5495b58711653ca5d900c3b7a98460545123))
* **evals:** regenerate the awair mistral twin and keep code-comment config runs complete ([#1510](https://github.com/slopvac/slopvac/issues/1510)) ([4744c97](https://github.com/slopvac/slopvac/commit/4744c97ab6295a3ee9e80618bb5325177c75ff55))
* **evals:** retry opencode credential export with backoff ([#1361](https://github.com/slopvac/slopvac/issues/1361)) ([8828872](https://github.com/slopvac/slopvac/commit/88288725178f3d001be39828cd3eec5b4a3bbc53))
* **evals:** score model answers over stdin, not a plaintext temp file ([#1354](https://github.com/slopvac/slopvac/issues/1354)) ([9cd5f0c](https://github.com/slopvac/slopvac/commit/9cd5f0c7fe499fdc3ae06de6fda15fe1ef114aab))
* **evals:** time out label judge provider calls, skip failing pairs, add --workers ([#1324](https://github.com/slopvac/slopvac/issues/1324)) ([54c2797](https://github.com/slopvac/slopvac/commit/54c27978368a95eef6da135058578bed07a7fc80))
* **evals:** twin provider decode errors and nested credential objects ([#1495](https://github.com/slopvac/slopvac/issues/1495)) ([70f702a](https://github.com/slopvac/slopvac/commit/70f702a57bacc0f4627dd38e494d0f947bf4dff2))
* **evals:** validate the check's inputs against schema files ([#1511](https://github.com/slopvac/slopvac/issues/1511)) ([383de17](https://github.com/slopvac/slopvac/commit/383de1771372b6093bf7d305f6d8d2937b2431d3))
* **evals:** validate the sarif differential reader against the SARIF 2.1.0 schema ([#1331](https://github.com/slopvac/slopvac/issues/1331)) ([a2a94b4](https://github.com/slopvac/slopvac/commit/a2a94b4551df5121ddfe0a816241a4a19bf5ac11))
* **extract:** forbid U+200E, U+200F and U+061C in locators and labels ([#1316](https://github.com/slopvac/slopvac/issues/1316)) ([6994050](https://github.com/slopvac/slopvac/commit/69940504a00072e095bc1ee20ca5be3b235b7840))
* **fs:** report a failure after the rename and keep error causes in schema builds ([#1191](https://github.com/slopvac/slopvac/issues/1191)) ([be61661](https://github.com/slopvac/slopvac/commit/be6166169f164fdfb554d452a83d6fd1ad07df34))
* **fs:** scope the unnecessary_wraps expectation in acl.rs off macOS ([#1490](https://github.com/slopvac/slopvac/issues/1490)) ([4141b4f](https://github.com/slopvac/slopvac/commit/4141b4f1867d7e842266d0de0316a88bbe0a7395))
* **fuzz:** count lone-CR line ends in the migrate_inputs directive oracle ([#1464](https://github.com/slopvac/slopvac/issues/1464)) ([1011dc8](https://github.com/slopvac/slopvac/commit/1011dc827400c28178de93a08e0e133f002dab78))
* **fuzz:** derive the lsp serve deadline from the server's waits ([#1256](https://github.com/slopvac/slopvac/issues/1256)) ([4c83b5e](https://github.com/slopvac/slopvac/commit/4c83b5e286148643ba7ffe9f74968877166ded1c))
* **fuzz:** filter known, contained parser panics so the targets can fuzz past them ([#1232](https://github.com/slopvac/slopvac/issues/1232)) ([92993f8](https://github.com/slopvac/slopvac/commit/92993f8d9a0bc4c35b03d92bb16f99eb7beda630))
* **fuzz:** forbid the bidirectional marks in the extract_reply oracle ([#1465](https://github.com/slopvac/slopvac/issues/1465)) ([c21c8d1](https://github.com/slopvac/slopvac/commit/c21c8d12885e82e14484aed7da07b25cdf3622b8))
* **fuzz:** pad only the config_extends files the budget needs ([#1247](https://github.com/slopvac/slopvac/issues/1247)) ([617259c](https://github.com/slopvac/slopvac/commit/617259c19b67815d4e472eec602d3c8d6ad0c809))
* **fuzz:** refuse a case-insensitive scratch volume in config_extends ([#1287](https://github.com/slopvac/slopvac/issues/1287)) ([0911c24](https://github.com/slopvac/slopvac/commit/0911c24df38af4b4817e6dbb5a9b6b8450019563))
* **fuzz:** start the lsp serve deadline at the last answer and allow the contained character_reference panic ([#1261](https://github.com/slopvac/slopvac/issues/1261)) ([83b5011](https://github.com/slopvac/slopvac/commit/83b5011c07f924df952b20a07788f3902e2e06c7))
* **fuzz:** widen the lsp serve deadline and the lsp libFuzzer timeouts ([#1248](https://github.com/slopvac/slopvac/issues/1248)) ([97f8d9c](https://github.com/slopvac/slopvac/commit/97f8d9cec72c1cccee87c2ee13fe005296e070a0))
* **fuzz:** write only ASCII file names in config_extends ([#1509](https://github.com/slopvac/slopvac/issues/1509)) ([4aacf2a](https://github.com/slopvac/slopvac/commit/4aacf2ada8be09679e7a0f1bc5fa696ec028ee33))
* **journeys:** check the minimal block in J10 S9 and refresh the J02 index count ([#1312](https://github.com/slopvac/slopvac/issues/1312)) ([f5fdac8](https://github.com/slopvac/slopvac/commit/f5fdac85cf43ffb1ceadd710c22f9379ed0e9061))
* **journeys:** isolate uv and deny egress in the cli-rc-wheel recipe ([#1329](https://github.com/slopvac/slopvac/issues/1329)) ([774f695](https://github.com/slopvac/slopvac/commit/774f695031afcd427be105e415dca0050b0ccc87))
* **journeys:** set REPO, JLIB, JFIX and JDIR in the cli-rc-wheel recipe ([#1290](https://github.com/slopvac/slopvac/issues/1290)) ([391ed37](https://github.com/slopvac/slopvac/commit/391ed3773204fe0b5ee09035e9a0dd7caa514d65))
* **lint:** document the 60-word floor of --max-per-100-words ([#1262](https://github.com/slopvac/slopvac/issues/1262)) ([32a4fac](https://github.com/slopvac/slopvac/commit/32a4face1c5656be3b27f578c5c5aea31ffb5765))
* **lint:** ignore excluded RST files when rst2html is missing ([#1387](https://github.com/slopvac/slopvac/issues/1387)) ([e4136b3](https://github.com/slopvac/slopvac/commit/e4136b3a3b7b44a53ff2a5403154525908648f25))
* **lint:** make --verbose list categories with no findings ([#1266](https://github.com/slopvac/slopvac/issues/1266)) ([9513f4b](https://github.com/slopvac/slopvac/commit/9513f4bb4f271e29c3bb2bd7c43bd5c2cae27f39))
* **lint:** print the written path on the --out report line ([#1311](https://github.com/slopvac/slopvac/issues/1311)) ([857b3ee](https://github.com/slopvac/slopvac/commit/857b3eeb5b7e0244dbbb936569631cd1b4aab48a))
* **lint:** refuse --fix --diff-base on assume-unchanged or skip-worktree entries ([#1272](https://github.com/slopvac/slopvac/issues/1272)) ([c170c3a](https://github.com/slopvac/slopvac/commit/c170c3a4f11a98abefffae5faebaf568c29900b3))
* **lint:** report terms read refusals with terms-io and terms-file-too-large ([#1213](https://github.com/slopvac/slopvac/issues/1213)) ([1da1183](https://github.com/slopvac/slopvac/commit/1da1183b356e167a724709531f1d15f25edfe3e7))
* **lsp,config:** escape hover matched text and skip front matter in HTML for validate ([#1206](https://github.com/slopvac/slopvac/issues/1206)) ([b422c9a](https://github.com/slopvac/slopvac/commit/b422c9aa94464b1e8cb65ed7b8b71678f5c99a0c))
* **lsp:** bound the LSP frame headers and body before reading ([#1222](https://github.com/slopvac/slopvac/issues/1222)) ([78f68d3](https://github.com/slopvac/slopvac/commit/78f68d3c57501e4f016406defad15d2a17fb4264))
* **lsp:** bound the values a frame body decodes to ([#1269](https://github.com/slopvac/slopvac/issues/1269)) ([3aebf98](https://github.com/slopvac/slopvac/commit/3aebf98ed8d6f881664fcb268e1c2846d5c912b3))
* **lsp:** evict one cold cache entry and skip unparseable allow quick fixes ([#1525](https://github.com/slopvac/slopvac/issues/1525)) ([950675f](https://github.com/slopvac/slopvac/commit/950675f5d2c2af06d0fce6765d7be1e506c731aa))
* **lsp:** keep the cause of an initialize result serialization failure ([#1403](https://github.com/slopvac/slopvac/issues/1403)) ([52f2c0d](https://github.com/slopvac/slopvac/commit/52f2c0d9849c51e1cd8ba4972cf6b9d7701a7f60))
* **lsp:** recognise config dependency events for non-UTF-8 paths ([#1517](https://github.com/slopvac/slopvac/issues/1517)) ([8603d7f](https://github.com/slopvac/slopvac/commit/8603d7f5ec7084444b9c3fbddb88641f7f951f84))
* **migrate:** check locale values against the 3.0 enum ([#1278](https://github.com/slopvac/slopvac/issues/1278)) ([43297fc](https://github.com/slopvac/slopvac/commit/43297fc997221b46c77370415473617855c82b23))
* **migrate:** find directives after a closed fence in CR-only documents ([#1291](https://github.com/slopvac/slopvac/issues/1291)) ([e3ec898](https://github.com/slopvac/slopvac/commit/e3ec8989650e4eca16bb3b5d000dea94270f65cc))
* **migrate:** honour exclude and repository bounds when scanning documents ([#1280](https://github.com/slopvac/slopvac/issues/1280)) ([05277b3](https://github.com/slopvac/slopvac/commit/05277b3455342967ada9a5de55a95ffc1d073d6f))
* **migrate:** key provenance by path parts, not a dotted string ([#1293](https://github.com/slopvac/slopvac/issues/1293)) ([fa43eff](https://github.com/slopvac/slopvac/commit/fa43eff3d0f611b8ddcee96d3421ffb4154388a1))
* **migrate:** lint both sides with terms, blocklists, exclude and a 2.x normal baseline ([#1359](https://github.com/slopvac/slopvac/issues/1359)) ([31e58c1](https://github.com/slopvac/slopvac/commit/31e58c1ca87ce157f989d36c02b6b4dbbb15eb55))
* **migrate:** locate a wrong-typed field in an inline blocklist entries array ([#1474](https://github.com/slopvac/slopvac/issues/1474)) ([7c61a64](https://github.com/slopvac/slopvac/commit/7c61a6436bdf7d56fa0704fbc569b2ebd663f28e))
* **migrate:** place 2.x comments and blank lines where they read; test directive placement ([#1488](https://github.com/slopvac/slopvac/issues/1488)) ([6a387a2](https://github.com/slopvac/slopvac/commit/6a387a28b1e7f21d20cd45d970b40c1a3d894e96))
* **migrate:** point removal notices at the release-tagged removed-rules.toml ([#1300](https://github.com/slopvac/slopvac/issues/1300)) ([6299da3](https://github.com/slopvac/slopvac/commit/6299da3ddb611a6c5b9e45788b54a27330c36170))
* **migrate:** recognise steering markers only outside code, via the shared scanner ([#1273](https://github.com/slopvac/slopvac/issues/1273)) ([19425a3](https://github.com/slopvac/slopvac/commit/19425a3d31f32c86ca59113edb00808ad5dcc9ed))
* **migrate:** refuse a plugin list in a config above the project root ([#1391](https://github.com/slopvac/slopvac/issues/1391)) ([64028a1](https://github.com/slopvac/slopvac/commit/64028a15af86c358d6d878e36654be413ca8aeda))
* **migrate:** refuse symlinked directories in extends paths and check links before the root-config load ([#1323](https://github.com/slopvac/slopvac/issues/1323)) ([c6eb713](https://github.com/slopvac/slopvac/commit/c6eb713e0163149851dc99c6dc211ca852cc712c))
* **migrate:** show project-relative paths in backup errors ([#1303](https://github.com/slopvac/slopvac/issues/1303)) ([68d96b5](https://github.com/slopvac/slopvac/commit/68d96b551850332a266adc02224b4d29f51d304e))
* **out:** decide links below the cwd by directory identity ([#1289](https://github.com/slopvac/slopvac/issues/1289)) ([d33c93c](https://github.com/slopvac/slopvac/commit/d33c93c9ea0b7f6605f56f36d2eb2554c046795e))
* **parse:** contain third-party parser panics and unwind in release ([#1231](https://github.com/slopvac/slopvac/issues/1231)) ([137f4d0](https://github.com/slopvac/slopvac/commit/137f4d0c417d4130c68782c0c8d3e556a62c916a))
* **parse:** find the open SVG element when a table moved it out ([#1320](https://github.com/slopvac/slopvac/issues/1320)) ([a165f79](https://github.com/slopvac/slopvac/commit/a165f790d84cdb223483b9435be37b0e240544b1))
* **perf:** give missing measurement tooling its own exit status ([#1427](https://github.com/slopvac/slopvac/issues/1427)) ([f3678b9](https://github.com/slopvac/slopvac/commit/f3678b9a7003d7ae5d43da6f3992dfc79ae293b5))
* **plugins:** add a path code plugin whose command keeps its execute bit ([#1267](https://github.com/slopvac/slopvac/issues/1267)) ([95ebacb](https://github.com/slopvac/slopvac/commit/95ebacb8eea50df6b33f6b1c6c52ef6a0be716bf))
* **plugins:** advise correcting an untagged OCI reference below the provenance floor ([#1508](https://github.com/slopvac/slopvac/issues/1508)) ([26d0484](https://github.com/slopvac/slopvac/commit/26d0484fd5d148a102e84c6caf9d85ff4d230081))
* **plugins:** apply the 256 KiB manifest cap when add and update read a manifest ([#1521](https://github.com/slopvac/slopvac/issues/1521)) ([f9a6b0e](https://github.com/slopvac/slopvac/commit/f9a6b0e89026416f69df6423ba3b1dcd067f688c))
* **plugins:** cap slopvac_api at u32 and bound the manifest schema to the loader ([#1223](https://github.com/slopvac/slopvac/issues/1223)) ([facb889](https://github.com/slopvac/slopvac/commit/facb889ac589cd887297cfee7dedb936a6884d9f))
* **plugins:** check every offered hook against the manifest and settle error-code ownership ([#1211](https://github.com/slopvac/slopvac/issues/1211)) ([c37375a](https://github.com/slopvac/slopvac/commit/c37375aca7fce32659795471564150f504bc1962))
* **plugins:** check macOS ACLs on run-directory ancestors ([#1227](https://github.com/slopvac/slopvac/issues/1227)) ([8564fb3](https://github.com/slopvac/slopvac/commit/8564fb3459e44601cff15caff75b3603d7aedf6e))
* **plugins:** correct the plugins trust help to match the contract ([#1277](https://github.com/slopvac/slopvac/issues/1277)) ([3afa42f](https://github.com/slopvac/slopvac/commit/3afa42f37f2593a7cc61cbd609d5db151ee52545))
* **plugins:** create staging directories with mode 0700 under umask 0177 ([#1282](https://github.com/slopvac/slopvac/issues/1282)) ([33deb2e](https://github.com/slopvac/slopvac/commit/33deb2eeba7ed1139f0347c47722b7fbc74c41f1))
* **plugins:** dedupe recipe paths with the shared collision keys ([#1404](https://github.com/slopvac/slopvac/issues/1404)) ([dc292a7](https://github.com/slopvac/slopvac/commit/dc292a7130e5157284bd33bbf5f698f870466438))
* **plugins:** delete quarantined trees after a retention period ([#1408](https://github.com/slopvac/slopvac/issues/1408)) ([06abcf4](https://github.com/slopvac/slopvac/commit/06abcf4323713dcf3e08754d62390401546bb799))
* **plugins:** describe the provenance floor waiver apart from signature acceptance ([#1530](https://github.com/slopvac/slopvac/issues/1530)) ([6d24fd2](https://github.com/slopvac/slopvac/commit/6d24fd28a36b24a4ebee3aeff9143bbb5633a69c))
* **plugins:** forward the path-free catalog text on a refused update ([#1432](https://github.com/slopvac/slopvac/issues/1432)) ([5c27dbe](https://github.com/slopvac/slopvac/commit/5c27dbe3fd335464b4d6dc9b9d54ecb9f20b1a76))
* **plugins:** keep a blob that another process replaces after the second check ([#1322](https://github.com/slopvac/slopvac/issues/1322)) ([75150ce](https://github.com/slopvac/slopvac/commit/75150ce4dcbf70728735e0a203953704eeb60ff4))
* **plugins:** keep a scrubbed io cause on SyncError::Source ([#1417](https://github.com/slopvac/slopvac/issues/1417)) ([d82aec6](https://github.com/slopvac/slopvac/commit/d82aec6e5e06bf284ffc5c39eab7efe2881cd32b))
* **plugins:** keep macOS clippy clean in the run_copy tests ([#1501](https://github.com/slopvac/slopvac/issues/1501)) ([82b4f25](https://github.com/slopvac/slopvac/commit/82b4f25e46d0aa27dd8ea534f3fd0a69f7622be9))
* **plugins:** keep rejected digests out of errors and start helpers under their tool name ([#1207](https://github.com/slopvac/slopvac/issues/1207)) ([771edae](https://github.com/slopvac/slopvac/commit/771edae30008841e168f80025d6ec2bdc0dec1ce))
* **plugins:** keep the caller's error code in RunError reports, one entry per code ([#1459](https://github.com/slopvac/slopvac/issues/1459)) ([c94ff8f](https://github.com/slopvac/slopvac/commit/c94ff8f5957d35e2211c32b2e0e7d28e17065b62))
* **plugins:** keep the revocation rollback floor when the cache is damaged ([#1212](https://github.com/slopvac/slopvac/issues/1212)) ([95c2d71](https://github.com/slopvac/slopvac/commit/95c2d710ed0b7bf6d232f933756f8b8574a1134f))
* **plugins:** keep unverified key ids and namespaces out of trust errors ([#1208](https://github.com/slopvac/slopvac/issues/1208)) ([4b8b422](https://github.com/slopvac/slopvac/commit/4b8b422dd236df45a7c6f2619f0a341ea3ffb632))
* **plugins:** let plugins new follow the umask for scaffolded files ([#1325](https://github.com/slopvac/slopvac/issues/1325)) ([483552b](https://github.com/slopvac/slopvac/commit/483552b62ad3e3453cbd87524b506f89c567d417))
* **plugins:** make every store directory 0700 after the umask ([#1302](https://github.com/slopvac/slopvac/issues/1302)) ([c659105](https://github.com/slopvac/slopvac/commit/c65910598d84957ff53c3fcc2c749a9e57d2be30))
* **plugins:** mark SignError non_exhaustive ([#1378](https://github.com/slopvac/slopvac/issues/1378)) ([6affaeb](https://github.com/slopvac/slopvac/commit/6affaeb8e0905ad5d3caaf4dfced421d7630bcf2))
* **plugins:** open the trust snapshot, plugins status and path archive copy through handles ([#1478](https://github.com/slopvac/slopvac/issues/1478)) ([9fd8a09](https://github.com/slopvac/slopvac/commit/9fd8a09d8b1fcf175e9e85844ae0e5492fbd8605))
* **plugins:** read the default index without an inherited registry login ([#1313](https://github.com/slopvac/slopvac/issues/1313)) ([3ca2bd4](https://github.com/slopvac/slopvac/commit/3ca2bd48cdfb26c2836faf16daafb432776fa38c))
* **plugins:** recover a quarantine that holds a directory closed to its owner ([#1470](https://github.com/slopvac/slopvac/issues/1470)) ([660bea3](https://github.com/slopvac/slopvac/commit/660bea307fa3023f49be105bcc42aaa10f3156ee))
* **plugins:** refresh the revocation list before plugins search reads the first-party index ([#1220](https://github.com/slopvac/slopvac/issues/1220)) ([048df40](https://github.com/slopvac/slopvac/commit/048df4091849f73f70c6a636aab7a6e6de1c5c19))
* **plugins:** refuse a trust key file that carries an access control list ([#1214](https://github.com/slopvac/slopvac/issues/1214)) ([2453705](https://github.com/slopvac/slopvac/commit/2453705b9c5064bb11e47b00e3ad96f51f4ec14e))
* **plugins:** refuse an index whose entries are out of order ([#1205](https://github.com/slopvac/slopvac/issues/1205)) ([009a02d](https://github.com/slopvac/slopvac/commit/009a02d79a5dd20cf5533a748153ae9bc2833951))
* **plugins:** refuse to replace a file that carries a POSIX access ACL ([#1455](https://github.com/slopvac/slopvac/issues/1455)) ([6be0e07](https://github.com/slopvac/slopvac/commit/6be0e07c6c8415c422e3003e23570eb89ac2cf68))
* **plugins:** report setup failures with plugins-setup-failed ([#1204](https://github.com/slopvac/slopvac/issues/1204)) ([a4b8614](https://github.com/slopvac/slopvac/commit/a4b86144f3a15b4886a002ad8f9acdc93ff4eefc))
* **plugins:** resolve an in-place plugin directory through handle-relative opens ([#1450](https://github.com/slopvac/slopvac/issues/1450)) ([112c788](https://github.com/slopvac/slopvac/commit/112c788a8198db7e59f01ef3a4db50af4af4c795))
* **plugins:** show the pin hint when trust finds no user pin for a pair ([#1460](https://github.com/slopvac/slopvac/issues/1460)) ([9780c63](https://github.com/slopvac/slopvac/commit/9780c63ca477b7650b1b94cf3290a8cc20f928bd))
* **plugins:** sync refusal hints for a dropped signature and a non-UTF-8 signature ([#1518](https://github.com/slopvac/slopvac/issues/1518)) ([90265dd](https://github.com/slopvac/slopvac/commit/90265ddc0bf8a63726127625e4ad533a5ecfdf34))
* **plugins:** trust help names the provenance floor; doctor shows the downgrade remedy ([#1315](https://github.com/slopvac/slopvac/issues/1315)) ([f0fe6ac](https://github.com/slopvac/slopvac/commit/f0fe6ac30023a1e0f9eed3dd90ab6ab174535673))
* **plugins:** validate checks that the manifest command is a plugin file ([#1352](https://github.com/slopvac/slopvac/issues/1352)) ([026ce43](https://github.com/slopvac/slopvac/commit/026ce43b9a8dc66abc85de174d0e95b606936d33))
* **plugins:** widen the apply deny list to the O7 CI and hook entries ([#1390](https://github.com/slopvac/slopvac/issues/1390)) ([749bb48](https://github.com/slopvac/slopvac/commit/749bb48647104f83286cc199e8e86a0c2021576e))
* **python:** point the reference's repo URLs at the slopvac org ([#1366](https://github.com/slopvac/slopvac/issues/1366)) ([4494a4c](https://github.com/slopvac/slopvac/commit/4494a4cbdec23fe9114c7f812596a04183a82071))
* **release-gate:** reject unknown pending.toml keys; matrix sees param and inherited skips ([#1497](https://github.com/slopvac/slopvac/issues/1497)) ([d729fc3](https://github.com/slopvac/slopvac/commit/d729fc34ff314a64be6a900c703a7abfd76bb9de))
* **release-gate:** share one strict pending.toml reader, read gate inputs as bytes, and drop duplicate checks ([#1486](https://github.com/slopvac/slopvac/issues/1486)) ([1fb9eb1](https://github.com/slopvac/slopvac/commit/1fb9eb1708e266afeec625983d38d3dee76a66bf))
* **release:** keep fuzz fixtures and seeds out of the source archive ([#1507](https://github.com/slopvac/slopvac/issues/1507)) ([e62c76a](https://github.com/slopvac/slopvac/commit/e62c76a4876de7c1f2f3e2ecbfca95e1e3723eec))
* **release:** single-space plugin release PR titles ([#1326](https://github.com/slopvac/slopvac/issues/1326)) ([7d781e0](https://github.com/slopvac/slopvac/commit/7d781e07e420da12a4332db78250d6fe9d6ce12a))
* **release:** stable tag needs a compat test that ran and passed ([#1360](https://github.com/slopvac/slopvac/issues/1360)) ([acd3708](https://github.com/slopvac/slopvac/commit/acd370868d9f0c2d125d73a410f7de1bbece1a8b))
* **review:** keep a redacted cause when the provider's plugin layer fails ([#1241](https://github.com/slopvac/slopvac/issues/1241)) ([0480d53](https://github.com/slopvac/slopvac/commit/0480d535d087fbc26d80f53dd490d497f51795be))
* **review:** keep provider model names on one line and pin the trust-env order ([#1202](https://github.com/slopvac/slopvac/issues/1202)) ([46935f9](https://github.com/slopvac/slopvac/commit/46935f9ec40bf830cd2dcc91386d1aa73a9019e6))
* **rules-fixtures:** parse generate.py flags with argparse ([#1379](https://github.com/slopvac/slopvac/issues/1379)) ([6353760](https://github.com/slopvac/slopvac/commit/63537608687e9e1b2b4716b482a99a3b41c32088))
* **rules:** a message text no longer repeats its code ([#1534](https://github.com/slopvac/slopvac/issues/1534)) ([42ebe38](https://github.com/slopvac/slopvac/commit/42ebe38537c95de9e10b91170f84232b89f03795))
* **rules:** leave off judgement rules out of the Markdown checklist ([#1355](https://github.com/slopvac/slopvac/issues/1355)) ([0ce4802](https://github.com/slopvac/slopvac/commit/0ce480236ad6a2aaed3cffbf70d7ec5165c234d4))
* **rules:** list a genre's inherited recommendations under --genre ([#1306](https://github.com/slopvac/slopvac/issues/1306)) ([ac0d24c](https://github.com/slopvac/slopvac/commit/ac0d24cfd53c053e7dacaa954ce5e44caa060801))
* **sanitize:** keep a literal \u{..} distinct from an escaped character in code spans ([#1297](https://github.com/slopvac/slopvac/issues/1297)) ([2527ef8](https://github.com/slopvac/slopvac/commit/2527ef87779ca0dd890b429f36f9f0173fcc4086))
* **sanitize:** tell typed \u{..} from an escaped character in code spans ([#1321](https://github.com/slopvac/slopvac/issues/1321)) ([6a1cc3f](https://github.com/slopvac/slopvac/commit/6a1cc3f17d4900f819f95cdf993c147704b1a320))
* **schemas:** name the slopvac tap in doctor-report samples ([#1494](https://github.com/slopvac/slopvac/issues/1494)) ([7fc6941](https://github.com/slopvac/slopvac/commit/7fc6941347afcf5b4e9937b7f82f1f729e904d4b))
* **schemas:** name the slopvac tap in doctor-report samples and drop a stale pattern length from policies.md ([7fc6941](https://github.com/slopvac/slopvac/commit/7fc6941347afcf5b4e9937b7f82f1f729e904d4b))
* **schemas:** spell out the whitespace class of the extra-index source pattern ([#1405](https://github.com/slopvac/slopvac/issues/1405)) ([332ae6a](https://github.com/slopvac/slopvac/commit/332ae6a9bf8f36881a6d8c8e4633cbd5fa693248))
* small follow-ups (config label behind link/.., style-too-large text, migrate drift) ([#1529](https://github.com/slopvac/slopvac/issues/1529)) ([1aee216](https://github.com/slopvac/slopvac/commit/1aee216093bb7288caaec2a84717b35d8e9e803f))
* **terms:** apply declared terms to the spelling rule in rules, explain and the language server ([#1240](https://github.com/slopvac/slopvac/issues/1240)) ([28f8130](https://github.com/slopvac/slopvac/commit/28f8130d4c3676a8edaf76bcbfaedced64b5ac61))
* **terms:** count words in HTML as inference evidence in suggest ([#1342](https://github.com/slopvac/slopvac/issues/1342)) ([2a1b34a](https://github.com/slopvac/slopvac/commit/2a1b34a529d310359745c0c08b9afc45511b0561))
* **terms:** exempt a span only when the casing winner accepts it ([#1243](https://github.com/slopvac/slopvac/issues/1243)) ([ea9b69e](https://github.com/slopvac/slopvac/commit/ea9b69edd35eb512895d16d7ea23260ee474e544))
* **terms:** trim a Vale list line before the comment test ([#1239](https://github.com/slopvac/slopvac/issues/1239)) ([15c6691](https://github.com/slopvac/slopvac/commit/15c6691a6e4cfc95f01a463804221ac2796ede4c))
* **text:** keep a code span from opening a sentence after U+001C-U+001F ([#1319](https://github.com/slopvac/slopvac/issues/1319)) ([c6084b3](https://github.com/slopvac/slopvac/commit/c6084b362863bd058491e01db722ce5a9eec1a3d))
* **update:** refuse a version probe document that is not valid UTF-8 ([#1393](https://github.com/slopvac/slopvac/issues/1393)) ([ead1f0a](https://github.com/slopvac/slopvac/commit/ead1f0aac88b7f4375ca6ef58f42f70ea59d7082))
* **update:** skip the update check and notice in a development build ([#1481](https://github.com/slopvac/slopvac/issues/1481)) ([2040cc4](https://github.com/slopvac/slopvac/commit/2040cc479e57b1d87c5946a8dcb057403111cffd))
* **update:** sync new parent directories on the first notice-cache write ([#1414](https://github.com/slopvac/slopvac/issues/1414)) ([0568fbe](https://github.com/slopvac/slopvac/commit/0568fbec7cc7d8113212f3b38eb772d0db1d7223))
* **validate:** refuse a genre that no layer registers ([#1264](https://github.com/slopvac/slopvac/issues/1264)) ([ab18bea](https://github.com/slopvac/slopvac/commit/ab18beaf3408b631543c92d68df6ec249441eabc))
* **validate:** say a named .htm file still honours config exclusions ([#1298](https://github.com/slopvac/slopvac/issues/1298)) ([ed5d5c7](https://github.com/slopvac/slopvac/commit/ed5d5c7e1fc1ac5db200baa465aa15e78a3e763e))
* **validate:** walk the same documents as lint ([#1284](https://github.com/slopvac/slopvac/issues/1284)) ([12a970f](https://github.com/slopvac/slopvac/commit/12a970fe6f3f13f7c428183c47e47b6ad2e1cd50))


### Performance

* **lsp:** carry the genre-detection parse into the lint ([#1472](https://github.com/slopvac/slopvac/issues/1472)) ([1783fbe](https://github.com/slopvac/slopvac/commit/1783fbe9e3a03b550338f7e434155e53832586d7))
* **plugins:** scan harness body marks once per apply entry ([#1398](https://github.com/slopvac/slopvac/issues/1398)) ([9e774f1](https://github.com/slopvac/slopvac/commit/9e774f156209b2e1108527198ad0419556334c5e))


### Refactors

* **agents:** find the guidance source file through LoadedConfig::project_setting ([0196ab2](https://github.com/slopvac/slopvac/commit/0196ab2063c6d80f5044c506f7c77641d10f2985))
* **agents:** use LoadedConfig::project_setting for the guidance source file ([#1294](https://github.com/slopvac/slopvac/issues/1294)) ([0196ab2](https://github.com/slopvac/slopvac/commit/0196ab2063c6d80f5044c506f7c77641d10f2985))
* **config:** name profile and exclude defaults, derive the index.extra limit text ([#1411](https://github.com/slopvac/slopvac/issues/1411)) ([4640f42](https://github.com/slopvac/slopvac/commit/4640f42965de0c4a0e797e745510a218be9ad617))
* **engine:** share one diagram-eligibility predicate between metric dispatch and not-run notices ([#1491](https://github.com/slopvac/slopvac/issues/1491)) ([2294900](https://github.com/slopvac/slopvac/commit/2294900f1a15bdbff2feece434ae2e7a7d3b22cd))
* **engine:** write fixes through slopvac-fs write_atomic_with ([#1384](https://github.com/slopvac/slopvac/issues/1384)) ([42ea8cc](https://github.com/slopvac/slopvac/commit/42ea8cc757052e86a55d90e27d517be23042b137))
* **migrate,terms:** take the terms file-too-large code from the catalog accessor ([#1520](https://github.com/slopvac/slopvac/issues/1520)) ([013a587](https://github.com/slopvac/slopvac/commit/013a5874d664d682e837128cdc68e0aaf3b67136))
* **migrate:** look up the blocklist refusal line once ([#1309](https://github.com/slopvac/slopvac/issues/1309)) ([726fe19](https://github.com/slopvac/slopvac/commit/726fe19594711f7da526aab1ff3924107272f59b))
* **migrate:** look up the refusal line once in check_blocklist_layout ([726fe19](https://github.com/slopvac/slopvac/commit/726fe19594711f7da526aab1ff3924107272f59b))
* **plugins:** one home for the process-group calls; pin report step 4 by equality ([#1483](https://github.com/slopvac/slopvac/issues/1483)) ([0f98bd4](https://github.com/slopvac/slopvac/commit/0f98bd4bf525ac145c92f3d145cf945001eed9dc))
* **plugins:** use slopvac_model::is_slug for signed names ([#1375](https://github.com/slopvac/slopvac/issues/1375)) ([0961f7f](https://github.com/slopvac/slopvac/commit/0961f7fe3ab83f5fc18017c679e4c24098c891c0))


### Documentation

* **0003:** run validation round 1 on rc.7 ([#1336](https://github.com/slopvac/slopvac/issues/1336)) ([414eabe](https://github.com/slopvac/slopvac/commit/414eabecd21a48eb6cde22e366bea0460cd6b917))
* add plugin, publishing, reviewdog, output format and eval guides ([#1343](https://github.com/slopvac/slopvac/issues/1343)) ([5a198b0](https://github.com/slopvac/slopvac/commit/5a198b01caf9b3e478dba5ce41f9fe6ed2d4ed4d))
* **contract:** check only known hook kinds against the manifest and scope corpus agreement ([#1254](https://github.com/slopvac/slopvac/issues/1254)) ([3bc33df](https://github.com/slopvac/slopvac/commit/3bc33dfcacd3ffd6136af1f80d6aaf2bc0180ce7))
* **contract:** claims budget row names distinct nonempty lowercased literals and a conservative bound ([#1341](https://github.com/slopvac/slopvac/issues/1341)) ([98f82eb](https://github.com/slopvac/slopvac/commit/98f82ebb757bd8e5982582283e7d62dd1e37b9c2))
* **contract:** column rule for a finding without a span ([#1276](https://github.com/slopvac/slopvac/issues/1276)) ([e90b4ee](https://github.com/slopvac/slopvac/commit/e90b4ee05c706e5ca8688d413ea2c6dee148ba18))
* **contract:** level of a losing entry is still validated; name the TypeSpec standard ([c4435a0](https://github.com/slopvac/slopvac/commit/c4435a022f67e736b30e7f9d5ebf95df0d4c8664))
* **contract:** name PlanOptions::allow_sensitive in O7 ([#1401](https://github.com/slopvac/slopvac/issues/1401)) ([fa9adfb](https://github.com/slopvac/slopvac/commit/fa9adfb2b67c91e4551b1ac34b6a27abbfe591de))
* **contract:** name plugins search in the revocation fetch sentence ([#1226](https://github.com/slopvac/slopvac/issues/1226)) ([37e30fe](https://github.com/slopvac/slopvac/commit/37e30fe49563136c0feb219c1bf4930438f2ae8f))
* **contract:** publish the finding-severity mapping per output format ([#1271](https://github.com/slopvac/slopvac/issues/1271)) ([d27433c](https://github.com/slopvac/slopvac/commit/d27433ce9f66ddbd8fb090f00b9b99963af602f2))
* **contract:** refresh threat-model test status and R2 residuals ([#1268](https://github.com/slopvac/slopvac/issues/1268)) ([f7f5d7d](https://github.com/slopvac/slopvac/commit/f7f5d7de86f7cfda4cd7719225deff4766770206))
* **contract:** set verification requirements for the four install channels ([#1370](https://github.com/slopvac/slopvac/issues/1370)) ([e6c15b7](https://github.com/slopvac/slopvac/commit/e6c15b76c1ba2113db75f455678969133a79fea0))
* **contract:** widen plugin-hash-mismatch row to snapshot refusals ([#1447](https://github.com/slopvac/slopvac/issues/1447)) ([ed2f250](https://github.com/slopvac/slopvac/commit/ed2f25033b6cc30c6e45c9564111bbdc160502c5))
* correct release order, admin bypass and Action permissions ([#1477](https://github.com/slopvac/slopvac/issues/1477)) ([7a36518](https://github.com/slopvac/slopvac/commit/7a36518acab91aa95b6fbf300682596e5b5d38d9))
* **diagrams:** state that PNG diagram labels get the prose rules, not the diagram rules ([#1310](https://github.com/slopvac/slopvac/issues/1310)) ([1a69b32](https://github.com/slopvac/slopvac/commit/1a69b325d764c076541d709a41b07e58bdfd6135))
* document setup --agent and the regex dev edge ([#1523](https://github.com/slopvac/slopvac/issues/1523)) ([793bba1](https://github.com/slopvac/slopvac/commit/793bba156ab9b655047eb867fe35ec9f406b6655))
* **engineering:** note the index reader-only conformance cases ([#1246](https://github.com/slopvac/slopvac/issues/1246)) ([7eca99b](https://github.com/slopvac/slopvac/commit/7eca99be4dbe75dbbf2f5cfcfde3c19a0823d39c))
* **engineering:** record departure for diagram work-counter tests ([#1410](https://github.com/slopvac/slopvac/issues/1410)) ([e3c4855](https://github.com/slopvac/slopvac/commit/e3c4855b7c4c4f0c007a1bf2ae5ccffb97362b3f))
* **engineering:** record test-binary clippy allows as an approved departure ([#1454](https://github.com/slopvac/slopvac/issues/1454)) ([2232cd8](https://github.com/slopvac/slopvac/commit/2232cd85900a7c68888214064b15d2eac16a10af))
* **engineering:** record the plugin index and lockfile schema-only departure ([#1489](https://github.com/slopvac/slopvac/issues/1489)) ([67e978c](https://github.com/slopvac/slopvac/commit/67e978ccf5b83103a59cac4e0b707f4a655d80bb))
* fix gate --candidate examples and evals interval claim ([#1317](https://github.com/slopvac/slopvac/issues/1317)) ([90e6991](https://github.com/slopvac/slopvac/commit/90e6991962ca1a72847ba65aa5803172a2b3205d))
* **journeys:** mark JV-0002 fixed by [#1199](https://github.com/slopvac/slopvac/issues/1199) ([#1230](https://github.com/slopvac/slopvac/issues/1230)) ([ef8c114](https://github.com/slopvac/slopvac/commit/ef8c1143523782e2fc928732a4bb64d09d8e0165))
* **journeys:** run J01 and J03 terminal steps on macOS and Linux ([#1288](https://github.com/slopvac/slopvac/issues/1288)) ([4083242](https://github.com/slopvac/slopvac/commit/4083242b4c9b9713864c35d1c7cf6d172ba622e3))
* **journeys:** run the egress-dependent Known-gap steps under the DENY wrapper ([#1482](https://github.com/slopvac/slopvac/issues/1482)) ([efb1ddf](https://github.com/slopvac/slopvac/commit/efb1ddf51a30ecece2bc8d731fd115665df097d1))
* **journeys:** state whether steps share a session (R0J-002) ([#1295](https://github.com/slopvac/slopvac/issues/1295)) ([74e550d](https://github.com/slopvac/slopvac/commit/74e550df748ff4a04bc60cfd253d1b42af881b43))
* **journeys:** write the diagram, binary input, migration, CI, install and reference journeys ([#1200](https://github.com/slopvac/slopvac/issues/1200)) ([75e5908](https://github.com/slopvac/slopvac/commit/75e5908e6ceb6c75c2497660fcc3ca24341e564c))
* **journeys:** write the lint, config and inspection journeys ([#1194](https://github.com/slopvac/slopvac/issues/1194)) ([05744fb](https://github.com/slopvac/slopvac/commit/05744fb44c0e0f341719140ef96a42d3830dd469))
* **journeys:** write the plugin, language server, agent and report journeys ([#1198](https://github.com/slopvac/slopvac/issues/1198)) ([c5f9543](https://github.com/slopvac/slopvac/commit/c5f9543fbb040ad7c9f8eec9fd8aff20c3089fec))
* **lint:** reword the unknown-level comment in engine_level ([#1394](https://github.com/slopvac/slopvac/issues/1394)) ([46be21a](https://github.com/slopvac/slopvac/commit/46be21ad3d1e7cd082dc1891a8bb46042fe2e2d7))
* **migrate:** document the remaining migrate error codes in the guide ([#1532](https://github.com/slopvac/slopvac/issues/1532)) ([1ae29ba](https://github.com/slopvac/slopvac/commit/1ae29bad6cb9c20083ab46aa342ceaa3747a0147))
* **migrate:** say what migrate prints for a schema_version 3 config ([#1424](https://github.com/slopvac/slopvac/issues/1424)) ([d5c0b31](https://github.com/slopvac/slopvac/commit/d5c0b3123d66560b6daaaad35ac2f11cdd6fc974))
* **migrate:** warn unpinned 2.x root-Action users before 3.0.0 ([#1369](https://github.com/slopvac/slopvac/issues/1369)) ([b75ac03](https://github.com/slopvac/slopvac/commit/b75ac032d336c98c37cca54717145b4cf6024b70))
* note the agents-packs-config direction; rename a pack_presets test ([eb8548e](https://github.com/slopvac/slopvac/commit/eb8548edd72fed961a401549932e0f7f035f4f25))
* **plugins:** cached_layer doc no longer claims plugins update uses it ([#1431](https://github.com/slopvac/slopvac/issues/1431)) ([e448095](https://github.com/slopvac/slopvac/commit/e44809542e5edd7714549a1c949f8fe8d51a5fed))
* **plugins:** drop 'naming the value' from pep440_specifier errors doc ([2e8ed60](https://github.com/slopvac/slopvac/commit/2e8ed60c25358456c22e14be8d8a5e5b0266f6ba))
* **plugins:** drop stale 'naming the value' from pep440_specifier doc ([#1453](https://github.com/slopvac/slopvac/issues/1453)) ([2e8ed60](https://github.com/slopvac/slopvac/commit/2e8ed60c25358456c22e14be8d8a5e5b0266f6ba))
* **plugins:** name the pre-spawn refusals in the plugin-usage summary ([#1433](https://github.com/slopvac/slopvac/issues/1433)) ([000627e](https://github.com/slopvac/slopvac/commit/000627e5db9e265cc44a4a47c130c342eed36d06))
* **plugins:** scope trust 'records nothing' to refusals before the record ([#1292](https://github.com/slopvac/slopvac/issues/1292)) ([6135082](https://github.com/slopvac/slopvac/commit/6135082c6b179df90d978fcb4e8355a9e1784364))
* **readme:** warn unpinned 2.x root Action users that the Action can resolve to 3.0.0 ([#1428](https://github.com/slopvac/slopvac/issues/1428)) ([8abe773](https://github.com/slopvac/slopvac/commit/8abe773646dd2b1737756d312e7c72edad3be815))
* record the plugins-extract edge and the binary wire types ([#1327](https://github.com/slopvac/slopvac/issues/1327)) ([e68a60c](https://github.com/slopvac/slopvac/commit/e68a60c9ccabea32e0b71d9379363d73a7a2cb5f))
* **release:** split peer release-gate texts and qualify snapshot and gate-job claims ([2aa7164](https://github.com/slopvac/slopvac/commit/2aa716494169ee180edd5f4b26aed278f4b7587e))
* **release:** split peer release-gate texts and qualify their claims ([#1479](https://github.com/slopvac/slopvac/issues/1479)) ([2aa7164](https://github.com/slopvac/slopvac/commit/2aa716494169ee180edd5f4b26aed278f4b7587e))
* replace README.md with the 3.0 README ([#1335](https://github.com/slopvac/slopvac/issues/1335)) ([865f002](https://github.com/slopvac/slopvac/commit/865f0027d86e9d85e71e36d33d0939cc17b14d6e))
* **review:** cite O4 for workflow-command guarding and focus the output test ([#1285](https://github.com/slopvac/slopvac/issues/1285)) ([e11f635](https://github.com/slopvac/slopvac/commit/e11f6359fae7615334b9d3009bebf2b106c80db9))
* **review:** cite O4 for workflow-command guarding and keep the output test on output ([e11f635](https://github.com/slopvac/slopvac/commit/e11f6359fae7615334b9d3009bebf2b106c80db9))
* **setup:** describe what setup --remove removes and refuses ([#1242](https://github.com/slopvac/slopvac/issues/1242)) ([08bf6e5](https://github.com/slopvac/slopvac/commit/08bf6e5b64b3900af776d4aba8dd96f55c57fe67))
* **update:** name the revocation root in the RELEASE_KEY_FILE rustdoc ([#1448](https://github.com/slopvac/slopvac/issues/1448)) ([8bf5932](https://github.com/slopvac/slopvac/commit/8bf5932154745cff90c6a45f6464701e028d046a))

## [3.0.0-rc.6](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.5...rc/v3.0.0-rc.6) (2026-12-12)


### Features

* **action:** skip suggestion reviews on Renovate pull requests ([#595](https://github.com/slopvac/slopvac/issues/595)) ([763ed69](https://github.com/slopvac/slopvac/commit/763ed698c5786b542151a9049256839e0d85cdf9))
* **cli:** refuse a binary format both a plugin and a built-in claim ([#1130](https://github.com/slopvac/slopvac/issues/1130)) ([405fdc9](https://github.com/slopvac/slopvac/commit/405fdc9967c67742bbab7805508483c7644611f4))
* **cli:** route a format mapped in [formats] to its binary extractor ([#1139](https://github.com/slopvac/slopvac/issues/1139)) ([6c16618](https://github.com/slopvac/slopvac/commit/6c16618fed18adb97f06159fac687003285e7a1f))
* **config:** validate pack manifests and terms file contents ([#1158](https://github.com/slopvac/slopvac/issues/1158)) ([a7e0341](https://github.com/slopvac/slopvac/commit/a7e0341ed0f9173d1537aa4d5696a6036d7eaaeb))
* **engine:** drop lexicon findings inside multi-word proper names ([#1147](https://github.com/slopvac/slopvac/issues/1147)) ([f10f360](https://github.com/slopvac/slopvac/commit/f10f360eac57e5aa7f4800dac4fd8c318dfae73d))
* **evals:** add a vendor-docs corpus slice with proper-noun labels ([#1143](https://github.com/slopvac/slopvac/issues/1143)) ([342ae0d](https://github.com/slopvac/slopvac/commit/342ae0d511dd2a1da32161ced431e1453ace764a))
* **evals:** lint ui-strings documents on their string values ([#1173](https://github.com/slopvac/slopvac/issues/1173)) ([9805e05](https://github.com/slopvac/slopvac/commit/9805e05de4cee17dc1f9b875b4c5588938f7ce71))
* **evals:** require a complete scan and map core: rule ids in gate ([#1166](https://github.com/slopvac/slopvac/issues/1166)) ([9587b21](https://github.com/slopvac/slopvac/commit/9587b21a6ef7ba3f0b010729d38fb6c7ab375462))
* **evals:** seed at least 10 cases for each finding rule ([#1177](https://github.com/slopvac/slopvac/issues/1177)) ([9d9213c](https://github.com/slopvac/slopvac/commit/9d9213c874c63284e0f920dd18511f7b1073ad50))
* **evals:** tie-break judge and a capped, threshold-ordered spot check ([#1172](https://github.com/slopvac/slopvac/issues/1172)) ([5255e90](https://github.com/slopvac/slopvac/commit/5255e90b8f98d2e2fa11e9e450d1de8d5a7f0f48))
* **evals:** twin parents for every genre, a mistral family and a twin ceiling ([#1169](https://github.com/slopvac/slopvac/issues/1169)) ([792ad10](https://github.com/slopvac/slopvac/commit/792ad1080f99f1f6d9ef8d4abc9e993d7e4c2e4f))
* **fuzz:** campaign fuzz infrastructure and engine targets ([#1167](https://github.com/slopvac/slopvac/issues/1167)) ([5d1f0d3](https://github.com/slopvac/slopvac/commit/5d1f0d379753e96ef92b541dc65280d2b77c1c8c))
* **office:** stop between package parts at the 30 s extraction deadline ([#1129](https://github.com/slopvac/slopvac/issues/1129)) ([6f376d6](https://github.com/slopvac/slopvac/commit/6f376d60b79187e58e409d363e68ff095941c23a))
* **release:** require the release-validation approval for the final candidate ([#1174](https://github.com/slopvac/slopvac/issues/1174)) ([ad3454d](https://github.com/slopvac/slopvac/commit/ad3454d0e05a55debdab62d886c4ecd1aceab550))
* **rules:** add the diagram-label scope and enforce rule scope in diagram dispatch ([#1151](https://github.com/slopvac/slopvac/issues/1151)) ([3360585](https://github.com/slopvac/slopvac/commit/3360585dc3430bb40a0f6b9b7bf331c33ff56855))


### Bug Fixes

* **action:** diff changed files against the merge ref's first parent ([#1162](https://github.com/slopvac/slopvac/issues/1162)) ([88c40e9](https://github.com/slopvac/slopvac/commit/88c40e9088f6793d165021481a4ec795a32ed76f))
* **agents:** align claims segments without scoring every pair ([#1180](https://github.com/slopvac/slopvac/issues/1180)) ([d8e3b11](https://github.com/slopvac/slopvac/commit/d8e3b1100eed1795d01b7d14ecdca32c888861c1))
* **ci:** read no-hand-json growth against the merge base tip ([#1176](https://github.com/slopvac/slopvac/issues/1176)) ([ad4d382](https://github.com/slopvac/slopvac/commit/ad4d382aad718ef75bc222a2be67e9305fd96945))
* **cli:** escape paths and config text in init, agents, terms, severity and plugin messages ([#1136](https://github.com/slopvac/slopvac/issues/1136)) ([fa041a3](https://github.com/slopvac/slopvac/commit/fa041a3455499d528d62c25f9b5ad5b6a8754773))
* **cli:** escape the config origin and typed rule id in rules and explain ([#1182](https://github.com/slopvac/slopvac/issues/1182)) ([d79a067](https://github.com/slopvac/slopvac/commit/d79a067e28ecf338d3ebbb778f78c0156b6a2d2d))
* **cli:** exempt declared single-word terms from the spelling rule ([#1185](https://github.com/slopvac/slopvac/issues/1185)) ([924e290](https://github.com/slopvac/slopvac/commit/924e2907c8ca2a648e196529197c2a509a8cab7c))
* **cli:** refuse a plugin config over its cap with config-too-large ([#1179](https://github.com/slopvac/slopvac/issues/1179)) ([3f05aab](https://github.com/slopvac/slopvac/commit/3f05aabbe3d29a718250721ef86601325ecb6b66))
* **cli:** report the language server's own error codes from slopvac lsp ([#1183](https://github.com/slopvac/slopvac/issues/1183)) ([84559fc](https://github.com/slopvac/slopvac/commit/84559fc3e2123e43b921861f2ff9b9b5548a3b74))
* **comments:** lex heredocs, percent strings and raw strings that hide or fake a comment ([#1152](https://github.com/slopvac/slopvac/issues/1152)) ([595b6e5](https://github.com/slopvac/slopvac/commit/595b6e5c31f66ac4d6db199da4c1adacd239a42a))
* **config:** linear style extends walk and quoted unknown-rule keys ([#1184](https://github.com/slopvac/slopvac/issues/1184)) ([9ba63c9](https://github.com/slopvac/slopvac/commit/9ba63c97de9088cd187b2788ec87e9bb576218fd))
* **context:** tagger budget follow-ups ([#1150](https://github.com/slopvac/slopvac/issues/1150)) ([59f73f2](https://github.com/slopvac/slopvac/commit/59f73f2ee9eb172afafcf3cc4a66813ec6687f42))
* **context:** tell an absent only from an empty one in context gates ([#1133](https://github.com/slopvac/slopvac/issues/1133)) ([09fc0a1](https://github.com/slopvac/slopvac/commit/09fc0a112a9acf33e160809f759daaffd44a83b2))
* **diagrams:** correct label tokens, block notes, CR fences and shared-paragraph tests ([#1142](https://github.com/slopvac/slopvac/issues/1142)) ([19342ec](https://github.com/slopvac/slopvac/commit/19342ec4b8ee453c56070de01671cbced4b12827))
* **diagrams:** count label words without collecting them and treat draw.io breaks as line breaks ([#1170](https://github.com/slopvac/slopvac/issues/1170)) ([7dc6c98](https://github.com/slopvac/slopvac/commit/7dc6c98eed87a5b2c8b1f317639f62de811ea08b))
* **diagrams:** run diagram rule examples and demote prose-restates-labels to an overlap suggestion ([#1164](https://github.com/slopvac/slopvac/issues/1164)) ([5d4adde](https://github.com/slopvac/slopvac/commit/5d4added3d9fa7e4ee95d98b8196cf484981dce9))
* **diagrams:** state that diagram rules ship off, and keep draw.io comments from hiding pages ([#1155](https://github.com/slopvac/slopvac/issues/1155)) ([d6c0d7b](https://github.com/slopvac/slopvac/commit/d6c0d7b85a4f1831305776ce70e6e9f791eafd10))
* **engine:** end composite sentences at block boundaries ([#1156](https://github.com/slopvac/slopvac/issues/1156)) ([eddbf58](https://github.com/slopvac/slopvac/commit/eddbf583402c1c590a61bfb6234b1ef5ca023ade))
* **engine:** resolve a binary container's settings after its genre is chosen ([#1122](https://github.com/slopvac/slopvac/issues/1122)) ([f945407](https://github.com/slopvac/slopvac/commit/f9454071c6b70413dbd20efb746ceae01a67f586))
* **evals:** unwrap a model twin that arrives inside one code fence ([#1178](https://github.com/slopvac/slopvac/issues/1178)) ([cee83ad](https://github.com/slopvac/slopvac/commit/cee83ad0ae7f17f9c7d91e069c40ed30e9608f88))
* **genre:** choose a genre without splitting the document into sentences ([#1141](https://github.com/slopvac/slopvac/issues/1141)) ([65a8f98](https://github.com/slopvac/slopvac/commit/65a8f9836563f430d555c1e54193a0ca997f545c))
* **genre:** keep refusal positions and fix tagger schema descriptions ([#1135](https://github.com/slopvac/slopvac/issues/1135)) ([dca78af](https://github.com/slopvac/slopvac/commit/dca78af6ff11a44b5c43462ebb7c9ef0038c4d0d))
* **genre:** resolve the genre command through the engine and redact unknown front-matter genres ([#1134](https://github.com/slopvac/slopvac/issues/1134)) ([83e0bd8](https://github.com/slopvac/slopvac/commit/83e0bd86507dbf912610382e88f9e3a658e8c471))
* **lint:** exempt cfg(test) modules with other attributes in between ([#1171](https://github.com/slopvac/slopvac/issues/1171)) ([1b1599d](https://github.com/slopvac/slopvac/commit/1b1599d54b892305a18243d0fd6da595c9d2871f))
* **office:** share the XML node budget across a container's parts ([#1117](https://github.com/slopvac/slopvac/issues/1117)) ([e132bec](https://github.com/slopvac/slopvac/commit/e132bec7824b7e98852644389b9de7b6e98a3410))
* **plugins:** a reply in the cancel grace after the hook deadline is a plugin-timeout ([#1120](https://github.com/slopvac/slopvac/issues/1120)) ([3c0fe7b](https://github.com/slopvac/slopvac/commit/3c0fe7baa49800fbc77c5014803382e2de66978e))
* **plugins:** log a reply that matches no waiting request ([#1124](https://github.com/slopvac/slopvac/issues/1124)) ([2287e59](https://github.com/slopvac/slopvac/commit/2287e59374c857ae8dc31ea5f977dcf18866d776))
* **report:** the binary fixture document reads its own per_100_words ([06b9b4e](https://github.com/slopvac/slopvac/commit/06b9b4eaf53c4a2b6566519b563298ec7ae401af))
* **rules:** refuse plugin patterns that scan a long run inside one counted step ([#1127](https://github.com/slopvac/slopvac/issues/1127)) ([48ed489](https://github.com/slopvac/slopvac/commit/48ed489b30da57099f0dc295ffc78c4ae462dfb4))
* **rules:** requirement and negated-antecedent skips for two structure rules ([#1144](https://github.com/slopvac/slopvac/issues/1144)) ([0d853ca](https://github.com/slopvac/slopvac/commit/0d853caa1da3f3adcb1bb48c4c023360a0c48679))
* **rules:** state that paragraph scope reads list items ([#1186](https://github.com/slopvac/slopvac/issues/1186)) ([9efc1cf](https://github.com/slopvac/slopvac/commit/9efc1cf31af4c192043d8bd7c6b2aa24e8fa96e0))
* **sdk:** refuse null for 12 more optional non-null members ([#1121](https://github.com/slopvac/slopvac/issues/1121)) ([b99402c](https://github.com/slopvac/slopvac/commit/b99402c4649912c317da0f6c860cda2aae68865b))
* **site:** override css-what to 8.1.0 for CVE-2026-141399/141400/141401 ([#1145](https://github.com/slopvac/slopvac/issues/1145)) ([394105e](https://github.com/slopvac/slopvac/commit/394105edb02d650004b0f6720ce18b69ef12f023))
* **terms:** keep later eligible spellings for exemption and respect token skips in suggest ([#1181](https://github.com/slopvac/slopvac/issues/1181)) ([30b25a3](https://github.com/slopvac/slopvac/commit/30b25a3ef263c9f18d4df796fbcd4387c7bbb768))
* **text:** start a sentence at a leading code span ([#1137](https://github.com/slopvac/slopvac/issues/1137)) ([165633f](https://github.com/slopvac/slopvac/commit/165633f489767ad26c9385b425476eb21aaf6d6c))


### Performance

* **cli:** read each document when it is dispatched ([#1131](https://github.com/slopvac/slopvac/issues/1131)) ([9093ce1](https://github.com/slopvac/slopvac/commit/9093ce1da1af89a049f6cce95901491ea47bf213))
* **context:** bound context lookups for wide gates and finding contexts ([#1146](https://github.com/slopvac/slopvac/issues/1146)) ([6e2aa15](https://github.com/slopvac/slopvac/commit/6e2aa15f40928dd761c29ecd2d5f2fca4a9c7ac7))
* **rules:** run plugin patterns on the PCRE2 JIT within a JIT code budget ([#1118](https://github.com/slopvac/slopvac/issues/1118)) ([e4c3797](https://github.com/slopvac/slopvac/commit/e4c37976ed19fde11f9aa0e82e273424eb26dda4))


### Documentation

* **contract:** match the threat-model limit table to the extractors on main ([#1126](https://github.com/slopvac/slopvac/issues/1126)) ([dc2c990](https://github.com/slopvac/slopvac/commit/dc2c9903db34ecf936b337b152ab18804713d327))
* **design:** add the 3.0 release-validation spec ([#1161](https://github.com/slopvac/slopvac/issues/1161)) ([6e91b51](https://github.com/slopvac/slopvac/commit/6e91b517da4ff0b0ec49b77d46e39bd914c1221c))
* **journeys:** scaffold the release-validation journeys and inventory ([#1175](https://github.com/slopvac/slopvac/issues/1175)) ([3a7dbca](https://github.com/slopvac/slopvac/commit/3a7dbca93d840ac5bacefb16e8130a2dbdb6f71e))

## [3.0.0-rc.5](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.4...rc/v3.0.0-rc.5) (2026-12-09)


### Features

* **cli:** route binary containers through the engine ([#1071](https://github.com/slopvac/slopvac/issues/1071)) ([2cc9e18](https://github.com/slopvac/slopvac/commit/2cc9e183720def5d5d9db56518832fa97b136350))
* **engine:** declared terms exempt their spans from lexical rules ([#1076](https://github.com/slopvac/slopvac/issues/1076)) ([5bd06df](https://github.com/slopvac/slopvac/commit/5bd06dfbe08323d6bf387ce8e3afac7015d8abbe))
* **engine:** register slopvac-office as the built-in Office and ODF extractor ([#1086](https://github.com/slopvac/slopvac/issues/1086)) ([9235947](https://github.com/slopvac/slopvac/commit/9235947badaaa7f21238a2f4ae60debf962eb1c2))
* **model:** carry an optional origin kind into SARIF ([#1084](https://github.com/slopvac/slopvac/issues/1084)) ([2e1ffa0](https://github.com/slopvac/slopvac/commit/2e1ffa048040dc7a0e36566e4b5a690f32b9e22f))
* **office:** extract odt, odp and ods text ([#1062](https://github.com/slopvac/slopvac/issues/1062)) ([cc8a52c](https://github.com/slopvac/slopvac/commit/cc8a52cec4a2e902703bfb79a8db16799a84b244))
* **office:** mark office segments as XML elements ([#1101](https://github.com/slopvac/slopvac/issues/1101)) ([83a5f1d](https://github.com/slopvac/slopvac/commit/83a5f1deeec9cb20d23f713ac872060a42f20bd6))
* **office:** read pptx master and layout shapes ([#1092](https://github.com/slopvac/slopvac/issues/1092)) ([57c8f21](https://github.com/slopvac/slopvac/commit/57c8f21851c7fe653a20e5bcfb8f7d1d3dcb3f9e))
* **office:** read xlsx drawing and chart text ([#1093](https://github.com/slopvac/slopvac/issues/1093)) ([319944b](https://github.com/slopvac/slopvac/commit/319944b1b53ea060622b6cb6e0d6fc3cbf7a3b95))
* **plugins:** add --json output to outdated, search and publish ([#1049](https://github.com/slopvac/slopvac/issues/1049)) ([a4ff9f9](https://github.com/slopvac/slopvac/commit/a4ff9f96b1f00367e941c1d644d9efb40f0c10d7))
* **plugins:** lock path, https and git sources in plugins add ([#1053](https://github.com/slopvac/slopvac/issues/1053)) ([aab287b](https://github.com/slopvac/slopvac/commit/aab287ba3256171508f608cd14b49fc1be0cb4f5))
* **terms:** suggest proper nouns through rule-propernoun ([#1063](https://github.com/slopvac/slopvac/issues/1063)) ([8700f3d](https://github.com/slopvac/slopvac/commit/8700f3d627da7b59127806097d09992e1515d72b))


### Bug Fixes

* **cli:** rules, explain and front matter refuse the names lint refuses ([#1057](https://github.com/slopvac/slopvac/issues/1057)) ([4062ac1](https://github.com/slopvac/slopvac/commit/4062ac1d3e1325a2b93ad9558f2b5c1493878525))
* **config:** report an unreadable extends file as config-io ([#1108](https://github.com/slopvac/slopvac/issues/1108)) ([124d54e](https://github.com/slopvac/slopvac/commit/124d54e23063d4d0e6ac959e7b72e6db24c4d0a7))
* **deps:** bump serde to 1.0.230 after 1.0.229 was yanked ([#1116](https://github.com/slopvac/slopvac/issues/1116)) ([e00edea](https://github.com/slopvac/slopvac/commit/e00edeafba98e83e28c229d62d63c98baee0c70c))
* **deps:** bump serde_json to 1.0.157 for RUSTSEC-2026-0649/0650 ([#1087](https://github.com/slopvac/slopvac/issues/1087)) ([8e1afc9](https://github.com/slopvac/slopvac/commit/8e1afc97bd6dd0b1e7cad48acfe80354fef69cde))
* **diagrams:** bound XML attributes per element before the draw.io parse ([#1058](https://github.com/slopvac/slopvac/issues/1058)) ([4c1645b](https://github.com/slopvac/slopvac/commit/4c1645bdb879380d8a5e252a2134a26905388a45))
* **explain-config:** redact path settings and embedded URLs, scrub the refusal notice ([#1046](https://github.com/slopvac/slopvac/issues/1046)) ([0bbad4a](https://github.com/slopvac/slopvac/commit/0bbad4aca8c3d3d50bbcc0017dab6981042a25c5))
* **golden:** check the slopvac source of the interpreter the reference runs ([#1090](https://github.com/slopvac/slopvac/issues/1090)) ([2b67ed4](https://github.com/slopvac/slopvac/commit/2b67ed4504ab4abc9353c6c70a9c839706ca2531))
* **golden:** harness follow-ups from the [#992](https://github.com/slopvac/slopvac/issues/992) review ([#1078](https://github.com/slopvac/slopvac/issues/1078)) ([843c607](https://github.com/slopvac/slopvac/commit/843c60723b362c651f6871f229db84b8742457a1))
* **golden:** record the reviewed 3.x departures as deltas ([#1088](https://github.com/slopvac/slopvac/issues/1088)) ([704f793](https://github.com/slopvac/slopvac/commit/704f7935159df3829be23a9f1405854665a21839))
* **golden:** refuse vocabulary writes from an incomplete Vale run ([#1079](https://github.com/slopvac/slopvac/issues/1079)) ([c41ba74](https://github.com/slopvac/slopvac/commit/c41ba740b63e4884618588011c5b5bf882c0b015))
* **lint:** refuse an --out path that names a lint input ([#1047](https://github.com/slopvac/slopvac/issues/1047)) ([0bd2f92](https://github.com/slopvac/slopvac/commit/0bd2f92a6e82f0fe1467507812ae86874e8a82d3))
* **lint:** refuse when an --out identity probe fails with an I/O error ([#1097](https://github.com/slopvac/slopvac/issues/1097)) ([9e1b85a](https://github.com/slopvac/slopvac/commit/9e1b85a91af33b2ef84952fbab5ab1593b61c3b1))
* **office:** skip a DOCTYPE without an internal subset ([#1089](https://github.com/slopvac/slopvac/issues/1089)) ([abde55d](https://github.com/slopvac/slopvac/commit/abde55d30efd859c0346c3c0f6d0573a6cf70baf))
* **pcre2:** count possessive-by-default repeats against the match limit ([#1114](https://github.com/slopvac/slopvac/issues/1114)) ([615498f](https://github.com/slopvac/slopvac/commit/615498f71a952915a20ab511f1b17d75b5e8df79))
* **plugins:** keep a binary call cancellable until its write wait ends ([#1075](https://github.com/slopvac/slopvac/issues/1075)) ([8cb53d7](https://github.com/slopvac/slopvac/commit/8cb53d77edcd43881b7389501aa1ff66f114050c))
* **plugins:** open store blobs and refs from the locked root handle ([#1115](https://github.com/slopvac/slopvac/issues/1115)) ([237ec08](https://github.com/slopvac/slopvac/commit/237ec0816eb501cae0646f90250d4898d1b67137))
* **plugins:** treat an over-budget cached tree as tampered ([#1052](https://github.com/slopvac/slopvac/issues/1052)) ([7aafd9c](https://github.com/slopvac/slopvac/commit/7aafd9ccf760d3d24abbda9cd45a866ef194ee67))
* **rules:** drop removed-check guidance from the complex-text citation note ([#1072](https://github.com/slopvac/slopvac/issues/1072)) ([7cb1225](https://github.com/slopvac/slopvac/commit/7cb1225762a273c7b7f399a38126080d375315db))
* **rules:** name the misspelled key when it leaves a required field missing ([#1077](https://github.com/slopvac/slopvac/issues/1077)) ([3ba6079](https://github.com/slopvac/slopvac/commit/3ba607940c510686d1d86e6a7849f3de215ec40a))
* **rules:** ship the core STE categories off ([#1112](https://github.com/slopvac/slopvac/issues/1112)) ([09a0833](https://github.com/slopvac/slopvac/commit/09a08339a731fcf650b3c7d0963fa719da55e887))
* **schemas:** the terms schema refuses a whitespace-only term ([#1102](https://github.com/slopvac/slopvac/issues/1102)) ([2731e25](https://github.com/slopvac/slopvac/commit/2731e255d4b66182fbafe591bbed20f001efa4d6))
* **styles:** google preset turns off unsupported STE rules ([#1106](https://github.com/slopvac/slopvac/issues/1106)) ([ed23410](https://github.com/slopvac/slopvac/commit/ed2341038ddacd2c3a96fe75dd73dc0f5abad0a7))
* **styles:** report a style conflict as a notice and keep both styles ([#1110](https://github.com/slopvac/slopvac/issues/1110)) ([11e0d9d](https://github.com/slopvac/slopvac/commit/11e0d9d1c277ed5460bc1aa28b6a981027bf0b1b))
* **styles:** report an ambiguous extends parent after a missing one ([#1066](https://github.com/slopvac/slopvac/issues/1066)) ([56bfc3b](https://github.com/slopvac/slopvac/commit/56bfc3bdd9e9c9f8678541501786e4e2e22d453f))
* **terms:** match casing terms on whole words only ([#1073](https://github.com/slopvac/slopvac/issues/1073)) ([0e1a17b](https://github.com/slopvac/slopvac/commit/0e1a17bad45ce2d25a0202c7b7014e73f5563fd9))


### Performance

* re-derive the installed-binary budgets after the 3.0 perf work ([#1065](https://github.com/slopvac/slopvac/issues/1065)) ([04c3157](https://github.com/slopvac/slopvac/commit/04c3157c20c5e04472f6606e7a0dbfc33bbda14e))
* **text:** compile the Python word class once per pattern ([#1050](https://github.com/slopvac/slopvac/issues/1050)) ([7bc3405](https://github.com/slopvac/slopvac/commit/7bc34057a5b25e0869d22dd6c2eb4f92df01a58d))


### Refactors

* **config:** read directives through the shared comment extractor ([#1105](https://github.com/slopvac/slopvac/issues/1105)) ([c6e6089](https://github.com/slopvac/slopvac/commit/c6e608912b5358e019f0f48f06e002ee1afbe0cd))
* **engine:** one documented fix entry point with a non-exhaustive FileContext ([#1069](https://github.com/slopvac/slopvac/issues/1069)) ([252526d](https://github.com/slopvac/slopvac/commit/252526d688438160a0389cfd1def266fc55237c4))
* **model:** build findings through a validating constructor ([#1085](https://github.com/slopvac/slopvac/issues/1085)) ([67f8c98](https://github.com/slopvac/slopvac/commit/67f8c98e5ce84c6d1e27a4049e59b4595e7a73a9))
* **model:** make finding fields private ([#1099](https://github.com/slopvac/slopvac/issues/1099)) ([85cc44a](https://github.com/slopvac/slopvac/commit/85cc44a2378c6a04dad38cdeff6c395c64ea401c))
* **schemas:** define CategoryId in common.schema.json ([#1061](https://github.com/slopvac/slopvac/issues/1061)) ([ecb16b6](https://github.com/slopvac/slopvac/commit/ecb16b6b05c7c1ad3990670344b52e9cbf9081e3))


### Documentation

* **contract:** describe binary routing and the office DOCTYPE rule as on main ([#1098](https://github.com/slopvac/slopvac/issues/1098)) ([f9f0b06](https://github.com/slopvac/slopvac/commit/f9f0b069ead38f200cb070fa563727d4ed37ca04))
* **contract:** document the part-name kind of extract-unsupported ([#1064](https://github.com/slopvac/slopvac/issues/1064)) ([03c6556](https://github.com/slopvac/slopvac/commit/03c655687b1fe6c129a5c20fa03dd2cda6c15459))
* **contract:** drop internal IDs from the contract docs ([#1070](https://github.com/slopvac/slopvac/issues/1070)) ([b32a92c](https://github.com/slopvac/slopvac/commit/b32a92c80c8b5b21bcd678cadd25ebeea7943de1))
* **contract:** drop internal IDs from the threat model ([#1068](https://github.com/slopvac/slopvac/issues/1068)) ([68e063c](https://github.com/slopvac/slopvac/commit/68e063c267988f6a46c756ed8a3b7b4064df1ee8))
* **contract:** whole-number rounding and bare genre matching ([#1074](https://github.com/slopvac/slopvac/issues/1074)) ([f2f4d1e](https://github.com/slopvac/slopvac/commit/f2f4d1e9736efad7986a6d521745c39085649d9c))
* describe built-in Office extractors accurately ([#1109](https://github.com/slopvac/slopvac/issues/1109)) ([9ef14a0](https://github.com/slopvac/slopvac/commit/9ef14a0a3162e80054634feb0b165928c24e2fe8))
* **engineering:** list slopvac-extract and its dependency direction ([#1083](https://github.com/slopvac/slopvac/issues/1083)) ([2000d68](https://github.com/slopvac/slopvac/commit/2000d68cc60f71febaf7e35b13e3c6b5fa9020fe))
* **engineering:** record slopvac-office and its parsers ([#1091](https://github.com/slopvac/slopvac/issues/1091)) ([2c43bcf](https://github.com/slopvac/slopvac/commit/2c43bcf8319761d52e2d38072669782aba6ef604))

## [3.0.0-rc.4](https://github.com/slopvac/slopvac/compare/rc/v3.0.0-rc.3...rc/v3.0.0-rc.4) (2026-12-06)


### Features

* **cli:** add --json, --sarif and other format shorthand flags ([#1029](https://github.com/slopvac/slopvac/issues/1029)) ([2521021](https://github.com/slopvac/slopvac/commit/2521021a74a6c848637a07ed47346fe3560f4190))
* **cli:** plugins add resolves an id through the indexes ([#1010](https://github.com/slopvac/slopvac/issues/1010)) ([3d7e2c9](https://github.com/slopvac/slopvac/commit/3d7e2c9a7c7b1f111073eaf21bbea8dbf7a74af7))
* **cli:** wire slopvac plugins publish with a signature check against the trust store ([#930](https://github.com/slopvac/slopvac/issues/930)) ([e9d251e](https://github.com/slopvac/slopvac/commit/e9d251e92fb0e112d09a9c0120f078739197dc47))
* **cli:** wire slopvac plugins search over the configured indexes, with cached results and index notices ([#898](https://github.com/slopvac/slopvac/issues/898)) ([0eebfaf](https://github.com/slopvac/slopvac/commit/0eebfaf59d3ad0359b11c05b77740b773b587bef))
* **plugins:** add --json output with notices to registry commands ([#1038](https://github.com/slopvac/slopvac/issues/1038)) ([50465eb](https://github.com/slopvac/slopvac/commit/50465ebf0fe4c16a455200ab0a1e11159c735f25))
* **report:** add the full human format with source snippets ([#1039](https://github.com/slopvac/slopvac/issues/1039)) ([a27bd3a](https://github.com/slopvac/slopvac/commit/a27bd3a6a147d38bab1ba7e16879a56249dafa00))
* **report:** add the pretty human format and pick it on a terminal ([#1012](https://github.com/slopvac/slopvac/issues/1012)) ([ccd4cc0](https://github.com/slopvac/slopvac/commit/ccd4cc05dc38f36439514aa1f8c4249021345bb9))


### Bug Fixes

* **deps:** bump filelock to 4.3.3 for GHSA-x3f4-g3q6-f985 ([#1011](https://github.com/slopvac/slopvac/issues/1011)) ([a975649](https://github.com/slopvac/slopvac/commit/a97564974929d36dc9648e79263b7e62c227072f))
* **engine:** keep comment-mode error sources and resolve review follow-ups ([#1041](https://github.com/slopvac/slopvac/issues/1041)) ([829af33](https://github.com/slopvac/slopvac/commit/829af33face871ca382f8badb2e33d8fee33c39c))
* **plugins:** redact paths in store error Debug and classify pyenv paths physically ([#1036](https://github.com/slopvac/slopvac/issues/1036)) ([d25c810](https://github.com/slopvac/slopvac/commit/d25c8106a14104684008f8511cc7c3ac506aee44))
* **plugins:** refresh revocations before search and name revocation failures ([#1017](https://github.com/slopvac/slopvac/issues/1017)) ([fd922bd](https://github.com/slopvac/slopvac/commit/fd922bd93e6756ae92860432f341f3febd46c623))
* **plugins:** report ambiguous bare style and genre names and keep detected core genres qualified ([#1035](https://github.com/slopvac/slopvac/issues/1035)) ([4565d04](https://github.com/slopvac/slopvac/commit/4565d042cea08b5084c77d303d87b944e7531560))
* **plugins:** take the style refusal from the catalog and name validate styles as lint does ([#1045](https://github.com/slopvac/slopvac/issues/1045)) ([28868bf](https://github.com/slopvac/slopvac/commit/28868bf1ac45b7f2fed85ac85b3b9a72df785b90))
* **plugins:** validate skips top-level target and dot entries like build ([#1023](https://github.com/slopvac/slopvac/issues/1023)) ([e8ffef3](https://github.com/slopvac/slopvac/commit/e8ffef3e97ecbda80975f5db99d95b37cbc7ce7c))
* **prime:** load synced-plugin prime snippets through the trusted loader ([#1022](https://github.com/slopvac/slopvac/issues/1022)) ([b9d7eff](https://github.com/slopvac/slopvac/commit/b9d7eff5195d0877e69cba48892c01a3c0168018))
* **reference:** stop --check resolution at the first missing directory ([#1027](https://github.com/slopvac/slopvac/issues/1027)) ([964d2d7](https://github.com/slopvac/slopvac/commit/964d2d7f846f90c87caec1706c860472a5dedb04))
* **release:** accept version-only and going-stable diffs in the stable provenance gate ([#1025](https://github.com/slopvac/slopvac/issues/1025)) ([c388345](https://github.com/slopvac/slopvac/commit/c3883457113e710f090cfd72ae99927bd562d1db))
* **release:** make CI pass at a release-please candidate version ([#1037](https://github.com/slopvac/slopvac/issues/1037)) ([03138ad](https://github.com/slopvac/slopvac/commit/03138adda681c4bbfcf1ccf853ec1a5357180db9))
* **rules:** skip determiner-initial sentences in missing-article-or-determiner ([#1014](https://github.com/slopvac/slopvac/issues/1014)) ([ec1045a](https://github.com/slopvac/slopvac/commit/ec1045a4556b9a6da377d1fe7c4cff823471f2c2))


### Performance

* **build:** shrink the release binary with opt-level s and fat LTO ([#1040](https://github.com/slopvac/slopvac/issues/1040)) ([fac5473](https://github.com/slopvac/slopvac/commit/fac5473e3160daa80f877bec6de033cf0af73115))
* **rules:** skip the load-time example check for the embedded core pack ([#1042](https://github.com/slopvac/slopvac/issues/1042)) ([1a63379](https://github.com/slopvac/slopvac/commit/1a63379d3366aa29fbf33652ac7289f71ba964c4))


### Refactors

* **cli:** load the core rules through the plugin loader ([#1013](https://github.com/slopvac/slopvac/issues/1013)) ([9242ff5](https://github.com/slopvac/slopvac/commit/9242ff53dbb671fdaca19af84ffa633ef0b635fb))
* rename slopvac-packs crate to slopvac-plugin-loader ([#1033](https://github.com/slopvac/slopvac/issues/1033)) ([0c294e0](https://github.com/slopvac/slopvac/commit/0c294e0ce43a02bfb2d587f59e6dbff7ed687a33))
* **rules:** move the core category files next to the core manifest ([#1015](https://github.com/slopvac/slopvac/issues/1015)) ([2a3ac56](https://github.com/slopvac/slopvac/commit/2a3ac565db3459fe1939d2cc5b2af48f9c632cad))


### Documentation

* **engineering:** correct the PluginId note and the GHCR departure scope ([#1031](https://github.com/slopvac/slopvac/issues/1031)) ([4251e5b](https://github.com/slopvac/slopvac/commit/4251e5b441cd48bb2bcdf572e9bc93fb1555361e))
* **engineering:** name plugins build and point at author.rs ([#1032](https://github.com/slopvac/slopvac/issues/1032)) ([7f05a25](https://github.com/slopvac/slopvac/commit/7f05a2547e47352c11ad1f47362cf55e2b0c27ae))
* name the github notice exception and describe plugin tagger loading ([#1043](https://github.com/slopvac/slopvac/issues/1043)) ([0538dde](https://github.com/slopvac/slopvac/commit/0538ddebcf305504cc99ee8c425de237798568fb))

## [2.18.1](https://github.com/srobroek/slopvac/compare/v2.18.0...v2.18.1) (2026-10-23)


### Bug Fixes

* **release:** start stable publishing by hand for approval ([#242](https://github.com/srobroek/slopvac/issues/242)) ([0910e91](https://github.com/srobroek/slopvac/commit/0910e9106b867df943ee5894e4d47d8c65b1b924))
* **reporter:** close report workflow gaps ([#248](https://github.com/srobroek/slopvac/issues/248)) ([bb1fa48](https://github.com/srobroek/slopvac/commit/bb1fa48d0f33b5de47b89e76f053c62fec4e932a))
* **rules:** read a plural object before a preposition as an object ([#249](https://github.com/srobroek/slopvac/issues/249)) ([0fdc5a6](https://github.com/srobroek/slopvac/commit/0fdc5a6da02fe3b4704117afcd7089caea1c5375))


### Documentation

* **rules:** state how the omitted-that verb list was labelled ([#250](https://github.com/srobroek/slopvac/issues/250)) ([ed374ed](https://github.com/srobroek/slopvac/commit/ed374edd051f3795bcda014c74c60000279a2768))

## [2.18.0](https://github.com/srobroek/slopvac/compare/v2.16.2...v2.18.0) (2026-10-22)


### Features

* **lint:** read a document from stdin with --stdin and --language ([7767aa9](https://github.com/srobroek/slopvac/commit/7767aa93ab1de3f1d95a001fe279d03b30737519))
* **release:** build release candidates from the release PR ([7c2a06e](https://github.com/srobroek/slopvac/commit/7c2a06e10ed17bc7a40c1e1efdbae70426923f29))
* structured problem reporting with issue forms, prime report, and doctor JSON ([97da777](https://github.com/srobroek/slopvac/commit/97da7777cf0316f8efdc77947bbba6fb81889534))


### Bug Fixes

* **reporting:** keep paths and private data out of reports and require agent disclosure ([2f8d28e](https://github.com/srobroek/slopvac/commit/2f8d28e0dd6bb86f023cf1be8c040f85ce3a8471))
* **rules:** keep HTML comments out of em-dash density ([#240](https://github.com/srobroek/slopvac/issues/240)) ([231f5de](https://github.com/srobroek/slopvac/commit/231f5de578ab839cf9a3e45bed88ce2f45725d81))
* **rules:** only flag an omitted "that" when a clause follows ([#241](https://github.com/srobroek/slopvac/issues/241)) ([8f80d97](https://github.com/srobroek/slopvac/commit/8f80d97468edb4bd5b36c3b7530d3bd822f047ef))
* **rules:** stop status-language flagging the imperative verb draft ([#239](https://github.com/srobroek/slopvac/issues/239)) ([ddf3ba2](https://github.com/srobroek/slopvac/commit/ddf3ba2b2207aef073102b8ee326d7c5de1a1236))


### Chores

* release 2.18.0 ([bd665c5](https://github.com/srobroek/slopvac/commit/bd665c5d27fce87babbad580f2300e6a3da58270))

## [2.16.2](https://github.com/srobroek/slopvac/compare/v2.16.1...v2.16.2) (2026-10-21)


### Bug Fixes

* **rules:** leave modal and passive guarantees to contextual review ([ea5e690](https://github.com/srobroek/slopvac/commit/ea5e690697f370f5a26e18d716b63145a7768e03))

## [2.16.1](https://github.com/srobroek/slopvac/compare/v2.17.0...v2.16.1) (2026-10-20)

### Version selection and installation

This release intentionally uses 2.16.1 and includes all changes documented in 2.17.0, plus the fixes and dependency updates below. Existing 2.17.0 tags and artifacts are preserved and are not yanked.

Because 2.16.1 sorts below 2.17.0, an ordinary upgrade does not downgrade an installed 2.17.0. Install explicitly with `python -m pip install --upgrade "slopvac==2.16.1"` or `uv tool install --force slopvac==2.16.1`. Update project pins and lockfiles as needed. For one-off runs use `uvx --from slopvac==2.16.1 slopvac --version`.

Unpinned package resolution and Slopvac's update notifier can still select or advertise the unyanked 2.17.0. Keep the explicit 2.16.1 pin to use these corrections. This release does not change version ordering or promise automatic downgrades.

### Dependency updates

Includes typos 1.51.1, cargo-binstall 1.26.0, Trivy 0.76.0, TruffleHog 3.99.3, download-artifact 8.0.2, upload-artifact 7.0.2, CodeQL 4.39.0, setup-uv 10.3.0, OSV scanner 2.7.0, uv 0.13.4 ([#225](https://github.com/srobroek/slopvac/pull/225)), and the PyPI publishing action 1.14.3 ([#226](https://github.com/srobroek/slopvac/pull/226)). The publishing action update includes an upstream security fix. Python 3.15 remains a separate compatibility change; the tested Python 3.11–3.14 support remains unchanged.

### Bug Fixes

* require supported Vale for complete linting ([#217](https://github.com/srobroek/slopvac/issues/217)) ([591c1e0](https://github.com/srobroek/slopvac/commit/591c1e07a95eeb5c24095623d809582a40881ca3))
* secure ruleset cache and address outstanding reviews ([#218](https://github.com/srobroek/slopvac/issues/218)) ([fb1cfd8](https://github.com/srobroek/slopvac/commit/fb1cfd82b11d2734037e8be110560ebbcd4e0e86))
* stabilize cache identities and profiler warmup ([#222](https://github.com/srobroek/slopvac/issues/222)) ([9c9e7a2](https://github.com/srobroek/slopvac/commit/9c9e7a2f2fe10c2762e1acc0dcf2f955e6448df5))


### Documentation

* clean up reviewed guidance and finding dispositions ([#223](https://github.com/srobroek/slopvac/issues/223)) ([8f26ccb](https://github.com/srobroek/slopvac/commit/8f26ccb57d1642fd9bf0b09a1253d0640f5fc98d))


### Chores

* **deps:** roll up compatible Renovate updates ([#224](https://github.com/srobroek/slopvac/issues/224)) ([c930676](https://github.com/srobroek/slopvac/commit/c9306760ca0aa85ae66b0558fd064669b6aefad0))

### Changes included from 2.17.0

#### Features

* **rules:** `ai-tells-structure.negative-guarantee-core` accepts subjects of up to seven words. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** `ai-tells-structure.negative-guarantee-core` flags "X will never " and "X can never "; "must/should/shall never" stay exempt. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** `ai-tells-structure.negative-guarantee-core` flags the passive "X is/are never " and "X will/can never be ". ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend ai-tells-structure, ai-tells-register, ai-tells-formatting and ai-tells-content-shape for `reference`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend orwell for `reference` and `change-comms`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend prose-discipline for `change-comms`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend prose-scope for `reference` and `internal`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend the STE categories (descriptive, nouns, practices, punctuation, safety, sentences, verbs, words) for `consumer`, `internal` and `change-comms`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))


#### Bug Fixes

* **engine:** report a match inside a table cell at that cell's line, not the table's first row. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **rules:** `ai-tells-structure.negative-guarantee-core` treats "go" as a state verb, so "can never go below zero" stays clean. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))


#### Performance

* **analyze:** tokenize each sentence once for its word count and text type. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **engine:** compile each rule pattern once per process and share it across files and engines. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **projection:** bisect the segment index in submap and in the block start lookup. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **rules:** reuse the proved locale spelling rule across runs. ([a824f07](https://github.com/srobroek/slopvac/commit/a824f07906c94c5856b510d8312731bc5f6d583c))
* **vale:** validate compiled rules in one Vale run instead of one run per rule; a cold README lint with Vale drops from 3.0 s to 0.9 s of CPU. ([a824f07](https://github.com/srobroek/slopvac/commit/a824f07906c94c5856b510d8312731bc5f6d583c))


#### Documentation

* state what `slopvac setup` and the prime topics do, not what they never do. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))


## [2.17.0](https://github.com/srobroek/slopvac/compare/v2.16.0...v2.17.0) (2026-10-20)


### Features

* **rules:** `ai-tells-structure.negative-guarantee-core` accepts subjects of up to seven words. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** `ai-tells-structure.negative-guarantee-core` flags "X will never &lt;verb&gt;" and "X can never &lt;verb&gt;"; "must/should/shall never" stay exempt. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** `ai-tells-structure.negative-guarantee-core` flags the passive "X is/are never &lt;participle&gt;" and "X will/can never be &lt;participle&gt;". ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend ai-tells-structure, ai-tells-register, ai-tells-formatting and ai-tells-content-shape for `reference`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend orwell for `reference` and `change-comms`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend prose-discipline for `change-comms`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend prose-scope for `reference` and `internal`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))
* **rules:** recommend the STE categories (descriptive, nouns, practices, punctuation, safety, sentences, verbs, words) for `consumer`, `internal` and `change-comms`. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))


### Bug Fixes

* **engine:** report a match inside a table cell at that cell's line, not the table's first row. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **rules:** `ai-tells-structure.negative-guarantee-core` treats "go" as a state verb, so "can never go below zero" stays clean. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))


### Performance

* **analyze:** tokenize each sentence once for its word count and text type. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **engine:** compile each rule pattern once per process and share it across files and engines. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **projection:** bisect the segment index in submap and in the block start lookup. ([2b0970e](https://github.com/srobroek/slopvac/commit/2b0970e8dfb69fb364388d326751af4f19d77338))
* **rules:** reuse the proved locale spelling rule across runs. ([a824f07](https://github.com/srobroek/slopvac/commit/a824f07906c94c5856b510d8312731bc5f6d583c))
* **vale:** validate compiled rules in one Vale run instead of one run per rule; a cold README lint with Vale drops from 3.0 s to 0.9 s of CPU. ([a824f07](https://github.com/srobroek/slopvac/commit/a824f07906c94c5856b510d8312731bc5f6d583c))


### Documentation

* state what `slopvac setup` and the prime topics do, not what they never do. ([37b8203](https://github.com/srobroek/slopvac/commit/37b82033ba9bf9da765ef63a200439c9342c1fab))

## [2.16.0](https://github.com/srobroek/slopvac/compare/v2.15.0...v2.16.0) (2026-10-20)


### Features

* **rules:** `negative-guarantee-core` skips instructions ("Never edit …"), MUST NOT/NEVER, "must/will never" and past tense, and accepts the exceptions `quotation`, `normative-keyword` and `enforced-invariant`. ([f6ac399](https://github.com/srobroek/slopvac/commit/f6ac399ff9eaf7b3e1785594197097bb70d814d8))
* **rules:** add the judgement rule `prose-discipline.negative-guarantee-remainder` (enforced at strict, advisory at normal; recommended for consumer, reference and internal), which asks whether a "never" guarantee names what stops the action, is stacked, or lists side effects that do not happen. ([f6ac399](https://github.com/srobroek/slopvac/commit/f6ac399ff9eaf7b3e1785594197097bb70d814d8))
* **rules:** add the pattern rule `ai-tells-structure.negative-guarantee-core` (warning, on at strict and normal) for components described by what they never do ("X never Y", "X itself never Y", "X runs no Z"). ([f6ac399](https://github.com/srobroek/slopvac/commit/f6ac399ff9eaf7b3e1785594197097bb70d814d8))


### Bug Fixes

* **dev:** run py-spy from the profile group, not the scratch venv ([#205](https://github.com/srobroek/slopvac/issues/205)) ([beaf593](https://github.com/srobroek/slopvac/commit/beaf5932e54fd6801f70d5100640a8721b4294a7))
* **rules:** narrow `ai-tells-structure.absolute-assertion-remainder` so a component's behavioural "never" guarantee goes to `negative-guarantee-remainder` instead of being preserved. ([f6ac399](https://github.com/srobroek/slopvac/commit/f6ac399ff9eaf7b3e1785594197097bb70d814d8))


### Performance

* **analyze:** build the offset and line-start tables once per document instead of once per block; linting the 17,844-word generated rules reference drops from 89 s to 4.5 s and its peak memory from 513 to 145 MiB. ([f928a46](https://github.com/srobroek/slopvac/commit/f928a460223446a6e8221c3a389ead1b4908f5b3))
* **analyze:** build the offset tables once for HTML blocks and lines too. ([f928a46](https://github.com/srobroek/slopvac/commit/f928a460223446a6e8221c3a389ead1b4908f5b3))
* **analyze:** compile the text-classifier regexes on first use. ([f928a46](https://github.com/srobroek/slopvac/commit/f928a460223446a6e8221c3a389ead1b4908f5b3))
* **cli:** load only the modules each command needs, so `slopvac --version` takes 78 ms instead of 429 ms. ([d5b1d52](https://github.com/srobroek/slopvac/commit/d5b1d52b3d07c2b98a4fe6563f22e2e918ff70ac))
* **cli:** read the PyPI update notice from cache only and refresh a stale cache in a detached process, so no command waits on the network. ([d5b1d52](https://github.com/srobroek/slopvac/commit/d5b1d52b3d07c2b98a4fe6563f22e2e918ff70ac))
* **rules:** cache the verified ruleset load under the cache root, keyed by package version, loader source and every rule file's text; a lint of a small file drops from 1458 ms to 575 ms and `rules`/`explain` from about 1.3 s to about 0.4 s. ([7e19bc3](https://github.com/srobroek/slopvac/commit/7e19bc31821eb7cc8306df3dce547f8b932d5f71))
* **rules:** parse rule YAML and write Vale rule YAML with PyYAML's bundled libyaml binding, re-parsing with the pure-Python loader on error so messages are unchanged. ([7e19bc3](https://github.com/srobroek/slopvac/commit/7e19bc31821eb7cc8306df3dce547f8b932d5f71))
* **rules:** prove shipped rule examples in tests and user rules once per cache build instead of on every run. ([7e19bc3](https://github.com/srobroek/slopvac/commit/7e19bc31821eb7cc8306df3dce547f8b932d5f71))
* **vale:** ask `vale --version` once per binary per process. ([7e19bc3](https://github.com/srobroek/slopvac/commit/7e19bc31821eb7cc8306df3dce547f8b932d5f71))


### Refactors

* move the plain enums to `slopvac.enums`, and the exit codes, `LINTABLE` and `SKIP_SOURCE_DIRS` to `slopvac.contract`; the old import paths still work. ([d5b1d52](https://github.com/srobroek/slopvac/commit/d5b1d52b3d07c2b98a4fe6563f22e2e918ff70ac))


### Documentation

* **changelog:** list every change and rule in 2.12.0 and 2.15.0 ([#208](https://github.com/srobroek/slopvac/issues/208)) ([eec974f](https://github.com/srobroek/slopvac/commit/eec974f7ae45a8125ab4fabcf8322126a4bf39b8))

## [2.15.0](https://github.com/srobroek/slopvac/compare/v2.14.0...v2.15.0) (2026-10-20)


### Features

* **rules:** `slopvac rules` gains `--genre <genre>` and `--format md` ([#202](https://github.com/srobroek/slopvac/issues/202)). `--include-excluded` keeps excluded rules in the output. Each Markdown block gives:
  - the category, scope, and kind
  - the severity and tier at the profile, and all tiers
  - the question or message, and the fix when defined
  - every bad and good example with its note
  - the exceptions and the provenance
* **explain:** `slopvac explain` renders through the same code and gains `--profile` and `--format md`. Its JSON gains `tier` and `effective_severity`.
* **prime:** `prime write` and `prime review` no longer embed rule lists. They point to `slopvac rules --kind judgement --genre <genre> --profile <profile> --format md` and say how to use each field. The review verdict gains `Checked:` and `Suppressions:` lines. A missing rules command or an unjustified suppression makes the verdict REVISE.
* **prime:** the generated command reference shows the positional arguments `TARGETS…`, `RULE_ID`, `[TOPIC]` and `[HARNESS]`, with their choices and whether each is required.
* **docs:** `docs/suppressions.md` is the full suppression reference. `docs/rules-output.md` documents both `--format json` and `--format md`.
* No rules were added or removed in 2.15.0; the ruleset matches 2.12.0 (231 rules: 165 checked, 66 judgement).


### Bug Fixes

* **suppressions:** five defects fixed, covered by tests that run through the CLI ([#202](https://github.com/srobroek/slopvac/issues/202)):
  1. A bad or missing reason on a rule that Vale runs is reported once, whichever engine runs the rule.
  2. Comment mode applies directives with and without Vale. A directive inside a source comment covers the next comment block.
  3. Diff mode keeps `meta.invalid-suppression` when the directive is on an added line.
  4. Vale's own comments (`<!-- vale off -->`, `<!-- vale X = NO -->`, `.. vale off`) no longer hide findings.
  5. Non-raw Vale findings in front matter and HTML comments are dropped, matching the native engine.
* **vale:** the minimum Vale version is 3.18.0, up from 3.15. Earlier releases need the external `mdx2vast` to read MDX. Vale 3.15 also reported lines one late after an empty comment line in comment mode, so a finding could land inside a suppression. An older Vale gets the "upgrade Vale" incomplete note.
* **ci:** CI and the GitHub Action install Vale 3.24.0. The pin lives in `scripts/install_vale.py`, where Renovate updates it. The Action's `vale-version` input defaults to that pin.

## [2.14.0](https://github.com/srobroek/slopvac/compare/v2.13.1...v2.14.0) (2026-10-20)


### Features

* **prime:** full CLI reference in prime; correct cross-referenced docs ([#200](https://github.com/srobroek/slopvac/issues/200)) ([2331f6a](https://github.com/srobroek/slopvac/commit/2331f6a2ea126e1ac2d26c09c26a9723f1de076e))

## [2.13.1](https://github.com/srobroek/slopvac/compare/v2.13.0...v2.13.1) (2026-10-19)


### Bug Fixes

* **guidance:** keep facts, default to one subagent review pass ([#198](https://github.com/srobroek/slopvac/issues/198)) ([99e54d2](https://github.com/srobroek/slopvac/commit/99e54d2aaea89fa50b85344d9b8a7dce3bda9542))

## [2.13.0](https://github.com/srobroek/slopvac/compare/v2.12.0...v2.13.0) (2026-10-19)


### Features

* **cli:** add a PyPI update notice ([#197](https://github.com/srobroek/slopvac/issues/197)) ([1ed19ec](https://github.com/srobroek/slopvac/commit/1ed19ec873429487e0669bdbd1d64e620c69924b))


### Bug Fixes

* **ci:** give the publish smoke probe a stable native finding ([#195](https://github.com/srobroek/slopvac/issues/195)) ([206d4f2](https://github.com/srobroek/slopvac/commit/206d4f2e48ac0d3d7f4124e17c356be1af998ddf))

## [2.12.0](https://github.com/srobroek/slopvac/compare/v2.11.0...v2.12.0) (2026-10-19)


### Features

* **rules:** re-release the judgement rules removed in 2.11.0 ([26beea3](https://github.com/srobroek/slopvac/commit/26beea3feba9daaa4c0c7e752116ae2034876af0)). The ruleset grows from 166 to 231 rules: 165 checked rules and 66 judgement rules. Judgement rules are questions for a reviewer, so lint does not run them. They reach the reviewer through `slopvac prime review`, `slopvac rules --kind judgement`, and the Judgement rules section of the rules reference. They stay out of compiled Vale styles and SARIF output.
  - 65 of them return from before 2.11.0. The question for `ai-tells-content-shape.one-point-dilution` now includes a shorter test and an explicit keep condition. `ai-tells-register.disclaimed-claim-remainder` is new (see below).
  - The 66 judgement rules, by category:
    - `ai-tells-content-shape` (9): `elegant-variation`, `epigram-closer-remainder`, `fabricated-citations-remainder`, `one-point-dilution`, `over-writing-remainder`, `padded-symmetry`, `textbook-connector-runs`, `unasked-for-rationale`, `vaporware-description`
    - `ai-tells-formatting` (1): `table-wrapping-one-sentence`
    - `ai-tells-register` (10): `anthropomorphised-justification-remainder`, `disclaimed-claim-remainder`, `false-agency-remainder`, `faux-candor-remainder`, `figurative-verb-verdict-remainder`, `hedged-symmetry`, `intensifier-tics-remainder`, `organic-consequence-remainder`, `over-formatting-reflex`, `urgency-inflation-remainder`
    - `ai-tells-structure` (19): `absolute-assertion-remainder`, `analogy-stack-authority`, `anaphora-abuse`, `audience-straddle-remainder`, `cataphoric-lead-in-remainder`, `contrastive-inversion-remainder`, `false-range`, `false-suspense-remainder`, `heading-echo`, `hollow-acknowledgment`, `invented-concept-label`, `listicle-in-a-trench-coat`, `meta-narration-remainder`, `negative-inventory-remainder`, `staccato-negative-parallel-remainder`, `summary-closer-remainder`, `think-of-it-as-remainder`, `tricolon-abuse-remainder`, `vague-attribution-remainder`
    - `orwell` (1): `concrete-floor`
    - `prose-discipline` (5): `bare-quantifier-with-figure-available`, `competing-actor-terms`, `hedged-into-uselessness`, `marketing-register`, `overloaded-sentence`
    - `prose-scope` (1): `code-change-prose-scope`
    - `ste-descriptive` (4): `information-not-gradual`, `missing-key-word-structure`, `paragraph-has-multiple-topics`, `paragraph-without-related-information`
    - `ste-nouns` (1): `long-domain-term-without-short-form`
    - `ste-practices` (3): `ambiguous-preposition-with`, `word-sense-incorrect`, `word-swap-insufficient`
    - `ste-punctuation` (1): `parentheses-misuse`
    - `ste-safety` (1): `risk-level-word-missing-or-wrong`
    - `ste-sentences` (2): `missing-connector-between-related-sentences`, `sentence-not-short-or-clear`
    - `ste-verbs` (2): `gerund-outside-noun-use`, `past-participle-not-adjectival`
    - `ste-words` (6): `domain-noun-category-membership`, `domain-noun-not-organization-approved`, `domain-noun-too-long-or-unclear`, `domain-verb-category-membership`, `unapproved-word-not-a-domain-noun`, `word-used-outside-permitted-sense`
  - `one-point-dilution` asks one decidable question with a keep condition.
* **rules:** new pattern rule `ai-tells-register.disclaimed-claim-core` (warning, on at `normal`), with the judgement rule `ai-tells-register.disclaimed-claim-remainder`. Both flag an artifact that disclaims a claim instead of naming the check that was run, such as "This change makes no claim about endpoint health".
* **guidance:** `slopvac prime write` prints a writing guide. `slopvac prime review` prints a review workflow with a checklist generated from the judgement rules. It asks a remainder question even when its pattern partner already fired. A `[guidance]` config table accepts `auto` or `off` for `write`, and `auto`, `ask`, or `off` for `review`. Reworded claims must stay as strong as their source.
* **setup:** `slopvac init --harness` and `slopvac setup` install a thin `slopvac-prose` skill for harnesses that load project skills, and `slopvac init --no-skills` skips it during initialization. Setup treats a `SKILL.md` as slopvac-managed only when its exact marker line is present. It refuses to overwrite or remove a hand-written one.


### Bug Fixes

* **rules:** retire two rules and rename one after human labelling judged their findings false positives ([#181](https://github.com/srobroek/slopvac/issues/181), [#183](https://github.com/srobroek/slopvac/issues/183)):
  - removed `ai-tells-formatting.curly-quotes` (every curly-apostrophe finding was a false positive)
  - removed `ai-tells-register.uniform-paragraph-mass` (no actionable true positive)
  - `ste-sentences.omitted-word-or-contraction` is now `ste-sentences.omitted-subject`. It checks only the subject-elided conditional opener ("If, When, or Once" with no subject) and no longer flags contractions.
* **rules:** narrow false-positive hotspots found by human labelling of 199 disputed findings. Rule ids are unchanged ([#183](https://github.com/srobroek/slopvac/issues/183)). Affected: `prose-agency.false-agency`, `prose-agency.unattributed-recommendation`, `prose-agency.agentless-passive`, `ai-tells-structure.tricolon-abuse-core` (evaluative triads only), `ai-tells-content-shape.durable-vocabulary-habits`, `prose-promotion.promotional-puffery`, `prose-discipline.frozen-verb`, `prose-craft.articles`, `prose-craft.future-tense`, `ste-nouns.multiword-noun-too-long`, `ste-procedural.condition-after-command`, and `prose-format.prose-block` (a series-based `enumerating_paragraph_words` check above 100 words, replacing `paragraph_words` above 80).
* **rules:** `ste-practices.latin-abbreviation` and all of `prose-craft.latinisms` are off by default. A `[rules."<id>"]` entry with a severity turns either one on when its category is enabled. At `relaxed`, enable the category too. Enabling `prose-craft.latinisms` enables its substitutions for `e.g.`, `i.e.`, `etc.`, `viz.`, `vs.`, `cf.` and `N.B.` ([#184](https://github.com/srobroek/slopvac/issues/184), [#185](https://github.com/srobroek/slopvac/issues/185)).

## [2.11.0](https://github.com/srobroek/slopvac/compare/v2.10.0...v2.11.0) (2026-09-25)


### Features

* replace agent skills with CLI-managed steering ([49a91f2](https://github.com/srobroek/slopvac/commit/49a91f2bb96d90dad6b7f9c4c289fd328acae2f7))


### Documentation

* add Codex Security threat model ([#171](https://github.com/srobroek/slopvac/issues/171)) ([95b386c](https://github.com/srobroek/slopvac/commit/95b386c7daa76e1fad43900fdbf9336111add91e))
* fix README markdown spacing ([9baed52](https://github.com/srobroek/slopvac/commit/9baed52e4ae95d1d52863ed05a065623e56f9d0d))
* fix Roadmap heading level ([c6f77f9](https://github.com/srobroek/slopvac/commit/c6f77f9ada9c89ddac0847a2efafbf12220340a6))
* fix threat model lint errors ([d186e51](https://github.com/srobroek/slopvac/commit/d186e5169f989dc6d08a9d87a7fef471d1a80d41))
* point status badges at main ([867adf8](https://github.com/srobroek/slopvac/commit/867adf872aab0d04cc8951ccda04024f71d3b9df))
* polish linter and roadmap description ([e7d3104](https://github.com/srobroek/slopvac/commit/e7d3104779404697f01e85d8a643b415084735f4))
* refresh Slopvac linter documentation and assets ([9e72c0a](https://github.com/srobroek/slopvac/commit/9e72c0a0eedaa5d8dfaff83a27aee34c9288fa19))
* show live Tests gate state ([f35c63c](https://github.com/srobroek/slopvac/commit/f35c63c10ff38ec2a4706da371c8ec46d5946e86))
* use consistent workflow status badges ([09f29ae](https://github.com/srobroek/slopvac/commit/09f29ae041dd9c56280e4d987d04e51a847db923))
* use live workflow status for tests badge ([3b4ee70](https://github.com/srobroek/slopvac/commit/3b4ee70213b43395303a380ae635681afb8baade))
* use native GitHub CI badge ([#170](https://github.com/srobroek/slopvac/issues/170)) ([38ab682](https://github.com/srobroek/slopvac/commit/38ab682ef1c72c1e151e6838a8fa7a766c5fbd53))
* use native workflow status badges ([313fc5a](https://github.com/srobroek/slopvac/commit/313fc5a802ff3502a6f616d9070cf66dc4f09e27))

## [2.10.0](https://github.com/srobroek/slopvac/compare/v2.9.1...v2.10.0) (2026-09-22)


### Features

* **judgement:** add validate and brief subcommands ([#156](https://github.com/srobroek/slopvac/issues/156)) ([f79dad3](https://github.com/srobroek/slopvac/commit/f79dad3571f32cab9578737a72965a9638dbc0a7))
* **report:** add ai_signal axis with prose and AI-register roll-ups ([#154](https://github.com/srobroek/slopvac/issues/154)) ([03f5738](https://github.com/srobroek/slopvac/commit/03f5738444485f859a3502799be27f513cb6c000))
* **review-docs:** add opt-in judgement workflow ([#155](https://github.com/srobroek/slopvac/issues/155)) ([a0b8c90](https://github.com/srobroek/slopvac/commit/a0b8c908a51aac5a305b9378d09661cd5b5b1131))


### Bug Fixes

* **lint:** preserve match case and skip multi-alternative replacements in --fix ([#153](https://github.com/srobroek/slopvac/issues/153)) ([3a2cba2](https://github.com/srobroek/slopvac/commit/3a2cba2b53cf57283796c086fa8f7fbfd23f4e9d))
* **rules:** retire corporate-analytic-filler-remainder ([#151](https://github.com/srobroek/slopvac/issues/151)) ([60f9381](https://github.com/srobroek/slopvac/commit/60f9381ba3a84e25487797caf4025990f77e4ca3))


### Documentation

* **readme:** describe the two layers up front and write up the judgement layer ([#157](https://github.com/srobroek/slopvac/issues/157)) ([3c11f49](https://github.com/srobroek/slopvac/commit/3c11f49d1240ba8609e0f125448c7193647699df))
* **readme:** restructure into how it works, usage, methodology, and the science ([#159](https://github.com/srobroek/slopvac/issues/159)) ([9f81aea](https://github.com/srobroek/slopvac/commit/9f81aea07e2f685cfe8a041f5ddc5500302ae51a))
* **readme:** separate ai_signal strength from ai_signal_source; describe agnix precisely ([#160](https://github.com/srobroek/slopvac/issues/160)) ([343c6ae](https://github.com/srobroek/slopvac/commit/343c6ae30870522bbb73c2ab7db2c7fdf3f07ae1))

## [2.9.1](https://github.com/srobroek/slopvac/compare/v2.9.0...v2.9.1) (2026-09-22)


### Bug Fixes

* **judgement:** report noise-floor failure denominators and fingerprint the full instrument ([#148](https://github.com/srobroek/slopvac/issues/148)) ([a9b60a8](https://github.com/srobroek/slopvac/commit/a9b60a8992c4e9f4cff6b53a92b1b5e55d625311))
* **lint:** apply the text_type gate to document-scope lexical matches ([#149](https://github.com/srobroek/slopvac/issues/149)) ([7b2b448](https://github.com/srobroek/slopvac/commit/7b2b448d0aa68dd18449696eac82ff39aa18c31d))
* **lint:** pin text_type classifier Unicode and locale determinism ([#147](https://github.com/srobroek/slopvac/issues/147)) ([05f5a0b](https://github.com/srobroek/slopvac/commit/05f5a0bf3ddda14a94f13b84ad8f6911ef8927eb))

## [2.9.0](https://github.com/srobroek/slopvac/compare/v2.8.0...v2.9.0) (2026-09-21)


### Features

* **judgement:** add repeated Sol adjudication CLI ([d3977d7](https://github.com/srobroek/slopvac/commit/d3977d7dc101da5d9cb66ac35469cf04fba53c61))
* **judgement:** add standing Sol adjudication ([efab5ee](https://github.com/srobroek/slopvac/commit/efab5ee7379dff2df954425f6ba844dca9f238ff))


### Bug Fixes

* **judgement:** satisfy typo and markdown lint ([4630b87](https://github.com/srobroek/slopvac/commit/4630b8750441832bb3b07150c1e3eaeca95da174))
* **judgement:** sort exported symbols ([61fa100](https://github.com/srobroek/slopvac/commit/61fa100107383da6907282ee399c037d3e2e7d5b))
* **judgement:** tolerate benign model annotations ([38ab199](https://github.com/srobroek/slopvac/commit/38ab199d91e72a3121236d91515ceca883e178c1))
* **judgement:** tolerate model annotations ([de1d1a4](https://github.com/srobroek/slopvac/commit/de1d1a4ac2e6f104321b155e96bcf99826d21993))


### Performance

* cache judgement prepare projections ([ed6ca3f](https://github.com/srobroek/slopvac/commit/ed6ca3f151eebe8c2ea5e0524318ab014f68e926))
* index document projection ranges ([54acfc9](https://github.com/srobroek/slopvac/commit/54acfc93375062034f2d02210be4359ca8bc7e1d))
* **judgement:** changelog and import order for prepare caching ([c708945](https://github.com/srobroek/slopvac/commit/c7089451149e0a7b466be0b0ffe012c8ce4dc96b))
* **judgement:** make prepare linear in document size ([ecc4e31](https://github.com/srobroek/slopvac/commit/ecc4e31fa58ed7ac64d21fedc875783e8eea0543))


### Documentation

* finish v2 judgement evaluation ([4cd6977](https://github.com/srobroek/slopvac/commit/4cd6977fb62e5acee26ee47bdbfd941d218e517b))
* fix metrics list indentation ([a3b23bc](https://github.com/srobroek/slopvac/commit/a3b23bc863dcdda69a11c5314765ea86feeae3c0))
* **judgement:** fix prose lint wording ([eda4d25](https://github.com/srobroek/slopvac/commit/eda4d259123e75696bf7416f3516b78353254e5e))
* record corporate analytic filler adjudication ([243bfae](https://github.com/srobroek/slopvac/commit/243bfae776e60af3d277f68c9daba43324479301))
* record human-ext arm ([117f9c9](https://github.com/srobroek/slopvac/commit/117f9c95460357bb10588fcf1693315368915a22))
* record human-ext judgement arm ([e2a9536](https://github.com/srobroek/slopvac/commit/e2a9536a912301d952d31441c8167aaf76ceea99))
* spell out corporate analytic filler evidence ([8f920f4](https://github.com/srobroek/slopvac/commit/8f920f497e3f4f6f87e5241b08d4e343e52da43d))

## [2.8.0](https://github.com/srobroek/slopvac/compare/v2.7.0...v2.8.0) (2026-09-20)


### Features

* **judgement:** add noise-floor instrument ([18c5cd1](https://github.com/srobroek/slopvac/commit/18c5cd1e81981d14589478af9499704413a49956))
* **judgement:** default to unique quote salvage ([cdeff1f](https://github.com/srobroek/slopvac/commit/cdeff1fa1b7ad91a1f0762bed34b12354dd362f3))
* **judgement:** guard noise-floor decisions ([6e5a926](https://github.com/srobroek/slopvac/commit/6e5a92686ae59d2e1c3864cb709c7d952f6010e2))


### Bug Fixes

* gate lexical rules by text type ([0cd4f29](https://github.com/srobroek/slopvac/commit/0cd4f295c139b812b09d2fdaa4d67b006f272d47))
* improve absolute assertion precision ([9e2ddbb](https://github.com/srobroek/slopvac/commit/9e2ddbb5891bafb92672de515248f87890a4a99a))
* **judgement:** render rule questions and examples in judgement prompts ([0493862](https://github.com/srobroek/slopvac/commit/049386264442984bdb27ac88e404b5b5fe6bfa34))
* **judgement:** split noise-floor measurement and policy ([01cb1b1](https://github.com/srobroek/slopvac/commit/01cb1b193bc0befe6ea72568e856586fbde6c4cb))
* **judgement:** validate complete response sets ([323fc04](https://github.com/srobroek/slopvac/commit/323fc0471d399791437ccc8357ff054baaf7221e))
* keep non-imperative rule untyped ([ac5f267](https://github.com/srobroek/slopvac/commit/ac5f26733e862f0854aef46dd2566fe27d4ea2a3))
* refine absolute assertion judgement ([b5c7fac](https://github.com/srobroek/slopvac/commit/b5c7fac80b8e4b9ac52f6d10a7333cf73ec22644))
* refine absolute assertion judgement guidance ([e3a7372](https://github.com/srobroek/slopvac/commit/e3a73723e971a039679de82c9ee4d63f5f7ff425))


### Documentation

* fix evaluation record markdown ([c8b023e](https://github.com/srobroek/slopvac/commit/c8b023ea050f2f8411097bca53d19d7e7875158e))
* **judgement:** clarify noise-floor registration ([4f08562](https://github.com/srobroek/slopvac/commit/4f085620f55d4a160138cdf4dc7bd51ffea63399))
* record 2026-09-19 wider judgement evaluation ([d4858b9](https://github.com/srobroek/slopvac/commit/d4858b96d52332ba2274c9201b17ca4253de8819))
* record wider judgement evaluation ([1a50c91](https://github.com/srobroek/slopvac/commit/1a50c919e351d40183e6c99bf8af315b36267c57))
* refine evaluation record prose ([92afdeb](https://github.com/srobroek/slopvac/commit/92afdebdc14f46fdc92ce7a7b0a92790fe4c20b4))
* update evaluation record after human retry ([a74f5c2](https://github.com/srobroek/slopvac/commit/a74f5c29ddb12ac58e319d0cea9b6dce75a3ed1c))

## [2.7.0](https://github.com/srobroek/slopvac/compare/v2.6.0...v2.7.0) (2026-09-19)


### Features

* add Bedrock batch judgement runner ([1030c2b](https://github.com/srobroek/slopvac/commit/1030c2ba66f8942f35f53ad7bfa7ca5c05d2eabb))
* document AWS batch setup ([274fa42](https://github.com/srobroek/slopvac/commit/274fa4233c1dd859be513cffd9d159bb2fdfa593))
* document AWS Bedrock batch setup ([d93aeb3](https://github.com/srobroek/slopvac/commit/d93aeb377431c00b700fd5244a7eb13341725a1b))
* **judgement:** gold-set recall, control false confirms, evidence-gate discards, opt-in unique-quote salvage ([a22c05a](https://github.com/srobroek/slopvac/commit/a22c05af112e8938d79ae2f0354c135ae12b21ca))
* **judgement:** normative preset covers plain imperative paragraphs ([26f8e2f](https://github.com/srobroek/slopvac/commit/26f8e2f32f96c3bfd2e5f9c276d1046125682c68))
* **judgement:** standalone Bedrock batch runner for evaluation calls ([f7078fc](https://github.com/srobroek/slopvac/commit/f7078fca50c994e53bfaff1e518e64e038a0cf0a))
* **lint:** reinstate --mode code-comments on the 2.6.0 comment route ([bd84c00](https://github.com/srobroek/slopvac/commit/bd84c0009f19a365aac3a44f8a00bbd7a8752c14))
* **slopvac-lint:** stable span identity on the shipped projection ([25e7a30](https://github.com/srobroek/slopvac/commit/25e7a303dda8a1abd01ab8ebb70d96d71e4a9064))
* **slopvac:** make inclusive rules opt-in by profile ([1f2b312](https://github.com/srobroek/slopvac/commit/1f2b312752738e7638318c904e67573d8a76418c))
* use 32000 token Bedrock budget ([fba847a](https://github.com/srobroek/slopvac/commit/fba847af4f250b3b09cfb75d94971c3e4acf56e5))


### Bug Fixes

* collect native Anthropic batch output ([6351f25](https://github.com/srobroek/slopvac/commit/6351f2503bab727f70b77802805f404df0464fc5))
* **judgement:** finish --adjudication counts each verdict once with an explicit label map ([a959991](https://github.com/srobroek/slopvac/commit/a959991a8b7e9836ab3b031a04eac94fc2306b66))
* **judgement:** FP-FRAGMENT-UNIT row verdicts count as FP ([3e480aa](https://github.com/srobroek/slopvac/commit/3e480aa8377703fd72a452616297b47f75c0d192))
* **judgement:** gate heading-echo on material redundancy ([f4f7546](https://github.com/srobroek/slopvac/commit/f4f7546c896480001bd0091f3bbc16590096bf2f))
* **judgement:** gold-set review round - shipped v1 schema, evidence-overlap recall, multi-unit spans, unit-only salvage ([5d01773](https://github.com/srobroek/slopvac/commit/5d017733a245ab5b3812d6e1872b902d20657821))
* **judgement:** heading-echo predicate treats locator boilerplate as non-material and normalises derivational forms ([a6aeeeb](https://github.com/srobroek/slopvac/commit/a6aeeeb8e158d3af1ecb934b1a6d3874cd07b381))
* **judgement:** heading-echo redundancy detects new content words and short restatements ([7e068b4](https://github.com/srobroek/slopvac/commit/7e068b45df478902a2cf421431b44fde5a25135f))
* **judgement:** occurrence ordinal on every judgement unit ([0792132](https://github.com/srobroek/slopvac/commit/0792132f6569ebff52c52b3f765b0be85f4b422a))
* **judgement:** ordinal from per-document construction order ([d9305ac](https://github.com/srobroek/slopvac/commit/d9305ac2681810c0f6df861ab6b5ba3c6839fc07))
* **judgement:** plain-paragraph imperative detection uses the text_type classifier; list path unchanged ([a1de89f](https://github.com/srobroek/slopvac/commit/a1de89fe31ed2defc054aa63e2e35e71f7134168))
* **judgement:** repair driver document and response handling ([7f5824a](https://github.com/srobroek/slopvac/commit/7f5824a82b888ca6b50e86d78a8974e1caef5a01))
* **lint:** classifier distinguishes noun-subject homographs and bare imperative Note ([6726932](https://github.com/srobroek/slopvac/commit/6726932b278c19169a1558f2fa75a0ad334079a0))
* **lint:** code-comments review round - config mode precedence, informational skips ([c0f03db](https://github.com/srobroek/slopvac/commit/c0f03db84d4f8c63d84253ead10f6c845f953d4d))
* **lint:** code-comments round 3 - unchecked RST-only targets exit 2, TOML out of prose collection ([cd8ec81](https://github.com/srobroek/slopvac/commit/cd8ec817f41620c5ba54090546aa8909b16504fa))
* **lint:** omit empty notes from the JSON report ([fd62c23](https://github.com/srobroek/slopvac/commit/fd62c23fab3f5648810c9ae5bd351f51e42fc748))
* **lint:** phrasal imperatives after safety markers classify PROCEDURAL ([9e8ae69](https://github.com/srobroek/slopvac/commit/9e8ae6918448e97c490304dac7eb7c256ded077e))
* **lint:** safety-marker imperatives and negative imperatives classify PROCEDURAL ([58b861f](https://github.com/srobroek/slopvac/commit/58b861fa19d647e67ccc4e372be4e8a6efe86f1a))
* make judgement gate reporting-only ([5c52a3f](https://github.com/srobroek/slopvac/commit/5c52a3fca92a35bc82bf2102a364e8544042d686))
* parallelize invoke calls and collect native output ([87f6760](https://github.com/srobroek/slopvac/commit/87f67605a53ae2c6599909750147f1b609e45a1f))
* preserve Bedrock parse diagnostics ([aa03d0c](https://github.com/srobroek/slopvac/commit/aa03d0c7c22f04808aa93c1de22a7a203b05e441))
* reject truncated Bedrock responses ([78362fa](https://github.com/srobroek/slopvac/commit/78362fad36e6f8764ca109eab5f50ea6872febef))
* **slopvac-lint:** span identity review round - text-based ids, unbordered tables, HTML text nodes ([d3d1025](https://github.com/srobroek/slopvac/commit/d3d1025390d97fc43f0ca6c3ed3dc849d6e57a99))
* **slopvac:** compile profile-default rules ([447ccc4](https://github.com/srobroek/slopvac/commit/447ccc46ba8410f1e19e41760a38ba3f9c9358fb))


### Documentation

* explain judgement driver workflow ([071eaa1](https://github.com/srobroek/slopvac/commit/071eaa15dea9499ce827970ef1e9e2a9e86c612d))
* fix AWS runner prose gate ([b64ed97](https://github.com/srobroek/slopvac/commit/b64ed974ce3009796c099551b015bfee6b984e10))
* record deleted AWS bucket accurately ([b1f8d3c](https://github.com/srobroek/slopvac/commit/b1f8d3c77a5b7bc63184a0798b1db486858a3e06))
* **slopvac-lint:** evaluation record schema, normalized records, --adjudication precision ([f82c776](https://github.com/srobroek/slopvac/commit/f82c77692d6ad5b46c483b55352268a8e43f515b))
* **slopvac-lint:** judgement guide review fixes ([f81f81f](https://github.com/srobroek/slopvac/commit/f81f81f6a79e65f043ba90cacc552c415fe40d55))
* **slopvac-lint:** record normalizer review round - single-count adjudications, explicit labels, pre-gate evidence denominator ([686de4e](https://github.com/srobroek/slopvac/commit/686de4e6aa83c09e8dd207510501ba775c34210f))
* **slopvac:** skills README states 26 categories ([2966e93](https://github.com/srobroek/slopvac/commit/2966e93d91233b81d723e1332b39157c1af7bb59))
* **slopvac:** skills README states 26 categories, matching the 2.6.0 inventory ([0b3ace8](https://github.com/srobroek/slopvac/commit/0b3ace821d0e8b07780e9ef654e23603bd58bd84))

## [2.6.0](https://github.com/srobroek/slopvac/compare/v2.5.0...v2.6.0) (2026-09-17)


### Features

* **judgement:** add contract evaluation runner ([af9ef8e](https://github.com/srobroek/slopvac/commit/af9ef8e6f62db72b79a256543d09b4c9ad702080))
* **judgement:** add fact-preservation rewrite checker ([bba1e19](https://github.com/srobroek/slopvac/commit/bba1e1912d97e47da37a98c03f486fd9d47a2546))
* **judgement:** add the prepare/finish/compare evaluation driver ([6f7021f](https://github.com/srobroek/slopvac/commit/6f7021f48cd1f58d426c4db1312cacb6d75d3db4))
* **judgement:** adjudicate model verdicts against the rubric contract ([2df8fdd](https://github.com/srobroek/slopvac/commit/2df8fddbba2bb918de74a1fa217a7c0d78d59596))
* **judgement:** aggregate judgement findings without gating the composite score ([36eb301](https://github.com/srobroek/slopvac/commit/36eb301a452489938f15d51860c47045c56bd37d))
* **judgement:** precision interventions for the dominant false-positive families ([01a4a47](https://github.com/srobroek/slopvac/commit/01a4a47d92f1aa1633539b3597c89f9786290161))
* **judgement:** precision interventions for the four dominant false-positive families ([1beaaa6](https://github.com/srobroek/slopvac/commit/1beaaa68e69dcbfe8517d4a965b38ffe12a6c7d6))
* **judgement:** render deterministic judgement packs ([bf518e0](https://github.com/srobroek/slopvac/commit/bf518e02744eea9162f509cfe03769a89e923d6b))
* **lint:** detect formulaic heading patterns ([971c62c](https://github.com/srobroek/slopvac/commit/971c62c607e8156a2e9abc7f7cb3d0341a9a61c2))
* **slopvac-lint:** add typed judgement rule contracts ([55dc78c](https://github.com/srobroek/slopvac/commit/55dc78c2dc69a5b817369f4ffdf2ed863c52f461))
* **slopvac-lint:** map projected prose to raw bytes and classify unit origin ([74495c2](https://github.com/srobroek/slopvac/commit/74495c2f02ec159168e2a8f8a2fc33a6636b39b9))
* **slopvac-lint:** STE sentence segmentation boundaries ([3522ca4](https://github.com/srobroek/slopvac/commit/3522ca4d10d0ef7e0c491560cbdcb02ac7977adf))
* **slopvac-lint:** Unicode-aware STE token boundaries ([e936045](https://github.com/srobroek/slopvac/commit/e936045d6c214e1d2291d87260b7c395ba89e95a))
* **slopvac:** keep documentation on the current artifact ([9114362](https://github.com/srobroek/slopvac/commit/91143620ff1a344238b01131e28f8fe45cd70287))


### Bug Fixes

* anchor pruning beneath repository root ([2f56dc0](https://github.com/srobroek/slopvac/commit/2f56dc076556aef2394552717c7a15f2a5eaf710))
* close retention policy review findings ([75eb882](https://github.com/srobroek/slopvac/commit/75eb882401d1c9dc6eabd15a3fc390f41b3e7dc2))
* **judgement:** adjudicate in the 1.1.2 order, keep contract-shaped pack identities, record veto details ([a631066](https://github.com/srobroek/slopvac/commit/a6310669061fd612e17a0197d52367b48d8824d5))
* **judgement:** aggregate probe occurrence records per unit in coverage ([a2d1172](https://github.com/srobroek/slopvac/commit/a2d1172e074996f37d7030fca0a035fd23f1af0b))
* **judgement:** check probe and span result rows carry the schema's occurrences shape ([e6d1825](https://github.com/srobroek/slopvac/commit/e6d18251ebc2e7dfb4d2383162e5522dd1b707b2))
* **judgement:** count distinct units, carry component ids, mark the dependence table uncalibrated ([42242dd](https://github.com/srobroek/slopvac/commit/42242dd9fe6b2e80adebe39e516e0c99e91659bb))
* **judgement:** expose Coverage.dropped through the mapping accessor ([d53ee16](https://github.com/srobroek/slopvac/commit/d53ee168de880cb13c57f1ff65cc3c8196e70d08))
* **judgement:** keep score_document under the complexity gate and restore the min_score guard ([d77d267](https://github.com/srobroek/slopvac/commit/d77d267ab9dbfb23d918e35b8b87601dee1bf0c2))
* **judgement:** make the rewrite checker contract-complete ([e6085ea](https://github.com/srobroek/slopvac/commit/e6085ea2a107779db4a47bf6be0afb1a555ce348))
* **judgement:** one eval record model over adjudicated findings; count every host outcome ([4ad7af4](https://github.com/srobroek/slopvac/commit/4ad7af4088dec9291c673052d89f69986728e542))
* **judgement:** re-export judgement_cache_key from eval.runner ([7817ca8](https://github.com/srobroek/slopvac/commit/7817ca85a2dee798c60b64e46c8c945387078616))
* **judgement:** skip non-prose cells, map sentence starts through the document projection, count offset mismatches ([46bf519](https://github.com/srobroek/slopvac/commit/46bf5198abf5d87edb681b922ad3fd91d4e8ed0c))
* **judgement:** use a typos-neutral JCS vector and blank-line the spine list ([e42c2f4](https://github.com/srobroek/slopvac/commit/e42c2f4298fdfc10194cf6cf1bea9f106481618a))
* **judgement:** validate probe row shape, flatten run output, decode report rows, one cache key ([b4bb9b0](https://github.com/srobroek/slopvac/commit/b4bb9b00a2793e723584608a739a162c797e3d65))
* **lint:** correct the contrastive-core provenance and sync README counts with the reference ([9b4d0a2](https://github.com/srobroek/slopvac/commit/9b4d0a2ea0a99108406b37f2b68d00cbf648e4e6))
* **lint:** keep the contrastive core at prose scope ([69e770e](https://github.com/srobroek/slopvac/commit/69e770ed6aaf386345faa631ea74c81d05a871ba))
* name a real policy owner and report partial removals ([07f25b1](https://github.com/srobroek/slopvac/commit/07f25b175e65e1453332f9f568107c59b9a8d683))
* report partial artifact removal failures ([3dd78b7](https://github.com/srobroek/slopvac/commit/3dd78b7151ba8916c4a16da394e2fcd5dc4c2cc8))
* **slopvac-lint:** closed-class openers after dotted initialisms, documented in metrics.md ([b3bed5a](https://github.com/srobroek/slopvac/commit/b3bed5ab3c62e34a6c4005c3a51655ae28e1ac44))
* **slopvac-lint:** keep the document ProjectionMap and locate block bases in projected text ([7b18601](https://github.com/srobroek/slopvac/commit/7b18601f8d43008a6fa6e14472a783a2a66e358f))
* **slopvac-lint:** paths leave the sentence period to segmentation ([e99c352](https://github.com/srobroek/slopvac/commit/e99c3521be40a0ce07145935882ddfeaf47addb6))
* **slopvac-lint:** refresh the rule reference and accept research-record spellings ([6e2d2f3](https://github.com/srobroek/slopvac/commit/6e2d2f3e9b2ff40144c79a6d11d6d7501b778f59))
* **slopvac-lint:** regenerate the rule reference at its shipped path ([510062f](https://github.com/srobroek/slopvac/commit/510062f221e2479be46e4c39c01cb0b5c169124e))
* **slopvac-lint:** repair provenance links and doc lint for PR 79 ([42f8e3c](https://github.com/srobroek/slopvac/commit/42f8e3cf217ef6ef242f9d7f50d36bc5c6daba71))
* **slopvac-lint:** resolve the rubric contract from the repository root in tests ([2b95d98](https://github.com/srobroek/slopvac/commit/2b95d985bdade7c37ed132922d73ecd69a62f5ed))
* **slopvac-lint:** segmentation review round - initialisms, offsets, list items ([00e978d](https://github.com/srobroek/slopvac/commit/00e978d045eee3108c1a93a82d797feef1c35e75))
* **slopvac-lint:** ship contract 1.1.2, compare every judgement record field, close the token-class type ([6fb480e](https://github.com/srobroek/slopvac/commit/6fb480e251bd40436ed74a9733f31a218f8617a9))
* **slopvac-lint:** tokenizer review round - identifiers, paths, decimal digits, attached marks ([ad1e4e3](https://github.com/srobroek/slopvac/commit/ad1e4e3bdcd3be04bf500ff9fe6680bc379c87d9))
* **slopvac-lint:** Unicode-aware phase-1 path and identifier classes ([8c4d245](https://github.com/srobroek/slopvac/commit/8c4d24596977339f259846b71f970d63232881a1))
* **slopvac-lint:** vertical-list items keep their physical line after blank lines ([9edf002](https://github.com/srobroek/slopvac/commit/9edf0029c7d3e53919cc24443a690bb7abf016c1))


### Documentation

* define orchestration and Beads artefact retention ([5ac6a0a](https://github.com/srobroek/slopvac/commit/5ac6a0a3fcabfa1360489ac61532f46b3b282b52))
* document doc-comment linting design ([cd94863](https://github.com/srobroek/slopvac/commit/cd948631d4baa327aa41ea214ec9c1c23dd5d2ae))
* **slopvac-lint:** add distinct-unit reconciliation to the sibling sample record ([9d4ac1e](https://github.com/srobroek/slopvac/commit/9d4ac1eaf24a8535889f1c6151e704222b6f8d3c))
* **slopvac-lint:** blank line before the CLI driver heading (MD022) ([0e931b2](https://github.com/srobroek/slopvac/commit/0e931b2489a9854c60fc8d533c9ae27260ed9e1e))
* **slopvac-lint:** commit the generated 1.1.2 contract and correct the record ([ad66a62](https://github.com/srobroek/slopvac/commit/ad66a6266a8b4e9c36d88d2908465c95e508c3f7))
* **slopvac-lint:** doc-comment design review fixes ([4035341](https://github.com/srobroek/slopvac/commit/40353410f48a86e79f324e2b39392b6172b2cd8b))
* **slopvac-lint:** doc-comment linting design (not implemented) ([72b0aad](https://github.com/srobroek/slopvac/commit/72b0aade96b4543420a2afbbeb9a7bdb7d45e53d))
* **slopvac-lint:** exclude one more bot-blocked citation host from lychee ([9bd8072](https://github.com/srobroek/slopvac/commit/9bd8072661e0cadb5090461ff9a71124e8cb8387))
* **slopvac-lint:** make the research record pass typos and lychee in CI ([bcb9703](https://github.com/srobroek/slopvac/commit/bcb9703edd6ef7a1bb9f332a2feeb7dec3ab3ca5))
* **slopvac-lint:** reconcile local-corpus run counts at distinct-unit granularity ([bd19293](https://github.com/srobroek/slopvac/commit/bd1929317840f2d1885c6f08bc574eb5e8608acc))
* **slopvac-lint:** record the 2026-09-15 judgement rubric review and contract ([d620fe9](https://github.com/srobroek/slopvac/commit/d620fe99f1ca5072cdff7294373429b8959024e0))
* **slopvac-lint:** record the full sibling-repository judgement run ([fa572d0](https://github.com/srobroek/slopvac/commit/fa572d062cb6505123b43e68187461d7010c8b01))
* **slopvac-lint:** record the held-out paired comparison for the precision instrument ([298abc1](https://github.com/srobroek/slopvac/commit/298abc12ae20623517af6c3e65a613f535cde870))
* **slopvac-lint:** record the held-out third-party baseline run ([170ab43](https://github.com/srobroek/slopvac/commit/170ab437d00a2c2958400ccfeb3940912d8ed825))
* **slopvac-lint:** record the local-corpus judgement run with hand adjudication ([7da8921](https://github.com/srobroek/slopvac/commit/7da8921b60bc6cc214f5cdb161651f3dffd6e084))
* **slopvac-lint:** record the README smoke per-finding diff and artefact identities ([f2e4455](https://github.com/srobroek/slopvac/commit/f2e4455fba10701d0134dae9c35f9551ce20c6d3))
* **slopvac-lint:** record the sibling-repository judgement sample and frozen corpus ([01bc29e](https://github.com/srobroek/slopvac/commit/01bc29e3bc3a6a898bcaaaa183d0ac046b0db012))
* **slopvac-lint:** record the unified diff of rewrites the judgement layer proposed on the local corpus ([a291998](https://github.com/srobroek/slopvac/commit/a291998c2d05ca3647ab4d55501f7e3c7332c8b0))
* **slopvac-lint:** regenerate the rule reference after the judgement question rewrites ([5e158c3](https://github.com/srobroek/slopvac/commit/5e158c3182695bee25f215eb70a244b79d255731))
* **slopvac-lint:** remove a double blank line (MD012) ([c0284fd](https://github.com/srobroek/slopvac/commit/c0284fd346758f4df76822f1f1daf4ab7e315832))
* **slopvac-lint:** revise rubric contract to 1.1.1 for the 66th judgement rule ([3e60c5b](https://github.com/srobroek/slopvac/commit/3e60c5b5bc5427a1cde7702c951de4d23e4bcda7))
* **slopvac-lint:** state measured confirm precision and the reader policy for judgement confirms ([9008662](https://github.com/srobroek/slopvac/commit/9008662f7923b201cd7213a105af5dd880baaf7a))
* **slopvac-lint:** state what the held-out comparison does not measure ([a16cdb1](https://github.com/srobroek/slopvac/commit/a16cdb1c93e8b97b65e5a548cb85373f90f4968a))

## [2.5.0](https://github.com/srobroek/slopvac/compare/v2.4.0...v2.5.0) (2026-09-15)


### Features

* add hunk-scoped lint and safe fixes ([b7ae901](https://github.com/srobroek/slopvac/commit/b7ae901816e832f7ade69acd8ff8cc5750981bb7))

## [2.4.0](https://github.com/srobroek/slopvac/compare/v2.3.2...v2.4.0) (2026-09-15)


### Features

* **lint:** add precise comment analysis pipeline ([23dc16e](https://github.com/srobroek/slopvac/commit/23dc16e998978ba91dc569405e6d3716682eee5f))


### Bug Fixes

* **ci:** satisfy lint gates ([bd3a84c](https://github.com/srobroek/slopvac/commit/bd3a84c3b254de6357e3390491ec69c7ae615be5))
* parse TOML multiline quote runs ([df7ba44](https://github.com/srobroek/slopvac/commit/df7ba4412387c474dc8ef646a8d594dc44c1c7eb))
* **vale:** normalize legacy comment line mappings ([fdfd969](https://github.com/srobroek/slopvac/commit/fdfd96985ede4d77197ac75745709bf15537ab31))

## [2.3.2](https://github.com/srobroek/slopvac/compare/v2.3.1...v2.3.2) (2026-09-14)


### Bug Fixes

* **lint:** keep emoji heading ranges literal ([#72](https://github.com/srobroek/slopvac/issues/72)) ([e37f8f2](https://github.com/srobroek/slopvac/commit/e37f8f2869f25c847420416ce476d2d396cc7a46))


### Documentation

* **audit:** name the four missed tells precisely; scope the pinned claim; annotate the 27 count ([#68](https://github.com/srobroek/slopvac/issues/68)) ([daa61cc](https://github.com/srobroek/slopvac/commit/daa61cceff6a39dc9e96791445103155a812522f))

## [2.3.1](https://github.com/srobroek/slopvac/compare/v2.3.0...v2.3.1) (2026-09-13)


### Bug Fixes

* **action:** move Vale and composite logic to Python ([#64](https://github.com/srobroek/slopvac/issues/64)) ([948329f](https://github.com/srobroek/slopvac/commit/948329f9a475a6a17eb82825fc031a02ef3ff962))


### Refactors

* **agnix:** replace shell checks with Python ([#65](https://github.com/srobroek/slopvac/issues/65)) ([438db46](https://github.com/srobroek/slopvac/commit/438db46f522ac3917625c91ce08798fecf69482e))


### Documentation

* **audit:** correct the judgement exceptions count; pin the narrowed rule's probe matrix ([#66](https://github.com/srobroek/slopvac/issues/66)) ([eac6833](https://github.com/srobroek/slopvac/commit/eac6833259dc27adc2920022bbc387e0f2c096b8))

## [2.3.0](https://github.com/srobroek/slopvac/compare/v2.2.0...v2.3.0) (2026-09-13)


### Features

* audit follow-ups: per-target config, native reach, Vale messages, dash gate ([#58](https://github.com/srobroek/slopvac/issues/58)) ([f847b02](https://github.com/srobroek/slopvac/commit/f847b027c1f5a5d481074990cb49379b3a3a19fb))
* rule, steering and code audit of 2026-09-12 ([#56](https://github.com/srobroek/slopvac/issues/56)) ([f7f2ad8](https://github.com/srobroek/slopvac/commit/f7f2ad84f97df804ed629b4298dd2369f9201c4c))


### Bug Fixes

* audit follow-ups 2: HTML/MDX prose, .rst converter gate, composite-action contract ([#59](https://github.com/srobroek/slopvac/issues/59)) ([9f0c426](https://github.com/srobroek/slopvac/commit/9f0c42634eb5214cf4f795e3927fd2b5e4b1f117))
* audit follow-ups 3: STE tokenizer and segmenter per docs/metrics.md ([#60](https://github.com/srobroek/slopvac/issues/60)) ([b4ea1df](https://github.com/srobroek/slopvac/commit/b4ea1dfac31a6fad7e5dd2a1877ee264d74691d0))
* **cli:** emit the requested report format when every target is excluded ([#61](https://github.com/srobroek/slopvac/issues/61)) ([e6799aa](https://github.com/srobroek/slopvac/commit/e6799aab957ea2d911781383efc2b2c4fd2d92b3))

## [2.2.0](https://github.com/srobroek/slopvac/compare/v2.1.0...v2.2.0) (2026-09-09)


### Features

* complete review hardening ([41921b5](https://github.com/srobroek/slopvac/commit/41921b52f4ce10aa420ce030103c6ddef2289e47))


### Bug Fixes

* **lint:** serialize Vale cache and skip Vale-owned fallback rules ([daf9629](https://github.com/srobroek/slopvac/commit/daf9629b40a9e962fe162848c696d011051266f7))
* **lint:** sort cache imports ([e2eaa7b](https://github.com/srobroek/slopvac/commit/e2eaa7bf832423b3981cc12adfd8bc402dbc1baf))


### Documentation

* split density scoring explanation ([24994c5](https://github.com/srobroek/slopvac/commit/24994c5588758b935d6bcd58c599c694b54e4e72))
* split scoring inputs for clarity ([d635eb9](https://github.com/srobroek/slopvac/commit/d635eb9c878a26ade695080f1318d54b3da67ba9))

## [2.1.0](https://github.com/srobroek/slopvac/compare/v2.0.0...v2.1.0) (2026-09-09)


### Features

* **action:** expose warnings, suggestions, documents and words ([#43](https://github.com/srobroek/slopvac/issues/43)) ([962cb83](https://github.com/srobroek/slopvac/commit/962cb8318e03845c6a1ac18acfbfbef4c03ee7c3))
* **lint:** category severity floor ([#39](https://github.com/srobroek/slopvac/issues/39)) ([f6b44ff](https://github.com/srobroek/slopvac/commit/f6b44ffffea453e75b8bc989258eb5796537157e))


### Bug Fixes

* **lint:** apply the 2026-09-09 review, split the large modules, drop the legacy Vale tree ([#38](https://github.com/srobroek/slopvac/issues/38)) ([18c37dc](https://github.com/srobroek/slopvac/commit/18c37dcaf2d11ef43ab9cf4610cae0664e2644af))
* **release:** stop stamping the OMP marketplace symlink ([#45](https://github.com/srobroek/slopvac/issues/45)) ([0ce2f1c](https://github.com/srobroek/slopvac/commit/0ce2f1c6fabd1c2c8c6ad5b4057cf408c55f0eeb))

## [2.0.0](https://github.com/srobroek/slopvac/compare/v1.0.3...v2.0.0) (2026-09-08)


### ⚠ BREAKING CHANGES

* Remove the APM manifest and compiled instruction adapters.

### Features

* replace APM packaging with native skills ([04b18dd](https://github.com/srobroek/slopvac/commit/04b18dd00e6b6cb5282e1e980d95183e490b88b3))


### Bug Fixes

* **ci:** declare manual publish inputs ([0fd060a](https://github.com/srobroek/slopvac/commit/0fd060abd67811312c2e517b77d34ca21e24a404))
* **ci:** harden staged instruction validation ([0423c89](https://github.com/srobroek/slopvac/commit/0423c89913ce5e69f43fc960d352ee053d067471))
* fail closed when staged diff cannot be read ([c1b2020](https://github.com/srobroek/slopvac/commit/c1b20208174c60be3bb8ab1ea7fa9179e7229d94))
* preserve every existing git hook ([320c7ae](https://github.com/srobroek/slopvac/commit/320c7ae7b13b36208693eee6b939c3f3673e5449))
* reject hook path collisions ([#37](https://github.com/srobroek/slopvac/issues/37)) ([146d4fc](https://github.com/srobroek/slopvac/commit/146d4fc9800897268d1f04599ab022344014fe48))


### Documentation

* resolve current prose findings ([d0fe206](https://github.com/srobroek/slopvac/commit/d0fe20625c7d36a918b3e11374954cfc2ceb1f4f))
* tighten development instructions ([f5ee697](https://github.com/srobroek/slopvac/commit/f5ee69770e3f88b6ca2e2f93f4f7e0d0e2bd482a))

## [1.0.3](https://github.com/srobroek/slopvac/compare/v1.0.2...v1.0.3) (2026-09-08)


### Bug Fixes

* correct Unicode matching and reject incomplete checks ([#33](https://github.com/srobroek/slopvac/issues/33)) ([b183001](https://github.com/srobroek/slopvac/commit/b1830014847fd679c40abc06d65bd18099c2f8d5))

## [1.0.2](https://github.com/srobroek/slopvac/compare/v1.0.1...v1.0.2) (2026-09-08)


### Bug Fixes

* load documentation skills through native OMP discovery ([#31](https://github.com/srobroek/slopvac/issues/31)) ([7251091](https://github.com/srobroek/slopvac/commit/7251091112cf6846102fa9ff8adc346f49abebc4))

## [1.0.1](https://github.com/srobroek/slopvac/compare/v0.2.0...v1.0.1) (2026-08-21)


### Bug Fixes

* **apm:** restore the packaged plugin skills ([#29](https://github.com/srobroek/slopvac/issues/29)) ([bec61bb](https://github.com/srobroek/slopvac/commit/bec61bb89a88603363109ee11769c195df837531))

## [0.2.0](https://github.com/srobroek/slopvac/compare/v0.1.0...v0.2.0) (2026-08-20)


### ⚠ BREAKING CHANGES

* package versions restart at 0.1.0; the published slopvac 1.0.0 on PyPI is being yanked in favour of 0.1.0.
* `slopvac-lint` no longer installs or imports. The command is `slopvac`, the module is `slopvac`, and `pip install slopvac-lint` finds nothing.
* **write-docs:** requires the vale binary on PATH (mise use -g vale, or brew install vale). Suppression syntax changes from <!-- write-docs:allow E2 --> to Vale's <!-- vale WriteDocs.SlopLexicon = NO --> off/on pairs, which are block-scoped rather than line-scoped.
* docs-specs.project-docs.context.md is removed; installs relying on markdown-wide doc-style steering must add the write-docs package.

### Features

* add the Epigram rule, sharpen the reviewer, wire release-please ([c4f24a0](https://github.com/srobroek/slopvac/commit/c4f24a01f2eaab19f9c8cd7f0398bf176fd1a1d7))
* add UnrequestedReassurance, restructure docs around the agent flow ([d9b4826](https://github.com/srobroek/slopvac/commit/d9b482628f312b3467df540fe3adc6c7eca0ab42))
* **codex:** add first-class APM parity across packages ([879fa56](https://github.com/srobroek/slopvac/commit/879fa560206e7ad156a7801909726649bd15ab6c))
* extract slopvac from agentic-packages ([4893f53](https://github.com/srobroek/slopvac/commit/4893f5335160397b064baa192ad1c753a14d7095))
* flag unasked-for rationale when reviewing prose ([#6](https://github.com/srobroek/slopvac/issues/6)) ([65a5c1c](https://github.com/srobroek/slopvac/commit/65a5c1ce8b148fe95b3c3f215f76c86a98ebcbcb))
* split the linter into its own package and publish it to PyPI ([#10](https://github.com/srobroek/slopvac/issues/10)) ([29d6a80](https://github.com/srobroek/slopvac/commit/29d6a802562e6454bc2131e8ac7eb24eab72c1bf))
* write-docs skill for slop-free, release-focused documentation ([#522](https://github.com/srobroek/slopvac/issues/522)) ([b516adb](https://github.com/srobroek/slopvac/commit/b516adb5ed8789b2b737c5876f75f2fbc809e755))
* **write-docs:** gate over-writing, split the tells catalogue ([1797522](https://github.com/srobroek/slopvac/commit/1797522b3b38f9e8fcbb3bff9426829831c6ae4c))
* **write-docs:** gate Unicode dashes in code, add the PostToolUse prose gate ([4e27321](https://github.com/srobroek/slopvac/commit/4e27321541f6f6d45397e3491d0326be4ac4b11f))
* **write-docs:** mechanise chat-session leakage as E5; add nine tells ([d69f28e](https://github.com/srobroek/slopvac/commit/d69f28ef344cda6928e56c9e6de6ae787bc69d9a))
* **write-docs:** project-owned Vale config with per-rule overrides ([aed0b98](https://github.com/srobroek/slopvac/commit/aed0b9840be249d99c59ac0d490408f0f351621f))
* **write-docs:** publish the prose rules as granular Vale packages ([58dd09a](https://github.com/srobroek/slopvac/commit/58dd09a43eb8759f2caa081c22abd91ed469a8c4))
* **write-docs:** replace slop-lint.py with a Vale prose gate ([73004af](https://github.com/srobroek/slopvac/commit/73004afce910267c555afce809d0b3ee30ab0af9))
* **write-docs:** split the gate into review-docs, publish styles on release ([e2fd715](https://github.com/srobroek/slopvac/commit/e2fd715b09cb033947ec596e6799aa5fdb249598))
* **write-docs:** trigger on buried doc tasks + SubagentStart discipline hook ([#526](https://github.com/srobroek/slopvac/issues/526)) ([e6eb0c7](https://github.com/srobroek/slopvac/commit/e6eb0c76bf65ae9a28309130abebb227c2f8b594))


### Bug Fixes

* **apm:** declare the marketplace owner, drop the deprecated target ([#27](https://github.com/srobroek/slopvac/issues/27)) ([ec8914c](https://github.com/srobroek/slopvac/commit/ec8914c94d11b45d16061eddc197e13258def9b0))
* **apm:** point tagPattern at the lockstep tag ([#24](https://github.com/srobroek/slopvac/issues/24)) ([525f845](https://github.com/srobroek/slopvac/commit/525f845c195184fd3a1a1b7215d855f6e3141af0))
* **ci:** drop the stale packages glob from yamllint ([d56ff19](https://github.com/srobroek/slopvac/commit/d56ff1998e2010c472bd08bf20fbc2ed3296ed38))
* **ci:** pass the App credential as client-id ([#18](https://github.com/srobroek/slopvac/issues/18)) ([3f97f1a](https://github.com/srobroek/slopvac/commit/3f97f1a02c5a462a1058118466105c8fb0b0a0f6))
* **ci:** require both app credentials before minting a token ([8adb558](https://github.com/srobroek/slopvac/commit/8adb55854e2e120276c0f2d60dfb9c720ab92820))
* **ci:** satisfy yamllint, validate rules by loading them ([67b3a80](https://github.com/srobroek/slopvac/commit/67b3a8037ff8bd8666a7faa3b1a9be94e9b5ed01))
* **config:** gate migration.md and exclusions.md instead of excluding them ([#22](https://github.com/srobroek/slopvac/issues/22)) ([3f2d51b](https://github.com/srobroek/slopvac/commit/3f2d51b6b6e420566ed1fa99c75f3e7049150627))
* cut the CLI output, and fix the Vale gate it exposed ([#21](https://github.com/srobroek/slopvac/issues/21)) ([8e35e77](https://github.com/srobroek/slopvac/commit/8e35e77203f9c218fdace99dfff2c63cdb8c704b))
* keep package artifacts stable after tests ([#629](https://github.com/srobroek/slopvac/issues/629)) ([caf391e](https://github.com/srobroek/slopvac/commit/caf391e8d229ca0c095d516736c5876bdab83923))
* point every URL at slopvac, not agentic-packages ([999d1c3](https://github.com/srobroek/slopvac/commit/999d1c3078a7bd8fbd7d6c52ff67fe26db3dad58))
* **reference:** drop the version from the generated header ([#26](https://github.com/srobroek/slopvac/issues/26)) ([4f24443](https://github.com/srobroek/slopvac/commit/4f24443517fcdf7aa0f46ca6a500bad2b09db083))
* **release:** give the APM package its own release-please component ([#16](https://github.com/srobroek/slopvac/issues/16)) ([7c577b2](https://github.com/srobroek/slopvac/commit/7c577b2eddc22d0d4dbf5d5be155afa2a79ffdc2))
* repair suppression annotations, un-exclude docs/, release in lockstep ([#23](https://github.com/srobroek/slopvac/issues/23)) ([dfe2842](https://github.com/srobroek/slopvac/commit/dfe2842c859cd875fc7b8e3e8b4915f7eab35614))
* **vale:** disable DoubleHyphen, which fires on the house dash ([#17](https://github.com/srobroek/slopvac/issues/17)) ([abe47b6](https://github.com/srobroek/slopvac/commit/abe47b6f2ebc539c007109fd1271d08e46a53880))


### Refactors

* flatten the package to the repo root ([921a218](https://github.com/srobroek/slopvac/commit/921a218010e4ab77f4bc05ee80def1cd27f29539))
* **write-docs:** drop the lexical-era appendix, calibrate over-writing ([48ae5a5](https://github.com/srobroek/slopvac/commit/48ae5a5ee8b764d3a11393f62fe07f80ebd3e003))


### Documentation

* document Kiro installation ([a97776c](https://github.com/srobroek/slopvac/commit/a97776c32256e9f89adf4d59d48e86d99cc70f49))
* rename the heading the gate flagged ([5217a3b](https://github.com/srobroek/slopvac/commit/5217a3b0d9dfba4d75804930be9443f67d44195d))
* state the file-format limits instead of teasing them ([eb6e31a](https://github.com/srobroek/slopvac/commit/eb6e31a589afdfe719c520802996adf2bc1eef8b))
* tighten the intro, document every dependency ([1de012e](https://github.com/srobroek/slopvac/commit/1de012ecb152fad398a88b158c3cb73e55d376ec))
* **write-docs:** add ai-tells reference with progressive-disclosure pointers ([#545](https://github.com/srobroek/slopvac/issues/545)) ([5ac1718](https://github.com/srobroek/slopvac/commit/5ac1718107061b1fcf224da5a30e289f614c69fc))
* **write-docs:** modernize ai-tells for current model generations ([#546](https://github.com/srobroek/slopvac/issues/546)) ([32f67bb](https://github.com/srobroek/slopvac/commit/32f67bb58f5512257137dddd099ca0d02c0bd49e))


### Chores

* reset all packages to 0.1.0 for pre-release ([#20](https://github.com/srobroek/slopvac/issues/20)) ([79cc6d3](https://github.com/srobroek/slopvac/commit/79cc6d3eaefb96ca8290146929d2930fb2a7540b))

## [2.0.1](https://github.com/srobroek/slopvac/compare/slopvac-repo--v2.0.0...slopvac-repo--v2.0.1) (2026-08-18)


### Bug Fixes

* **ci:** require both app credentials before minting a token ([8adb558](https://github.com/srobroek/slopvac/commit/8adb55854e2e120276c0f2d60dfb9c720ab92820))
* **release:** give the APM package its own release-please component ([#16](https://github.com/srobroek/slopvac/issues/16)) ([7c577b2](https://github.com/srobroek/slopvac/commit/7c577b2eddc22d0d4dbf5d5be155afa2a79ffdc2))

## [2.0.0](https://github.com/srobroek/slopvac/compare/slopvac-repo--v1.0.1...slopvac-repo--v2.0.0) (2026-08-18)


### ⚠ BREAKING CHANGES

* `slopvac-lint` no longer installs or imports. The command is `slopvac`, the module is `slopvac`, and `pip install slopvac-lint` finds nothing.
* **write-docs:** requires the vale binary on PATH (mise use -g vale, or brew install vale). Suppression syntax changes from <!-- write-docs:allow E2 --> to Vale's <!-- vale WriteDocs.SlopLexicon = NO --> off/on pairs, which are block-scoped rather than line-scoped.
* docs-specs.project-docs.context.md is removed; installs relying on markdown-wide doc-style steering must add the write-docs package.

### Features

* add the Epigram rule, sharpen the reviewer, wire release-please ([c4f24a0](https://github.com/srobroek/slopvac/commit/c4f24a01f2eaab19f9c8cd7f0398bf176fd1a1d7))
* add UnrequestedReassurance, restructure docs around the agent flow ([d9b4826](https://github.com/srobroek/slopvac/commit/d9b482628f312b3467df540fe3adc6c7eca0ab42))
* **codex:** add first-class APM parity across packages ([879fa56](https://github.com/srobroek/slopvac/commit/879fa560206e7ad156a7801909726649bd15ab6c))
* extract slopvac from agentic-packages ([4893f53](https://github.com/srobroek/slopvac/commit/4893f5335160397b064baa192ad1c753a14d7095))
* flag unasked-for rationale when reviewing prose ([#6](https://github.com/srobroek/slopvac/issues/6)) ([65a5c1c](https://github.com/srobroek/slopvac/commit/65a5c1ce8b148fe95b3c3f215f76c86a98ebcbcb))
* split the linter into its own package and publish it to PyPI ([#10](https://github.com/srobroek/slopvac/issues/10)) ([29d6a80](https://github.com/srobroek/slopvac/commit/29d6a802562e6454bc2131e8ac7eb24eab72c1bf))
* write-docs skill for slop-free, release-focused documentation ([#522](https://github.com/srobroek/slopvac/issues/522)) ([b516adb](https://github.com/srobroek/slopvac/commit/b516adb5ed8789b2b737c5876f75f2fbc809e755))
* **write-docs:** gate over-writing, split the tells catalogue ([1797522](https://github.com/srobroek/slopvac/commit/1797522b3b38f9e8fcbb3bff9426829831c6ae4c))
* **write-docs:** gate Unicode dashes in code, add the PostToolUse prose gate ([4e27321](https://github.com/srobroek/slopvac/commit/4e27321541f6f6d45397e3491d0326be4ac4b11f))
* **write-docs:** mechanise chat-session leakage as E5; add nine tells ([d69f28e](https://github.com/srobroek/slopvac/commit/d69f28ef344cda6928e56c9e6de6ae787bc69d9a))
* **write-docs:** project-owned Vale config with per-rule overrides ([aed0b98](https://github.com/srobroek/slopvac/commit/aed0b9840be249d99c59ac0d490408f0f351621f))
* **write-docs:** publish the prose rules as granular Vale packages ([58dd09a](https://github.com/srobroek/slopvac/commit/58dd09a43eb8759f2caa081c22abd91ed469a8c4))
* **write-docs:** replace slop-lint.py with a Vale prose gate ([73004af](https://github.com/srobroek/slopvac/commit/73004afce910267c555afce809d0b3ee30ab0af9))
* **write-docs:** split the gate into review-docs, publish styles on release ([e2fd715](https://github.com/srobroek/slopvac/commit/e2fd715b09cb033947ec596e6799aa5fdb249598))
* **write-docs:** trigger on buried doc tasks + SubagentStart discipline hook ([#526](https://github.com/srobroek/slopvac/issues/526)) ([e6eb0c7](https://github.com/srobroek/slopvac/commit/e6eb0c76bf65ae9a28309130abebb227c2f8b594))


### Bug Fixes

* **ci:** drop the stale packages glob from yamllint ([d56ff19](https://github.com/srobroek/slopvac/commit/d56ff1998e2010c472bd08bf20fbc2ed3296ed38))
* **ci:** satisfy yamllint, validate rules by loading them ([67b3a80](https://github.com/srobroek/slopvac/commit/67b3a8037ff8bd8666a7faa3b1a9be94e9b5ed01))
* keep package artifacts stable after tests ([#629](https://github.com/srobroek/slopvac/issues/629)) ([caf391e](https://github.com/srobroek/slopvac/commit/caf391e8d229ca0c095d516736c5876bdab83923))
* point every URL at slopvac, not agentic-packages ([999d1c3](https://github.com/srobroek/slopvac/commit/999d1c3078a7bd8fbd7d6c52ff67fe26db3dad58))


### Refactors

* flatten the package to the repo root ([921a218](https://github.com/srobroek/slopvac/commit/921a218010e4ab77f4bc05ee80def1cd27f29539))
* **write-docs:** drop the lexical-era appendix, calibrate over-writing ([48ae5a5](https://github.com/srobroek/slopvac/commit/48ae5a5ee8b764d3a11393f62fe07f80ebd3e003))


### Documentation

* document Kiro installation ([a97776c](https://github.com/srobroek/slopvac/commit/a97776c32256e9f89adf4d59d48e86d99cc70f49))
* rename the heading the gate flagged ([5217a3b](https://github.com/srobroek/slopvac/commit/5217a3b0d9dfba4d75804930be9443f67d44195d))
* state the file-format limits instead of teasing them ([eb6e31a](https://github.com/srobroek/slopvac/commit/eb6e31a589afdfe719c520802996adf2bc1eef8b))
* tighten the intro, document every dependency ([1de012e](https://github.com/srobroek/slopvac/commit/1de012ecb152fad398a88b158c3cb73e55d376ec))
* **write-docs:** add ai-tells reference with progressive-disclosure pointers ([#545](https://github.com/srobroek/slopvac/issues/545)) ([5ac1718](https://github.com/srobroek/slopvac/commit/5ac1718107061b1fcf224da5a30e289f614c69fc))
* **write-docs:** modernize ai-tells for current model generations ([#546](https://github.com/srobroek/slopvac/issues/546)) ([32f67bb](https://github.com/srobroek/slopvac/commit/32f67bb58f5512257137dddd099ca0d02c0bd49e))

## [1.0.1](https://github.com/srobroek/slopvac/compare/slopvac--v1.0.0...slopvac--v1.0.1) (2026-07-27)


### Documentation

* rename the heading the gate flagged ([5217a3b](https://github.com/srobroek/slopvac/commit/5217a3b0d9dfba4d75804930be9443f67d44195d))

## [1.0.0](https://github.com/srobroek/slopvac/compare/slopvac--v0.1.0...slopvac--v1.0.0) (2026-07-27)


### ⚠ BREAKING CHANGES

* **write-docs:** requires the vale binary on PATH (mise use -g vale, or brew install vale). Suppression syntax changes from <!-- write-docs:allow E2 --> to Vale's <!-- vale WriteDocs.SlopLexicon = NO --> off/on pairs, which are block-scoped rather than line-scoped.
* docs-specs.project-docs.context.md is removed; installs relying on markdown-wide doc-style steering must add the write-docs package.

### Features

* add the Epigram rule, sharpen the reviewer, wire release-please ([c4f24a0](https://github.com/srobroek/slopvac/commit/c4f24a01f2eaab19f9c8cd7f0398bf176fd1a1d7))
* add UnrequestedReassurance, restructure docs around the agent flow ([d9b4826](https://github.com/srobroek/slopvac/commit/d9b482628f312b3467df540fe3adc6c7eca0ab42))
* **codex:** add first-class APM parity across packages ([879fa56](https://github.com/srobroek/slopvac/commit/879fa560206e7ad156a7801909726649bd15ab6c))
* extract slopvac from agentic-packages ([4893f53](https://github.com/srobroek/slopvac/commit/4893f5335160397b064baa192ad1c753a14d7095))
* write-docs skill for slop-free, release-focused documentation ([#522](https://github.com/srobroek/slopvac/issues/522)) ([b516adb](https://github.com/srobroek/slopvac/commit/b516adb5ed8789b2b737c5876f75f2fbc809e755))
* **write-docs:** gate over-writing, split the tells catalogue ([1797522](https://github.com/srobroek/slopvac/commit/1797522b3b38f9e8fcbb3bff9426829831c6ae4c))
* **write-docs:** gate Unicode dashes in code, add the PostToolUse prose gate ([4e27321](https://github.com/srobroek/slopvac/commit/4e27321541f6f6d45397e3491d0326be4ac4b11f))
* **write-docs:** mechanise chat-session leakage as E5; add nine tells ([d69f28e](https://github.com/srobroek/slopvac/commit/d69f28ef344cda6928e56c9e6de6ae787bc69d9a))
* **write-docs:** project-owned Vale config with per-rule overrides ([aed0b98](https://github.com/srobroek/slopvac/commit/aed0b9840be249d99c59ac0d490408f0f351621f))
* **write-docs:** publish the prose rules as granular Vale packages ([58dd09a](https://github.com/srobroek/slopvac/commit/58dd09a43eb8759f2caa081c22abd91ed469a8c4))
* **write-docs:** replace slop-lint.py with a Vale prose gate ([73004af](https://github.com/srobroek/slopvac/commit/73004afce910267c555afce809d0b3ee30ab0af9))
* **write-docs:** split the gate into review-docs, publish styles on release ([e2fd715](https://github.com/srobroek/slopvac/commit/e2fd715b09cb033947ec596e6799aa5fdb249598))
* **write-docs:** trigger on buried doc tasks + SubagentStart discipline hook ([#526](https://github.com/srobroek/slopvac/issues/526)) ([e6eb0c7](https://github.com/srobroek/slopvac/commit/e6eb0c76bf65ae9a28309130abebb227c2f8b594))


### Bug Fixes

* **ci:** drop the stale packages glob from yamllint ([d56ff19](https://github.com/srobroek/slopvac/commit/d56ff1998e2010c472bd08bf20fbc2ed3296ed38))
* **ci:** satisfy yamllint, validate rules by loading them ([67b3a80](https://github.com/srobroek/slopvac/commit/67b3a8037ff8bd8666a7faa3b1a9be94e9b5ed01))
* keep package artifacts stable after tests ([#629](https://github.com/srobroek/slopvac/issues/629)) ([caf391e](https://github.com/srobroek/slopvac/commit/caf391e8d229ca0c095d516736c5876bdab83923))
* point every URL at slopvac, not agentic-packages ([999d1c3](https://github.com/srobroek/slopvac/commit/999d1c3078a7bd8fbd7d6c52ff67fe26db3dad58))


### Refactors

* flatten the package to the repo root ([921a218](https://github.com/srobroek/slopvac/commit/921a218010e4ab77f4bc05ee80def1cd27f29539))
* **write-docs:** drop the lexical-era appendix, calibrate over-writing ([48ae5a5](https://github.com/srobroek/slopvac/commit/48ae5a5ee8b764d3a11393f62fe07f80ebd3e003))


### Documentation

* document Kiro installation ([a97776c](https://github.com/srobroek/slopvac/commit/a97776c32256e9f89adf4d59d48e86d99cc70f49))
* state the file-format limits instead of teasing them ([eb6e31a](https://github.com/srobroek/slopvac/commit/eb6e31a589afdfe719c520802996adf2bc1eef8b))
* tighten the intro, document every dependency ([1de012e](https://github.com/srobroek/slopvac/commit/1de012ecb152fad398a88b158c3cb73e55d376ec))
* **write-docs:** add ai-tells reference with progressive-disclosure pointers ([#545](https://github.com/srobroek/slopvac/issues/545)) ([5ac1718](https://github.com/srobroek/slopvac/commit/5ac1718107061b1fcf224da5a30e289f614c69fc))
* **write-docs:** modernize ai-tells for current model generations ([#546](https://github.com/srobroek/slopvac/issues/546)) ([32f67bb](https://github.com/srobroek/slopvac/commit/32f67bb58f5512257137dddd099ca0d02c0bd49e))

* fix judgement coverage and enforce complete evaluation-record measurements (slopvac-cz0.23)

## Changelog

* gate lexical rules on the repaired sentence `text_type` classifier

* keep `instruction-not-imperative` untyped because its bad examples are deliberately descriptive violations

* document the official v2 judgement evaluation, tolerant finish, shared-population comparison, and adjudicated precision metrics (slopvac-cz0.36)
