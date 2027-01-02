---
id: J19
title: Learn slopvac from the documentation site
version: 7
status: draft
last_reviewed: 2026-12-25
actors: [new-user]
surfaces: [site, reference, lint, init, explain]
interfaces: [cli-rc-wheel, site-http]
trace: [docs/site.md, docs/site.toml, docs/landing.md, scripts/docs/landing.py, examples/validation-plugins/index.toml, docs/guides/quick-start.md, tests/docs/scenarios/quick-start.toml, scripts/docs/scenarios.py, scripts/docs/probe_site.py, README.md, CHANGELOG.md]
---

## Goal

A new user lands on the landing page of `https://slopvac.dev/`, sees a finding and the house-style summary, and finds the install command on the Install page. The user follows the quick start against the installed release and reads the page of a rule that the lint reported. Then the user searches the site, fetches `llms.txt`, and follows an old link from before the move to slopvac.dev. Done means these hold:

- The landing page has its six sections, and its rule counts agree with the catalog of the release that the site describes.
- The install command of the Install page agrees with the release that the site links. The landing page keeps the fixed, unpinned line `uv tool install slopvac` (`docs/site.md:32`).
- A plugin author finds the plugin guides, the validation plugins and the SDK reference.
- Every published quick-start command equals the checked-in argv that the page is generated from, and the candidate gives each exit code and fact of that argv.
- The rule page matches `slopvac explain`.
- The deploy probe passes, and each site section of `docs/site.md` answers 200 at its own address.
- In a browser, the search finds the rule page first, and each old deep link reaches the new page with its fragment.

No step executes content fetched from the site on the operator's host.

## Preconditions

- P1: The `cli-rc-wheel` environment of `docs/journeys/README.md` is set up for the release under test. The steps use `$REPO`, `$VENV`, `$SLOPVAC`, `$JROOT` and `$DENY` from that recipe. `$REPO` is the checkout under test. The steps read its checked-in quick-start scenario (`tests/docs/scenarios/quick-start.toml`), its scenario runner (`scripts/docs/scenarios.py`), its deploy probe (`scripts/docs/probe_site.py`) and `docs/site.toml`. It also reads `docs/landing.md` and `examples/validation-plugins/index.toml`. They write nothing there.
- P2: `JLIB` holds the absolute path of `docs/journeys/lib/sv.sh` in the checkout under test. The steps source it for `sv_run LABEL OUT CMD...`.
- P3: The `site-http` profile of `docs/journeys/README.md` applies. The steps fetch the live site over HTTPS with `$VENV/bin/python` and the standard library, and they only parse what they fetch. The candidate runs only under `"$DENY"`, with the argv of the checked-in scenario. S7 runs the page scripts of the site in the isolated browser of that profile, named by `CONTAINER` and the image `slopvac-journey-browser:1`. A run without that browser records S7 with the reason kind `environment`.
- P4: The site is the one that `docs-deploy.yml` last published from `main`. A run records the date and the `Last-Modified` header of the home page, because the site can change between runs without a new release.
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

### S1 -- Land on the home page {#S1}

- **Do:** fetch `https://slopvac.dev/`. Read its top-level heading and the ids of its second-level headings. Check that each fragment link of the main content names an element of the page, and that the main content loads no image and no external resource.

```sh
J="$JROOT/work/j19"; cd "$J"
F https://slopvac.dev/ home.html
"$VENV/bin/python" - "$REPO/docs/landing.md" <<'EOF'
import html, re, sys
page = open("home.html").read()
main = page.split("<main", 1)[1]
headline = open(sys.argv[1]).read().splitlines()[0].removeprefix("# ").split(" <!--")[0].replace("*", "")
h1 = [html.unescape(re.sub(r"<[^>]+>", "", h)).strip() for h in re.findall(r"<h1[^>]*>(.*?)</h1>", page, re.S)]
print(headline in h1)
print(re.findall(r'<h2 id="([^"]+)"', main))
ids = set(re.findall(r'\sid="([^"]+)"', page))
print(sorted(f for f in re.findall(r'href="#([^"]+)"', main) if f not in ids))
print("guides/quick-start/" in " ".join(re.findall(r'href="([^"]+)"', main)))
print(len(re.findall(r"<img\b", main)), len(re.findall(r'\ssrc="https?://(?!slopvac\.dev/)', page)))
EOF
```

