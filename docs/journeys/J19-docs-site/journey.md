---
id: J19
title: Learn slopvac from the documentation site
version: 1
status: draft
last_reviewed: 2026-12-22
actors: [new-user]
surfaces: [site, reference, lint, init, explain]
interfaces: [cli-rc-wheel, site-http]
trace: [docs/site.md, docs/site.toml, docs/guides/quick-start.md, README.md, CHANGELOG.md]
---

## Goal

A new user lands on `https://slopvac.dev/`, follows the quick start verbatim against the published wheel, reads the page of a rule that the lint reported, searches the site, fetches `llms.txt`, and follows an old link from before the move to slopvac.dev. Done means every command of the quick start gives the exit code that the page states, the rule page matches `slopvac explain`, the search finds that rule page first, every link in `llms.txt` answers 200, and each old address reaches the same page at slopvac.dev.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the candidate under test. The steps use `$VENV`, `$SLOPVAC`, `$JROOT` and `$DENY` from that recipe.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it for `sv_run LABEL OUT CMD...`.
- P3: The `site-http` profile of `docs/journeys/README.md` applies: the steps fetch the live site over HTTPS with `$VENV/bin/python` and the standard library, and `NODE` holds the absolute path of Node.js 18 or later for the search in S5. The site fetches need the network. The candidate itself runs only under `"$DENY"`.
- P4: The site is the one that `docs-deploy.yml` last published from `main`. A run records the date and the `Last-Modified` header of the home page, because the site can change between runs without a new candidate.
- P5: This block creates the work directory and the fetch helper. `fetch.py URL OUT` writes the body to `OUT` and prints the status, the final URL after HTTP redirects, and the media type:

```sh
case "$PWD" in "$JROOT"/*) ;; *) exit 1 ;; esac
J="$JROOT/work/j19"; rm -rf "$J"; mkdir -p "$J"; cd "$J"
cat > fetch.py <<'EOF'
import sys, urllib.error, urllib.request
req = urllib.request.Request(sys.argv[1], headers={"User-Agent": "slopvac-journey-j19"})
try:
    with urllib.request.urlopen(req, timeout=30) as r:
        body, status, final, ctype = r.read(), r.status, r.geturl(), r.headers.get_content_type()
except urllib.error.HTTPError as e:
    body, status, final, ctype = e.read(), e.code, e.geturl(), e.headers.get_content_type()
open(sys.argv[2], "wb").write(body)
print(status, final, ctype)
EOF
F() { "$VENV/bin/python" "$J/fetch.py" "$@"; }
```

- P6: Step state: shared. All steps of this journey run in one session, in the order of the step list, after the setup block of P5. A step reads what the setup block and earlier steps created, including the function `F`, so a step run alone in a new session can fail or give a wrong result. To re-check one step, run the journey again from S1.

## Steps

### S1 — Land on the home page {#S1}

- **Do:** fetch `https://slopvac.dev/` and read its title and links.

```sh
J="$JROOT/work/j19"; cd "$J"
F https://slopvac.dev/ home.html
"$VENV/bin/python" -c 'import re; s=open("home.html").read(); print(re.findall(r"<title>([^<]*)</title>", s)); print("v3/guides/quick-start/" in re.findall(r"href=\"([^\"]+)\"", s.split("<main",1)[1]))'
```

- **Expect:** `200 https://slopvac.dev/ text/html`, the title `['slopvac | slopvac']`, and `True`: the main content links to the quick start.
- **Trace:** `docs/site.md` (Hosting: `site_url` is `https://slopvac.dev/`).

### S2 — Find the install command {#S2}

- **Do:** fetch the quick start, take the README link it gives, and read the install command of that README.

```sh
J="$JROOT/work/j19"; cd "$J"
F https://slopvac.dev/v3/guides/quick-start/ qs.html
ref=$("$VENV/bin/python" -c 'import re; print(re.search(r"github.com/slopvac/slopvac/blob/([^\"]+)/README.md", open("qs.html").read()).group(1))')
echo "ref=$ref"
F "https://raw.githubusercontent.com/slopvac/slopvac/$ref/README.md" readme.md
grep -o "uv tool install '[^']*'" readme.md | head -1
echo "candidate=$SLOPVAC_RC"
```

- **Expect:** the quick start answers 200, the README link names a ref of `slopvac/slopvac`, and the README answers 200. The first install command is `uv tool install 'slopvac==V'` where `V` equals `SLOPVAC_RC`, the version under test. On a stable release the command has no pin, and the line `uv tool install slopvac` takes its place.
- **Expect (negative):** the README that the site links does not tell the user to install an older candidate than the one the site describes.
- **Trace:** `docs/guides/quick-start.md` ("The README covers installation"), `README.md` (Install).

