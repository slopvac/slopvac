# Changelog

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