- **Expect:** `200 https://slopvac.dev/ text/html`. Then `True`: the page heading is the headline of `docs/landing.md`. Then `['inputs-h', 'agents-h', 'runs-h', 'tune-h', 'plugins-h', 'next-h']`, then `[]`: every fragment link, such as the hero link `#agents`, reaches an element of the page. Then `True` and `0 0`: the page links the quick start and loads no image and no resource from another host.
- **Trace:** `docs/site.md` (Hosting: `site_url` is `https://slopvac.dev/`; Landing page), `docs/landing.md`.

### S2 -- Find the install command {#S2}

- **Do:** fetch the quick start and check that it links the Install page. Fetch the Install page and read the install command of the `uv (default)` row of its channel table, pinned or not.

```sh
J="$JROOT/work/j19"; cd "$J"
F https://slopvac.dev/v3/guides/quick-start/ qs.html
"$VENV/bin/python" -c 'import re; print("/v3/guides/install/" in re.findall(r"href=\"([^\"]+)\"", open("qs.html").read()))'
F https://slopvac.dev/v3/guides/install/ install.html
"$VENV/bin/python" - <<'PY'
import html, re
cell = re.search(r"<td>uv \(default\)</td>\s*<td><code[^>]*>([^<]*)</code>", open("install.html").read())
m = re.search(r"uv tool install (?:'slopvac==([^']+)'|slopvac)$", html.unescape(cell.group(1))) if cell else None
if not m:
    raise SystemExit("no install command")
print(repr(m.group(0)), "pin", m.group(1))
PY
echo "under test: $SLOPVAC_VERSION"
```

- **Expect:** the quick start answers 200 and prints `True`: it links the Install page. The Install page answers 200, and the command of that row is `'uv tool install slopvac'`, with `pin None`. The page describes the released 3.0.0, as the README does, and copies the README install section without a PyPI lookup (`scripts/docs/install_page.py`). The last line records the version that the run installed. Before 3.0.0 is on PyPI, the unpinned command installs the newest stable release, so S2 does not compare that version with the page (G3).
- **Expect (negative):** the row holds no `slopvac==` pin. The page lists the uv, pip and Homebrew channels of the 3.0.0 release, as the README does, and marks none of them as a candidate.
- **Trace:** `docs/guides/quick-start.md` ("Before you start" links the Install page), `docs/guides/install.md`, `scripts/docs/build_site.py` (`release_ref`).

### S3 -- Follow the quick start {#S3}

- **Do:** load the checked-in quick-start scenario of the checkout. Check that each command, input file and exit code that the page publishes equals the one that `scripts/docs/scenarios.py` renders from it. Then run the candidate with the argv of each step, under `"$DENY"`, and check its facts with the scenario's own `check_step`. Before the second `init`, append a sentinel line to `slopvac.toml` and compare its bytes after it. Nothing from the page runs.

```sh
J="$JROOT/work/j19"; rm -rf "$J/qs"; mkdir -p "$J/qs/.git"; cd "$J/qs"
"$VENV/bin/python" - "$REPO" "$J/qs.html" "$DENY" "$SLOPVAC" <<'PY'
import html, json, re, subprocess, sys
from pathlib import Path
repo, page, deny, binary = sys.argv[1:5]
sys.path.insert(0, f"{repo}/scripts/docs")
import scenarios as sc
s = sc.load_scenario(Path(repo, "tests/docs/scenarios/quick-start.toml"))
text = open(page).read()
blocks = [(lang, html.unescape(code).replace("\x7f", "\n").rstrip("\n"))
          for lang, code in re.findall(r'<pre data-language="(\w+)"[^>]*>.*?data-code="([^"]*)"', text, re.S)]
published = ([c for lang, c in blocks if lang == "sh"], [c for lang, c in blocks if lang in ("markdown", "toml")],
             [int(n) for n in re.findall(r"Exit code: (\d+)\.", text)])
checked_in = ([sc._argv(step) for step in s.steps],
              [t.rstrip("\n") for t in [*s.files.values(), *(t for step in s.steps for t in step.write.values())]],
              [step.exit for step in s.steps])
print("page equals the checked-in scenario:", published == checked_in)
if published != checked_in:
    sys.exit(1)
work = Path.cwd()
sc._put(work, s.files)
for n, step in enumerate(s.steps):
    sc._put(work, step.write)
    if n == 1:
        with open("slopvac.toml", "a") as f:
            f.write("# j19 sentinel\n")
        kept = Path("slopvac.toml").read_bytes()
    done = subprocess.run([deny, binary, *step.argv], capture_output=True, text=True, timeout=60)
    parsed = json.loads(done.stdout) if step.parse == "json" else None
    result = sc.StepResult(done.returncode, done.stdout, parsed, sc._inventory(work))
    print(sc._argv(step), "-> exit", done.returncode, sc.check_step(step, result))
    if n == 1:
        print("second init kept the bytes:", Path("slopvac.toml").read_bytes() == kept)
PY
```