### S3 — Follow the quick start verbatim {#S3}

- **Do:** read every code block of the quick start in page order. Write each `markdown` block to `note.md`, run each `sh` block as the page writes it, with `slopvac` from `PATH`, under `"$DENY"`, and compare each exit code with the `Exit code: N.` line that follows the command on the page.

```sh
J="$JROOT/work/j19"; rm -rf "$J/qs"; mkdir "$J/qs"; cd "$J/qs"
test "$(command -v slopvac)" = "$SLOPVAC" && echo "slopvac is the candidate"
"$VENV/bin/python" - "$J/qs.html" "$DENY" <<'PY'
import html, json, os, re, subprocess, sys
page = open(sys.argv[1]).read()
toks = re.findall(r'<pre data-language="(\w+)">.*?data-code="([^"]*)"|Exit code: (\d+)\.', page, re.S)
run, n = None, 0
for lang, code, want in toks:
    code = html.unescape(code)
    if lang == "markdown":
        open("note.md", "w").write(code + "\n"); print("write note.md")
    elif lang == "sh":
        n += 1
        p = subprocess.run([sys.argv[2], "sh", "-c", code], capture_output=True, text=True)
        open("../out%d.json" % n, "w").write(p.stdout)
        run = (code, p.returncode)
    elif want and run:
        print("%s -> exit %d, page %s" % (run[0], run[1], want)); run = None
print("files:", sorted(os.listdir(".")))
PY
"$VENV/bin/python" - "$J" <<'PY'
import json, sys
d = [json.load(open("%s/out%d.json" % (sys.argv[1], i))) for i in (3, 4, 5)]
doc = d[0]["documents"][0]
print(d[0]["summary"]["passed"], doc["gate"]["passed"], sorted({f["rule_id"] for f in doc["findings"]}))
print(d[1]["summary"]["passed"], [f["rule_id"] for f in d[1]["documents"][0]["findings"]])
print([n["code"] for n in d[2]["notices"]])
PY
```

- **Expect:** `slopvac is the candidate`. Five commands run, in this order, and each exit code equals the page's: `slopvac init --skip-agents` exit 0 twice, `slopvac lint note.md --format json` exit 1, then exit 0 after the second `write note.md`, and `slopvac lint missing.md --format json` exit 2. The files are `['note.md', 'slopvac.toml']`. The facts the page checks hold: `False False` with the rule ids `core:orwell.unsupported-evaluative`, `core:prose-craft.first-person-plural` and `core:prose-inflation.slop-lexicon`; then `True []`; then `['input-unreadable']`.
- **Expect (negative):** the second `init` keeps the first `slopvac.toml`, and no command writes a file other than `slopvac.toml` into the directory.
- **Trace:** `docs/guides/quick-start.md` (the `scenario/quick-start` embed), `docs/contract/cli.md` (exit codes).

### S4 — Read the page of a reported rule {#S4}

- **Do:** ask the candidate for the page of `core:prose-inflation.slop-lexicon`, which S3 reported, and fetch that page.

```sh
. "$JLIB"
J="$JROOT/work/j19"; cd "$J"
sv_run "explain" ex.txt "$DENY" "$SLOPVAC" explain core:prose-inflation.slop-lexicon --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("ex.txt")); print(d["url"]); print(d["name"], "|", d["severity"], "|", d["kind"])'
url=$("$VENV/bin/python" -c 'import json; print(json.load(open("ex.txt"))["url"])')
F "$url" rule.html
"$VENV/bin/python" -c 'import re; s=open("rule.html").read(); print(re.findall(r"<title>([^<]*)</title>", s)[0]); t=re.sub(r"<[^>]+>", " ", s.split("<main",1)[1]); print("prose-inflation.slop-lexicon" in t, re.search(r"Severity\s+error", t) is not None, re.search(r"Kind\s+pattern", t) is not None)'
```

- **Expect:** `explain exit=0` and the URL `https://slopvac.dev/v3/rules/prose-inflation/slop-lexicon/`, then `Replace a marketing adjective with a measurable claim | error | pattern`. The fetch gives `200` with the same URL as the final URL. The title is `Replace a marketing adjective with a measurable claim | slopvac`, and the last line is `True True True`: the page names the rule id, the severity and the kind that `explain` gives.
- **Trace:** `docs/site.md` (URL layout: `/v3/rules/<category>/<rule>/`; rule links in output use `site_url`).

### S5 — Search the site {#S5}

- **Do:** run the site search, the Pagefind index that the site serves, for `slop lexicon` with Node.js, and list the first five result URLs.

