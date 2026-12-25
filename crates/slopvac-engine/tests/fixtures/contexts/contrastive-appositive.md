<!-- rule: core:ai-tells-structure.contrastive-appositive -->

<!-- fires: tp, the negated term is new to the text -->
The module loads files. The parser reads JSON; it does not read YAML.

<!-- silent: fp, the negation is a requirement (requirement skip and pattern lookahead) -->
The module loads files. The parser reads JSON; it must not read YAML.

<!-- silent: fp, the negated clause says need, which the requirement tagger lacks (pattern lookahead) -->
The parser checks inputs; it does not need the network.

<!-- silent: fp, the negated clause says require (requirement skip and pattern lookahead) -->
The client signs requests; it does not require a token.

<!-- silent: fp, the tagger tags only and the negated clause has no requirement word (requirement skip only) -->
The parser reads only JSON; it does not read YAML.

<!-- fires: tp, nine spaces after the period still start the next sentence -->
The tool loads files.         The parser reads JSON; it does not read YAML.

<!-- fires: tp, 200 spaces after the period are the longest gap that still starts the next sentence -->
The tool loads files.                                                                                                                                                                                                        The parser reads JSON; it does not read YAML.

<!-- silent: fp, 201 spaces after the period: the lookbehind stops at 200, so no match starts -->
The tool loads files.                                                                                                                                                                                                         The parser reads JSON; it does not read YAML.

<!-- fires: tp, a requirement in the sentence before is outside the tag -->
The parser must read JSON. The tool reads files; it does not read sockets.

<!-- silent: fp, the sentence before names the negated term (negated-antecedent) -->
We ship YAML. The parser reads JSON; it does not read YAML.

<!-- silent: fp, the sentence two back names the negated term (negated-antecedent) -->
We ship YAML. It is small. The parser reads JSON; it does not read YAML.

<!-- fires: tp, the negated term is three sentences back, outside the window -->
We ship YAML. It is small. It is fast. The parser reads JSON; it does not read YAML.

<!-- silent: fp, the negated clause names a backticked literal (pattern lookahead) -->
The module loads data. The parser reads JSON; it does not read `yaml` input.

<!-- fires: known fp, a real limit with no requirement word or antecedent (docker corpus document) -->
The Docker daemon binds to a Unix socket, not a TCP port.

<!-- fires: tp, a line under an Expect label keeps its appositive contrast (the label tags negative-guarantee-core only) -->
**Expect (negative):** no run reads any text of the package. The encrypted file is refused by its manifest, not by parsing the bytes of its entry.

<!-- silent: fp, a requirement sentence is still skipped -->
The encrypted file must be refused by its manifest, not by parsing the bytes of its entry.

<!-- silent: the rewrite of a former rule example -->
The parser reads JSON.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
The client supports HTTP; it does not support FTP.

<!-- silent: the rewrite of a former rule example -->
The client supports HTTP.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
The control acknowledges the run; it does not confirm that it started.

<!-- silent: the rewrite of a former rule example -->
The control acknowledges the run.