- **Expect:** `page equals the checked-in scenario: True`. Then one line for each step, each with an empty list of problems: `slopvac init --skip-agents -> exit 0 []` twice, with `second init kept the bytes: True` after the second, then `slopvac lint note.md --format json -> exit 1 []`, `slopvac explain core:prose-inflation.slop-lexicon --format json -> exit 0 []`, `slopvac lint note.md --fix --format json -> exit 1 []`, `slopvac lint note.md --format json -> exit 0 []` and `slopvac lint missing.md --format json -> exit 2 []`. `check_step` compares the exit code, the report fields, the rule ids, the notice codes and the file inventory with the scenario.
- **Expect (negative):** a command, input or exit code that the page publishes and the scenario does not hold stops the step before any run, and the step fails. The second `init` rewrites no byte of the first `slopvac.toml`.
- **Trace:** `docs/guides/quick-start.md` (the `scenario/quick-start` embed), `scripts/docs/scenarios.py` ("Markdown is never executed"), `crates/slopvac/src/init/mod.rs` (`publish` keeps an existing file without `--force`), `docs/contract/cli.md` (exit codes).

### S4 -- Read the page of a reported rule {#S4}

- **Do:** ask the candidate for the page of `core:prose-inflation.slop-lexicon`, which S3 reported, and fetch that page.

```sh
. "$JLIB"
J="$JROOT/work/j19"; cd "$J"
sv_run "explain" ex.txt "$DENY" "$SLOPVAC" explain core:prose-inflation.slop-lexicon --format json
"$VENV/bin/python" -c 'import json; d=json.load(open("ex.txt")); print(d["url"]); print(d["name"], "|", d["severity"], "|", d["kind"])'
url=$("$VENV/bin/python" -c 'import json; print(json.load(open("ex.txt"))["url"])')
F "$url" rule.html
"$VENV/bin/python" - "$url" <<'PY'
import re, sys
s = open("rule.html").read()
print(re.findall(r"<title>([^<]*)</title>", s)[0])
print(re.findall(r'rel="canonical" href="([^"]+)"', s) == [sys.argv[1]])
t = re.sub(r"<[^>]+>", " ", s.split("<main", 1)[1])
print("prose-inflation.slop-lexicon" in t, re.search(r"Severity\s+error", t) is not None, re.search(r"Kind\s+pattern", t) is not None)
PY
```

- **Expect:** `explain exit=0` and the URL `https://slopvac.dev/v3/rules/prose-inflation/slop-lexicon/`, then `Replace a marketing adjective with a measurable claim | error | pattern`. The fetch gives `200` with the same URL as the final URL. The title is `Replace a marketing adjective with a measurable claim | slopvac`, the canonical check prints `True`, and the last line is `True True True`: the page names the rule id, the severity and the kind that `explain` gives.
- **Trace:** `docs/site.md` (URL layout: `/v3/rules/<category>/<rule>/`; rule links in output use `site_url`).

### S5 -- Run the deploy probe {#S5}

- **Do:** run the deploy probe of the checkout once against the live site.