```sh
J="$JROOT/work/j19"; cd "$J"
F https://slopvac.dev/pagefind/pagefind.js pagefind.mjs
cat > search.mjs <<'EOF'
const pf = await import('./pagefind.mjs');
await pf.options({ basePath: 'https://slopvac.dev/pagefind/', baseUrl: '/' });
const r = await pf.search(process.argv[2]);
const top = await Promise.all(r.results.slice(0, 5).map((x) => x.data()));
console.log(r.results.length > 0, JSON.stringify(top.map((d) => d.url)));
EOF
"$NODE" search.mjs "slop lexicon"
```

- **Expect:** `200 https://slopvac.dev/pagefind/pagefind.js` with a JavaScript media type, then `true` and a list whose first URL is `/v3/rules/prose-inflation/slop-lexicon/`.
- **Trace:** `docs/site.md` (the site generator is Starlight, which builds the Pagefind index).

### S6 — Fetch `llms.txt` and its links {#S6}

- **Do:** fetch `https://slopvac.dev/llms.txt`, read its first line, and fetch every link it lists.

```sh
J="$JROOT/work/j19"; cd "$J"
F https://slopvac.dev/llms.txt llms.txt
head -1 llms.txt
"$VENV/bin/python" - <<'PY'
import re, urllib.request
links = re.findall(r"\]\((https://[^)]+)\)", open("llms.txt").read())
bad = []
for u in links:
    try:
        with urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "slopvac-journey-j19"}), timeout=30) as r:
            ok = r.status == 200
    except Exception:
        ok = False
    if not ok or not u.startswith("https://slopvac.dev/v3/"):
        bad.append(u)
print(len(links), "links", bad)
PY
```

- **Expect:** `200 https://slopvac.dev/llms.txt text/plain`, the first line `# slopvac`, and a count of at least 15 links with an empty list of bad links: every link is under `https://slopvac.dev/v3/` and answers 200.
- **Trace:** `docs/site.md` (the `llms` files; `probe_site.py` fetches `llms.txt` after each deploy).

### S7 — Follow an old link through the redirect {#S7}

- **Do:** fetch the rule page at the old address `https://slopvac.github.io/slopvac/`, fetch its copy under `/slopvac/` on the new host, and compare the `llms.txt` copy under `/slopvac/` with the one of S6.

```sh
J="$JROOT/work/j19"; cd "$J"
P=v3/rules/prose-inflation/slop-lexicon/
F "https://slopvac.github.io/slopvac/$P" old.html
F "https://slopvac.dev/slopvac/$P" legacy.html
"$VENV/bin/python" -c 'import re; s=open("legacy.html").read(); print(re.findall(r"url=([^\"]+)\"", s), re.findall(r"rel=\"canonical\" href=\"([^\"]+)\"", s))'
F https://slopvac.dev/slopvac/llms.txt llms-legacy.txt
cmp -s llms.txt llms-legacy.txt && echo "llms.txt copy identical"
```

- **Expect:** the old address gives `200 https://slopvac.dev/v3/rules/prose-inflation/slop-lexicon/`: GitHub Pages sends it, with HTTP redirects, to the same path on slopvac.dev without the `/slopvac/` prefix. The `/slopvac/` copy gives `200`, and its meta refresh and canonical link both name `https://slopvac.dev/v3/rules/prose-inflation/slop-lexicon/`. The last line is `llms.txt copy identical`.
- **Expect (negative):** neither old address ends on a 404 or on another page.
- **Trace:** `docs/site.md` (Hosting: `legacy_url`, the `/slopvac/` copies and redirect pages).

## Success criteria

- SC1: S3 runs exactly the 5 commands of the quick start, and 5 of 5 exit codes equal the page's.
- SC2: The rule URL from `explain` (S4) answers 200 at `https://slopvac.dev/` with no redirect, and the page agrees with `explain` on 3 of 3 fields: id, severity and kind.
- SC3: The first search result for `slop lexicon` is the rule page of S4 (S5).
- SC4: 0 links of `llms.txt` fail or leave `https://slopvac.dev/v3/` (S6).
- SC5: Both old addresses of S7 reach the S4 page, and the `/slopvac/llms.txt` copy is byte-identical.
- SC6: The install command of S2 names the version under test.

## Known gaps

- G1: The search box and the redirect script run in a browser. S5 calls the Pagefind API from Node.js, and S7 reads the meta refresh, so the page script that keeps the fragment of an old deep link (`#anchor`) is not run. Unconfirmed.
- G2: Only one rule page and one guide are read. The other pages, the schemas under `/schemas/v3/` and `/api/` are left to `probe_site.py` and the lychee check of the site build (`docs/site.md`). Unconfirmed.
- G3: The site and the candidate are published separately. A run on one candidate can meet a site built from a later `main`, so a mismatch between them needs the date of P4 before it is triaged. Unconfirmed.
- G4: The README install line covers `uv tool install` only. J16 covers `uvx`, `pip` and the installers. Out of scope.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