```sh
. "$JLIB"
J="$JROOT/work/j19"; cd "$J"
sv_run "probe" probe.txt "$VENV/bin/python" "$REPO/scripts/docs/probe_site.py" --config "$REPO/docs/site.toml" --attempts 1; cat probe.txt
ls "$REPO"/schemas/v3/*.schema.json | wc -l
```

- **Expect:** `probe exit=0` and `docs probe: M checks passed`, where `M` is 4 plus twice the schema count on the last line. The probe covers the home page, a rule page and `llms.txt`. For every schema it checks the `$id` from `schema_base`, and at the old address it checks that the bytes of each schema equal the new copy. It also checks that an old rule page reaches the same page at the new address, by its meta refresh or, without one, by HTTP redirects.
- **Trace:** `docs/site.md` (Hosting: the probe after each deploy), `scripts/docs/probe_site.py`.

### S6 -- Fetch `llms.txt`, its links and each site section {#S6}

- **Do:** fetch each section of the URL layout of `docs/site.md` and `llms-full.txt`, then every link of `llms.txt`, and the `llms.txt` copy under `/slopvac/`.

```sh
J="$JROOT/work/j19"; cd "$J"
"$VENV/bin/python" - <<'PY'
import re, urllib.error, urllib.request
S = "https://slopvac.dev/"
def get(u):
    try:
        with urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "slopvac-journey-j19"}), timeout=30) as r:
            return r.status, r.geturl(), r.headers.get_content_type(), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.geturl(), "", b""
    except OSError as e:
        return 0, u, str(e), b""
html, js, text = "text/html", "application/json", "text/plain"
table = {"v3/rules/": html, "v3/rules/prose-inflation/": html, "v3/guides/": html, "v3/styles/": html,
         "v3/genres/": html, "v3/plugins/protocol/": html, "v3/plugins/bundled/": html, "api/slopvac/": html,
         "schemas/v3/lint-report.schema.json": js, "llms.txt": text, "llms-full.txt": text}
got = {p: get(S + p) for p in table}
print(len(table), "sections", [(p, g[:3]) for p, g in got.items() if g[:3] != (200, S + p, table[p])])
llms = got["llms.txt"][3]
print(llms.decode().splitlines()[0])
links = re.findall(r"\]\((https://[^)]+)\)", llms.decode())
bad = [(u, st, fin) for u in links for st, fin, _, _ in [get(u)]
       if st != 200 or not u.startswith(S + "v3/") or not fin.startswith(S + "v3/")]
print(len(links), "links", bad)
legacy = get(S + "slopvac/llms.txt")
print("legacy llms.txt identical:", legacy[0] == 200 and legacy[3] == llms)
PY
```

- **Expect:** `11 sections []`: each section answers 200 at its own address with the media type of the table. Then the first line `# slopvac` and a count of at least 15 links with an empty list: every link is under `https://slopvac.dev/v3/`, answers 200, and ends under `https://slopvac.dev/v3/` after redirects. The last line is `legacy llms.txt identical: True`.
- **Expect (negative):** no link of `llms.txt` leaves `/v3/`, before or after a redirect.
- **Trace:** `docs/site.md` (URL layout; the `llms` files; the `/slopvac/` copies).

### S7 -- Search and follow old deep links in a browser {#S7}

- **Do:** in the isolated browser of the `site-http` profile, open the quick start, search for `slop lexicon` in the search dialog, and read the result links. Then open the quick start with the fragment `#exit-codes` at its `/slopvac/` address and at its old address, and read where each one ends.

```sh
J="$JROOT/work/j19"; cd "$J"
cat > browser.py <<'EOF'
import os, re, sys
from playwright.sync_api import sync_playwright
secret = [k for k in os.environ if re.search(r"TOKEN|SECRET|KEY|PASS|AUTH|CRED|AWS|GH_|GITHUB|SSH", k)]
mounts = [line.split()[4] for line in open("/proc/self/mountinfo")]
host = [m for m in mounts if not re.match(r"^/$|^/(proc|sys|dev|tmp)(/|$)|^/etc/(hostname|hosts|resolv\.conf)$", m)]
print("isolation", "ok" if not secret and not host else "FAILED", secret, host)
if secret or host:
    sys.exit(125)
SITE, GUIDE = "https://slopvac.dev/", "v3/guides/quick-start/"
with sync_playwright() as pw:
    browser = pw.chromium.launch()
    page = browser.new_page()
    page.goto(SITE + GUIDE)
    page.click("site-search button[data-open-modal]")
    page.fill("#starlight__search input", "slop lexicon")
    RULE = "https://slopvac.dev/v3/rules/prose-inflation/slop-lexicon/"
    page.wait_for_selector(f'#starlight__search .pagefind-ui__result-link[href$="/v3/rules/prose-inflation/slop-lexicon/"]', timeout=30000)
    links = page.eval_on_selector_all("#starlight__search .pagefind-ui__result-link", "els => els.map(e => e.href)")
    print("search", RULE in links)
    for start in (SITE + "slopvac/" + GUIDE, "https://slopvac.github.io/slopvac/" + GUIDE):
        page.goto(start + "#exit-codes")
        page.wait_for_url(SITE + GUIDE + "#exit-codes", timeout=30000)
        print("fragment", start, "->", page.url)
    browser.close()
EOF
CONTAINER=$(command -v podman || command -v docker || true)
"${CONTAINER:?S7 needs an isolated browser}" run --rm -i --pull never --network bridge --read-only \
  --tmpfs /tmp --shm-size 1g --cap-drop ALL --security-opt no-new-privileges --user pwuser -e HOME=/tmp \
  slopvac-journey-browser:1 python3 - < browser.py
echo "browser exit=$?"
```

- **Expect:** `isolation ok [] []`: the container sees no credential-like variable and no host directory. Then `search True`: the rule page of S4 is among the results. The step waits for that result, because the results load in order of rank and its rank is not part of the step. Then two lines, each ending `-> https://slopvac.dev/v3/guides/quick-start/#exit-codes`. The `/slopvac/` copy gets there by its redirect page. The old address first follows the HTTP redirect of GitHub Pages to the `/slopvac/` copy on slopvac.dev, then that page. The last line is `browser exit=0`.
- **Expect (negative):** neither old address ends on a 404, on another page or without its fragment. After an `isolation FAILED` line, or exit 125, the script stops before it opens a page, and the run records the reason kind `environment`.
- **Trace:** `docs/site.md` (Hosting: the inline script of the redirect page keeps the fragment; the site generator is Starlight, which builds the Pagefind search).

### S8 -- Match the site to the release and its catalog {#S8}

- **Do:** check that the install command of the Install page pins no version. Read the rule and category counts of the landing page. The page describes the released 3.0.0, so compare the counts with `slopvac rules --format json` of the version under test only when that version is a final `3.0.N`. The run requests no version from PyPI.

```sh
J="$JROOT/work/j19"; cd "$J"
"$DENY" "$SLOPVAC" rules --format json > rules.json; echo "rules exit=$?"
"$VENV/bin/python" - "$SLOPVAC_VERSION" <<'EOF' > landing.txt
import html, json, re, sys
rc = sys.argv[1]
cell = re.search(r"<td>uv \(default\)</td>\s*<td><code[^>]*>([^<]*)</code>", open("install.html").read())
pins = re.findall(r"slopvac==([0-9][0-9a-z.]*)", html.unescape(cell.group(1)))
print("pins", pins)
tune = open("home.html").read().split('id="tune"', 1)[1].split("</section>", 1)[0]
counts = re.findall(r"(\d+) rules in (\d+) categories", html.unescape(re.sub(r"<[^>]+>", "", tune)))
listing = json.load(open("rules.json"))
catalog = [(len(listing["rules"]), len(listing["categories"]))]
print("landing", counts, catalog)
if re.fullmatch(r"3\.0\.[0-9]+", rc):
    mode = "same release"
else:
    mode = "final row, candidate under test"
print("mode", mode)
if mode == "same release":
    print("counts agree", counts == [(str(r), str(c)) for r, c in catalog])
EOF
cat landing.txt
```

- **Expect:** `rules exit=0`. The `pins` line is `pins []`: the command is `uv tool install slopvac`, also while 3.0 is a candidate. The `landing` line holds the pair of the landing page, `[('<r>', '<c>')]`, and the pair of the catalog, `[(<r>, <c>)]`. For the final release (`$SLOPVAC_VERSION` is `3.0.N`), `mode` is `same release` and `counts agree True` follows. With a candidate under test, `mode` is `final row, candidate under test`: the site already describes the final release, so the run records the date of P4 and compares no counts (G3).
- **Expect (negative):** a version in the `pins` line or `counts agree False` fails the step. The install row names no archive, installer, Homebrew formula or `cargo install` as a way to install the release under test.
- **Trace:** `docs/site.md` (Landing page: the install command is the fixed line `uv tool install slopvac`), `scripts/docs/landing.py` (the `{{rules}}` and `{{categories}}` placeholders), `docs/guides/install.md`.

### S9 -- Find the plugin guides and the SDK reference {#S9}

- **Do:** fetch the plugin guides, the validation plugin page, the API reference of the Python SDK and the TypeScript SDK section, for the two SDKs that are published, and read the links of the validation plugin page.

```sh
J="$JROOT/work/j19"; cd "$J"
for u in v3/guides/writing-plugins/ v3/guides/publishing-plugins/ v3/guides/validation-plugins/ api/python/slopvac_plugin.html v3/sdk/typescript/; do
  F "https://slopvac.dev/$u" page.html | cut -d' ' -f1,3
done
F https://slopvac.dev/v3/guides/validation-plugins/ vp.html > /dev/null
"$VENV/bin/python" - "$REPO/examples/validation-plugins/index.toml" <<'EOF'
import sys, tomllib
from html.parser import HTMLParser


class Page(HTMLParser):
    def __init__(self):
        super().__init__()
        self.ids, self.paragraphs, self.column, self.tag = [], [], 0, None

    def handle_starttag(self, tag, attrs):
        if tag == "tr":
            self.column = 0
        elif tag == "td":
            self.column += 1
            if self.column == 1:
                self.ids.append("")
                self.tag = "td"
        elif tag == "p":
            self.paragraphs.append("")
            self.tag = "p"

    def handle_endtag(self, tag):
        if tag == self.tag:
            self.tag = None

    def handle_data(self, data):
        if self.tag == "td":
            self.ids[-1] += data
        elif self.tag == "p":
            self.paragraphs[-1] += data


ids = [p["id"] for p in tomllib.load(open(sys.argv[1], "rb"))["plugin"] if p["language"] in ("python", "typescript", "data")]
page = Page()
page.feed(open("vp.html").read())
notice = "The SDK for Rust is not published yet."
print(len(ids), sorted(page.ids) == sorted(ids), notice in [" ".join(p.split()) for p in page.paragraphs])
EOF
```

- **Expect:** five lines `200 text/html`: the guides for writing and publishing a plugin, the validation plugin page, the Python SDK reference and the TypeScript SDK section. Then `<n> True True`: the table rows of the validation plugin page are exactly the Python, TypeScript and data-only packs of `examples/validation-plugins/index.toml`, with no Rust pack, and a paragraph says that the Rust SDK is not published yet.
- **Trace:** `docs/site.md` (site sections), `packages/slopvac-plugin/README.md` (API reference address), `examples/validation-plugins/README.md`.

### S10 -- Open the site for the first time in a browser {#S10}

- **Do:** in the isolated browser of the `site-http` profile, with an OS preference for dark colors, open the quick start, a page with the theme switcher, with an empty store. The landing page has none. Read the theme of the page and of the switcher, and read the stored choice. Then choose `dark` in the switcher, reload, and read the theme again.

```sh
J="$JROOT/work/j19"; cd "$J"
cat > theme.py <<'EOF'
import sys
from playwright.sync_api import sync_playwright
SITE = "https://slopvac.dev/v3/guides/quick-start/"
JS = "() => [document.documentElement.dataset.theme, document.querySelector('starlight-theme-select select').value, localStorage.getItem('starlight-theme')]"
with sync_playwright() as pw:
    browser = pw.chromium.launch()
    page = browser.new_context(color_scheme="dark").new_page()
    page.goto(SITE)
    page.wait_for_selector("starlight-theme-select select", state="attached")
    print("first", page.evaluate(JS))
    page.locator("starlight-theme-select select").and_(page.locator(":visible")).select_option("dark")
    page.reload()
    page.wait_for_selector("starlight-theme-select select", state="attached")
    print("reload", page.evaluate(JS))
    browser.close()
EOF
CONTAINER=$(command -v podman || command -v docker || true)
"${CONTAINER:?S10 needs an isolated browser}" run --rm -i --pull never --network bridge --read-only \
  --tmpfs /tmp --shm-size 1g --cap-drop ALL --security-opt no-new-privileges --user pwuser -e HOME=/tmp \
  slopvac-journey-browser:1 python3 - < theme.py
echo "browser exit=$?"
```

- **Expect:** `first ['light', 'light', 'light']`: a first visit is light although the OS prefers dark, the switcher shows `light`, and the choice is stored. Then `reload ['dark', 'dark', 'dark']`: an explicit choice survives a reload.
- **Expect (negative):** a first visit does not follow the OS preference into dark, and the reload does not fall back to light.
- **Trace:** `site/src/components/ThemeProvider.astro`, `tests/docs/test_theme_default.py` (the same scenarios against a built page), PR #1696, PR #1688.
- **Needs:** the `slopvac-journey-browser:1` image and a site that serves the theme code of PR #1696. Without the image, the line `needs: browser image` prints and the run records the reason kind `environment`.

### S11 -- Read the input and output formats page {#S11}

- **Do:** fetch the formats guide, read its table of contents and the number of report formats it names, and compare that number with the formats of `lint --help`.

```sh
J="$JROOT/work/j19"; cd "$J"
F https://slopvac.dev/v3/guides/formats/ formats.html | cut -d' ' -f1,3
"$VENV/bin/python" - <<'EOF'
import re
text = open("formats.html").read()
ids = [h for h in re.findall(r'<h2[^>]*id="([^"]+)"', text) if h != "starlight__on-this-page"]
print("12 formats" in re.sub(r"<[^>]+>", "", text), ids[:6])
EOF
"$SLOPVAC" lint --help | grep -o 'possible values: text[^]]*' | tr ',' '\n' | wc -l | tr -d ' '
```

- **Expect:** `200 text/html`, then `True` and a list of the second-level heading ids of the page body that starts with `input-formats`. The step leaves out `starlight__on-this-page`, the heading of the table of contents that Starlight adds. The last line is `12`: the 12 report formats that the page names are the possible values of `--format`.
- **Expect (negative):** the page names no input suffix that `slopvac lint` refuses.
- **Trace:** `docs/guides/formats.md`, `docs/site.md` (the guides are ordered by their `order` key), PR #1702, PR #1692.
- **Needs:** the page published on `https://slopvac.dev/`. The site answered 404 for `/v3/guides/formats/` on 2026-12-24, before the deploy from `main` that follows PR #1702. The step stays unverified until that deploy, with the reason kind `candidate`.

## Success criteria

- SC1: The install command of S2 is the unpinned command of the released 3.0.0, as in the README.
- SC2: In S3, 5 of 5 published commands, 2 of 2 input files and 5 of 5 exit codes equal the checked-in scenario. 5 of 5 candidate runs give no `check_step` problem, and the second `init` keeps the sentinel bytes.
- SC3: The rule URL from `explain` (S4) answers 200 at `https://slopvac.dev/` with no redirect, and it is the page's canonical URL. The page agrees with `explain` on 3 of 3 fields: id, severity and kind.
- SC4: The deploy probe passes all of its checks (S5).
- SC5: 11 of 11 sections answer 200 at their own address with their media type, 0 links of `llms.txt` fail or leave `https://slopvac.dev/v3/`, and the `/slopvac/llms.txt` copy is byte-identical (S6).
- SC7: The landing page shows 6 of 6 sections with 0 broken fragment links and 0 external resources (S1), and the Install page pins no version, as for the released 3.0.0 (S2, S8). When the site and the binary describe the same release, the landing page states the catalog's rule and category counts (S8).
- SC8: 5 of 5 plugin and SDK pages answer 200, and both checks of S9 on the validation plugin page print `True` (S9). Its table rows are exactly the Python, TypeScript and data-only packs of the index. A paragraph says that the Rust SDK is not published yet.
- SC9: In S10 a first visit is light with the choice stored, and a chosen `dark` survives a reload: 2 of 2 reads. In S11 the formats page answers 200 and names the 12 formats of `--format`.
- SC6: In the isolated browser the first search result for `slop lexicon` is the rule page of S4, and both old deep links end on the new page with the fragment `#exit-codes` (S7).

## Known gaps

- G1: Only one rule page, one category index and one guide are read. The other pages are left to `probe_site.py` and the lychee check of the site build (`docs/site.md`). Unconfirmed.
- G2: `/api/` itself has no index page, so S6 fetches `/api/slopvac/`. `docs/site.md` lists `/api/` as the Rustdoc path. Unconfirmed.
- G3: The site and the release are published separately. A run can meet a site built from a later `main`, so a difference between the release that the site describes and the version under test needs the date of P4 before it is triaged. Unconfirmed.
- G4: The README install line covers `uv tool install` only. J16 covers `uvx`, `pip` and the other install channels. Out of scope.
- G5: The quick start uses `init --skip-agents` and `lint --format json` only. J06 covers `init --force`, `--path`, `--harness` and `--no-skills`. J04 covers `explain --config` and its text, Markdown, `--json` and `--md` forms. J17 covers `reference` to standard output, `--write` and `--check`. J02 and J03 cover the other `lint` options and formats, and J01 covers `--offline`, `--color` and `--no-color`. Out of scope.
- G6: S10 and S11 have no run in this checkout: S10 needs the browser image of the `site-http` profile, and the formats page of S11 is not on the deployed site yet (404 on 2026-12-24). The theme code is covered by `tests/docs/test_theme_default.py`. Unconfirmed.

## Delta log

<!-- Window since last_reviewed. Format:
- **Δ<version>** <date> · <step ids> · behavior-change
  <what changed, user-visibly>
  Evidence: <PR/spec/commit refs> · by: <author>
-->
- **Δ7** 2027-01-02 · S9 · behavior-change
  The TypeScript SDK ships on npm with 3.0.0, so the site has its SDK section and the validation plugin page lists the TypeScript packs. Only the Rust SDK is named as not published.
  Evidence: `docs/site.toml`, bead `slopvac-8l4.13.195` · by: journey-scribe (intent-gated)
- **Δ6** 2026-12-29 · S2, S8, S11 · behavior-change
  The README and the Install page describe the released 3.0.0, so the `uv (default)` row is `uv tool install slopvac` with no pin, also while 3.0 is a candidate. S8 requires that row to pin no version and requests no version from PyPI. S11 leaves out the `starlight__on-this-page` heading of the table of contents when it reads the heading ids.
  Evidence: PR #1835 (`b2ea3ae9f`), journeys pre-pass rc.15 · by: journeys pre-pass fixes (intent-gated)
- **Δ4** 2026-12-25 · S1, S2, S3, S8 · behavior-change
  The landing page now has the sections inputs, agents, runs, tune, plugins and next, and states the rule and category counts in the tune section. The quick start links the Install page, not the README. The quick-start scenario holds seven steps and a `slopvac.toml` block. The steps follow these pages, checked against the live site built from `8fb4516e2`.
  Evidence: `docs/landing.md`, `docs/guides/install.md`, `tests/docs/scenarios/quick-start.toml` · by: journey-scribe (intent-gated)
- **Δ3** 2026-12-24 · +S10, +S11 · behavior-change
  The site opens in the light theme on a first visit, and the guides have a page for input and output formats, in a reader-ordered navigation.
  Evidence: PR #1688, PR #1692, PR #1696, PR #1702 · by: journey-scribe (intent-gated)
- **Δ2** 2026-12-23 · S1, +S8, +S9 · behavior-change
  The site root is the 3.0 landing page, generated from `docs/landing.md`, the catalog and the workspace version. The site lists the validation plugins and the Python SDK reference.
  Evidence: PR #1635, PR #1646, PR #1641, `docs/site.md` · by: journey-scribe (intent-gated)
