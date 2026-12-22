"""The installer patch (scripts/release/patch_installer.py) against a rendered installer.

The fixture is the installer that cargo-dist 0.34.0 renders for this repository. It embeds no
checksums because the render had no local archives, so the tests add them the way dist does:
a `_checksum_style` and `_checksum_value` pair in every archive arm. The patched installer
runs against local archives, through `--download-url` to a `file://` directory or to a local
HTTP(S) server that records each request; no test reaches the network.

The tests assert behaviour only: the exit status, the files installed, the requests made and
their headers. They never pin the installer's wording.
"""

from __future__ import annotations

import functools
import gzip
import hashlib
import http.server
import importlib.util
import io
import json
import os
import re
import shutil
import ssl
import stat
import subprocess
import sys
import tarfile
import threading
import tomllib
from collections.abc import Iterator, Sequence
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests" / "fixtures" / "slopvac-installer.generated.sh"
SCRIPT = ROOT / "scripts" / "release" / "patch_installer.py"


def _load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


patcher = _load("patch_installer", SCRIPT)
smoke = _load("release_smoke", ROOT / "scripts" / "release_smoke.py")

ARCHIVES = (
    "slopvac-aarch64-apple-darwin.tar.gz",
    "slopvac-aarch64-unknown-linux-gnu.tar.gz",
    "slopvac-x86_64-apple-darwin.tar.gz",
    "slopvac-x86_64-unknown-linux-gnu.tar.gz",
    "slopvac-x86_64-unknown-linux-musl.tar.gz",
)
TAG = "v3.0.0-rc.10"
PAYLOAD = b"#!/bin/sh\necho 'slopvac 3.0.0-rc.10'\n"
TAMPERED = PAYLOAD + b"# tampered\n"
RELEASE_URL = f"https://github.com/slopvac/slopvac/releases/download/{TAG}"
TOKEN = "fixture-token"
ENV_URLS = (
    "SLOPVAC_DOWNLOAD_URL",
    "INSTALLER_DOWNLOAD_URL",
    "SLOPVAC_INSTALLER_GHE_BASE_URL",
    "SLOPVAC_INSTALLER_GITHUB_BASE_URL",
)


@functools.cache
def _archive(payload: bytes) -> bytes:
    """The same bytes on every call: no timestamps, so the embedded checksum stays valid."""
    buffer = io.BytesIO()
    with gzip.GzipFile(fileobj=buffer, mode="wb", mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode="w") as tar:
            info = tarfile.TarInfo("slopvac-release/slopvac")
            info.size = len(payload)
            info.mode = 0o755
            info.mtime = 0
            tar.addfile(info, io.BytesIO(payload))
    return buffer.getvalue()


def _embed_checksums(
    text: str, digest: str, style: str = "sha256", *, skip: str | None = None
) -> str:
    """Add the checksum pair to each archive arm, as dist does when it has the archives.

    The arm of the archive named `skip`, if any, gets no pair.
    """
    arm = re.compile(
        r'^ +"(?P<name>[^"\n]+)"\)\n(?P<indent> +)_arch="[^"\n]+"\n(?= +_zip_ext=)',
        re.MULTILINE,
    )

    def add(m: re.Match[str]) -> str:
        if m.group("name") == skip:
            return m.group(0)
        return (
            m.group(0)
            + f'{m.group("indent")}_checksum_style="{style}"\n'
            + f'{m.group("indent")}_checksum_value="{digest}"\n'
        )

    patched, count = arm.subn(add, text)
    assert count == len(ARCHIVES)
    return patched


def _release_dir(path: Path, payload: bytes = PAYLOAD) -> Path:
    path.mkdir()
    for name in ARCHIVES:
        (path / name).write_bytes(_archive(payload))
    return path


def _files_under(*roots: Path) -> list[Path]:
    return [p for root in roots if root.exists() for p in root.rglob("*") if p.is_file()]


@pytest.fixture(scope="module")
def raw() -> str:
    return FIXTURE.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def signed(raw: str) -> str:
    """The patched installer with the checksum of the genuine archive embedded."""
    digest = hashlib.sha256(_archive(PAYLOAD)).hexdigest()
    return patcher.patch(_embed_checksums(raw, digest))


@pytest.fixture(scope="module")
def unsigned(raw: str) -> str:
    return patcher.patch(raw)


class Run:
    def __init__(self, tmp: Path) -> None:
        self.tmp = tmp
        self.home = tmp / "home"
        self.home.mkdir()
        self.cargo = tmp / "cargo"
        self.release = _release_dir(tmp / "release")

    @property
    def binary(self) -> Path:
        return self.cargo / "bin" / "slopvac"

    def installed(self) -> list[Path]:
        return _files_under(self.cargo, self.home)

    def install(
        self,
        script: str,
        *args: str,
        env: dict[str, str] | None = None,
        path: str | None = None,
        shell: Sequence[str] = ("/bin/sh",),
    ) -> subprocess.CompletedProcess[str]:
        installer = self.tmp / "installer.sh"
        installer.write_text(script, encoding="utf-8")
        base = {
            "PATH": path if path is not None else os.environ["PATH"],
            "HOME": str(self.home),
            "CARGO_HOME": str(self.cargo),
            "XDG_CONFIG_HOME": str(self.home / "config"),
            "SLOPVAC_NO_MODIFY_PATH": "1",
            "SLOPVAC_DISABLE_UPDATE": "1",
        }
        return subprocess.run(
            [*shell, str(installer), *args],
            env={**base, **(env or {})},
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )


@pytest.fixture
def run(tmp_path: Path) -> Run:
    return Run(tmp_path)


class Origin:
    """A local HTTP(S) server that records the path and Authorization header of each request.

    It serves the files of `root` by name. With `redirect`, a request under a `/releases/`
    path gets a redirect to the same file name under `redirect`: a URL names another
    origin, a path starting with `/` this one.
    """

    def __init__(
        self,
        root: Path | None = None,
        *,
        redirect: str | None = None,
        tls: ssl.SSLContext | None = None,
    ) -> None:
        self.requests: list[tuple[str, str | None]] = []
        origin = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:
                origin.requests.append((self.path, self.headers.get("Authorization")))
                name = self.path.rsplit("/", 1)[-1]
                if redirect is not None and "/releases/" in self.path:
                    base = origin.url + redirect if redirect.startswith("/") else redirect
                    self.send_response(302)
                    self.send_header("Location", f"{base}/{name}")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                file = root / name if root is not None else None
                if file is None or not file.is_file():
                    self.send_error(404)
                    return
                body = file.read_bytes()
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: object) -> None:
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        if tls is not None:
            self.server.socket = tls.wrap_socket(self.server.socket, server_side=True)
        self.thread = threading.Thread(
            target=self.server.serve_forever, args=(0.05,), daemon=True
        )
        self.thread.start()
        scheme = "https" if tls is not None else "http"
        self.url = f"{scheme}://127.0.0.1:{self.server.server_address[1]}"

    def archive_requests(self) -> list[str | None]:
        """The Authorization header of every archive request."""
        return [auth for path, auth in self.requests if path.endswith(".tar.gz")]

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


@pytest.fixture
def mirror(run: Run) -> Iterator[Origin]:
    origin = Origin(run.release)
    yield origin
    origin.close()


def test_a_download_url_install_verifies_and_installs(run: Run, signed: str) -> None:
    url = run.release.as_uri()
    result = run.install(signed, "--download-url", url)
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD

    shutil.rmtree(run.cargo)
    result = run.install(signed, f"--download-url={url}")
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD


@pytest.fixture(scope="module")
def sha512_signed(raw: str) -> str:
    """The patched installer with a valid sha512 of the genuine archive embedded."""
    digest = hashlib.sha512(_archive(PAYLOAD)).hexdigest()
    return patcher.patch(_embed_checksums(raw, digest, "sha512"))


@pytest.mark.parametrize(
    ("installer", "payload"),
    [
        pytest.param("signed", TAMPERED, id="tampered-archive"),
        pytest.param("unsigned", PAYLOAD, id="no-embedded-checksum"),
        pytest.param("sha512_signed", PAYLOAD, id="genuine-archive-valid-sha512"),
    ],
)
def test_an_archive_without_a_matching_embedded_sha256_is_refused(
    run: Run, request: pytest.FixtureRequest, installer: str, payload: bytes
) -> None:
    """The download succeeds every time, so only the checksum check can refuse."""
    origin = Origin(_release_dir(run.tmp / "served", payload=payload))
    try:
        result = run.install(
            request.getfixturevalue(installer), "--download-url", origin.url
        )
    finally:
        origin.close()
    assert origin.archive_requests(), "the download must succeed"
    assert result.returncode != 0
    assert run.installed() == []


def _shells() -> list[object]:
    def runs(*argv: str) -> bool:
        if shutil.which(argv[0]) is None:
            return False
        probe = subprocess.run([*argv, "-c", "true"], capture_output=True, check=False)
        return probe.returncode == 0

    inherit = ("bash", "-O", "localvar_inherit")
    return [
        pytest.param(("/bin/sh",), id="sh"),
        # dash (Debian's /bin/sh) keeps the outer value of a variable that `local` declares
        # without a value. Bash does the same with localvar_inherit, on any host.
        pytest.param(
            inherit,
            id="bash-localvar-inherit",
            marks=pytest.mark.skipif(not runs(*inherit), reason="needs bash 5"),
        ),
        pytest.param(
            ("dash",),
            id="dash",
            marks=pytest.mark.skipif(not runs("dash"), reason="needs dash"),
        ),
    ]


@pytest.mark.parametrize("shell", _shells())
def test_checksum_values_in_the_environment_are_ignored(
    run: Run, unsigned: str, mirror: Origin, shell: tuple[str, ...]
) -> None:
    planted = {
        "_checksum_style": "sha256",
        "_checksum_value": hashlib.sha256(_archive(PAYLOAD)).hexdigest(),
    }
    result = run.install(unsigned, "--download-url", mirror.url, env=planted, shell=shell)
    assert mirror.archive_requests(), (
        "the download must succeed, so only the check refuses"
    )
    assert result.returncode != 0
    assert run.installed() == []


def _recording_curl(tmp: Path) -> tuple[str, Path]:
    """A PATH whose curl records its arguments and fails, so no request leaves the test."""
    shim_dir = tmp / "shim"
    shim_dir.mkdir()
    log = tmp / "requests.jsonl"
    shim = shim_dir / "curl"
    shim.write_text(
        f"#!{sys.executable}\n"
        "import json, sys\n"
        f"open({str(log)!r}, 'a').write(json.dumps(sys.argv[1:]) + '\\n')\n"
        "sys.exit(22)\n",
        encoding="utf-8",
    )
    shim.chmod(shim.stat().st_mode | stat.S_IXUSR)
    return f"{shim_dir}{os.pathsep}{os.environ['PATH']}", log


def test_a_missing_download_url_value_is_refused(run: Run, signed: str) -> None:
    path, log = _recording_curl(run.tmp)
    for args in (("--download-url",), ("--download-url=",)):
        result = run.install(signed, *args, path=path)
        assert result.returncode != 0
        assert not log.exists(), "the parser must refuse before any download"
        assert run.installed() == []


# --- the archive is verified with sha256sum or shasum ----------------------------------

_VERIFIER = """\
#!{python}
import hashlib, sys
args = sys.argv[1:]
with open({log!r}, "a") as log:
    log.write(" ".join(args) + "\\n")
mode = {mode!r}
path = args[-1]
if mode == "fail":
    sys.exit(1)
if mode == "lie":
    print("0" * 64 + " *" + path)
    sys.exit(1)
if mode == "garbage":
    print("x" * 64 + " *" + path)
    sys.exit(0)
if mode == "short":
    print("0123abcd *" + path)
    sys.exit(0)
algorithm = "sha256" if {name!r} == "sha256sum" else "sha1"
if "-a" in args:
    algorithm = "sha" + args[args.index("-a") + 1]
with open(path, "rb") as data:
    print(hashlib.new(algorithm, data.read()).hexdigest() + " *" + path)
if mode == "honest-fail":
    sys.exit(1)
"""


def _tool_path(tmp: Path, without: set[str]) -> Path:
    """A directory of symlinks to every command on the host PATH except `without`."""
    bin_dir = tmp / "bin"
    bin_dir.mkdir()
    for directory in os.environ["PATH"].split(os.pathsep):
        if not os.path.isdir(directory):
            continue
        for entry in os.scandir(directory):
            if entry.name in without or (bin_dir / entry.name).exists():
                continue
            if entry.is_file() and os.access(entry.path, os.X_OK):
                (bin_dir / entry.name).symlink_to(entry.path)
    return bin_dir


def _verifier_path(tmp: Path, stubs: dict[str, str]) -> tuple[str, Path]:
    """A PATH without the host's sha256sum and shasum, plus stubs that log each call.

    Mode `ok` prints the digest the real tool prints; `fail` exits 1 silently; `lie`
    prints a well-formed wrong digest and exits 1; `garbage` prints 64 characters that
    are not hex and `short` a hex word that is too short, both exiting 0; `honest-fail` prints the right digest and exits 1. The shasum stub, like the real one, computes sha1 unless `-a` names another size.
    """
    bin_dir = _tool_path(tmp, {"sha256sum", "shasum"})
    logs = tmp / "verifiers"
    logs.mkdir()
    for name, mode in stubs.items():
        stub = bin_dir / name
        stub.write_text(
            _VERIFIER.format(
                python=sys.executable, log=str(logs / name), mode=mode, name=name
            ),
            encoding="utf-8",
        )
        stub.chmod(0o755)
    return str(bin_dir), logs


@pytest.mark.parametrize(
    ("stubs", "used"),
    [
        pytest.param({"sha256sum": "ok"}, "sha256sum", id="sha256sum-only"),
        pytest.param({"shasum": "ok"}, "shasum", id="shasum-only"),
        pytest.param(
            {"sha256sum": "fail", "shasum": "ok"}, "shasum", id="broken-sha256sum"
        ),
        pytest.param(
            {"sha256sum": "lie", "shasum": "ok"},
            "shasum",
            id="sha256sum-prints-then-fails",
        ),
        pytest.param(
            {"sha256sum": "garbage", "shasum": "ok"},
            "shasum",
            id="sha256sum-prints-no-hex",
        ),
        pytest.param(
            {"sha256sum": "short", "shasum": "ok"},
            "shasum",
            id="sha256sum-prints-short-hex",
        ),
    ],
)
def test_either_verifier_verifies_the_archive(
    run: Run, signed: str, mirror: Origin, stubs: dict[str, str], used: str
) -> None:
    path, logs = _verifier_path(run.tmp, stubs)
    result = run.install(signed, "--download-url", mirror.url, path=path)
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD
    assert (logs / used).exists()

    shutil.rmtree(run.cargo)
    tampered = Origin(_release_dir(run.tmp / "tampered", payload=TAMPERED))
    try:
        result = run.install(signed, "--download-url", tampered.url, path=path)
    finally:
        tampered.close()
    assert tampered.archive_requests()
    assert result.returncode != 0
    assert not run.cargo.exists() or _files_under(run.cargo) == []


@pytest.mark.parametrize(
    "stubs",
    [
        pytest.param({}, id="neither"),
        pytest.param({"sha256sum": "fail", "shasum": "fail"}, id="both-broken"),
        pytest.param({"sha256sum": "lie", "shasum": "lie"}, id="both-print-then-fail"),
        pytest.param(
            {"sha256sum": "garbage", "shasum": "garbage"}, id="both-print-no-digest"
        ),
        # A failed run yields no digest, even a right one.
        pytest.param({"sha256sum": "honest-fail"}, id="sha256sum-right-digest-but-fails"),
        pytest.param({"shasum": "honest-fail"}, id="shasum-right-digest-but-fails"),
    ],
)
def test_no_working_verifier_refuses_the_archive(
    run: Run, signed: str, mirror: Origin, stubs: dict[str, str]
) -> None:
    path, _logs = _verifier_path(run.tmp, stubs)
    result = run.install(signed, "--download-url", mirror.url, path=path)
    assert mirror.archive_requests(), (
        "the download must succeed, so only the check refuses"
    )
    assert result.returncode != 0
    assert run.installed() == []


# --- the location and the GitHub token ------------------------------------------------


def test_the_environment_cannot_redirect_the_download(run: Run, signed: str) -> None:
    path, log = _recording_curl(run.tmp)
    env = {name: run.release.as_uri() for name in ENV_URLS}
    result = run.install(signed, env=env, path=path)
    assert result.returncode != 0
    assert not run.binary.exists()
    requested = [
        arg
        for line in log.read_text(encoding="utf-8").splitlines()
        for arg in json.loads(line)
        if "://" in arg
    ]
    assert requested
    assert all(url.startswith(RELEASE_URL + "/") for url in requested), requested


def test_the_flag_wins_over_the_environment(run: Run, signed: str) -> None:
    env = {name: "file:///nonexistent" for name in ENV_URLS}
    result = run.install(signed, "--download-url", run.release.as_uri(), env=env)
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD


@pytest.fixture(scope="module")
def tls(tmp_path_factory: pytest.TempPathFactory) -> tuple[ssl.SSLContext, Path]:
    """A server context with a self-signed certificate for 127.0.0.1, and that certificate."""
    directory = tmp_path_factory.mktemp("tls")
    cert, key = directory / "cert.pem", directory / "key.pem"
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1"]
        + ["-keyout", str(key), "-out", str(cert), "-subj", "/CN=127.0.0.1"]
        + ["-addext", "subjectAltName=IP:127.0.0.1"],
        check=True,
        capture_output=True,
    )
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    return context, cert


DOWNLOADERS = [
    pytest.param("curl", id="curl"),
    pytest.param(
        "wget",
        id="wget",
        marks=pytest.mark.skipif(shutil.which("wget") is None, reason="needs wget"),
    ),
]


def _downloader_env(run: Run, downloader: str, cert: Path) -> tuple[str, dict[str, str]]:
    """A PATH whose only downloader is `downloader`, and an environment that trusts `cert`."""
    other = {"curl": "wget", "wget": "curl"}[downloader]
    path = str(_tool_path(run.tmp, {other}))
    wgetrc = run.tmp / "wgetrc"
    wgetrc.write_text(f"ca_certificate = {cert}\n", encoding="utf-8")
    env = {
        "SLOPVAC_GITHUB_TOKEN": TOKEN,
        "CURL_CA_BUNDLE": str(cert),
        "SSL_CERT_FILE": str(cert),
        "WGETRC": str(wgetrc),
    }
    return path, env


@pytest.mark.parametrize("downloader", DOWNLOADERS)
def test_the_github_token_never_reaches_a_download_url_mirror(
    run: Run,
    signed: str,
    mirror: Origin,
    tls: tuple[ssl.SSLContext, Path],
    downloader: str,
) -> None:
    path, env = _downloader_env(run, downloader, tls[1])
    result = run.install(signed, "--download-url", mirror.url, env=env, path=path)
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD
    assert mirror.archive_requests()
    assert all(auth is None for _path, auth in mirror.requests), mirror.requests


def _local_release(script: str, origin: Origin) -> tuple[str, str]:
    """`script` with its release URL moved to `origin`, and that URL."""
    url = f"{origin.url}/slopvac/releases/download/{TAG}"
    moved = script.replace(RELEASE_URL, url)
    assert moved != script
    return moved, url


def _requests_under(origin: Origin, part: str) -> list[str | None]:
    return [auth for path, auth in origin.requests if part in path]


@pytest.mark.parametrize(
    ("downloader", "curlrc"),
    [
        pytest.param("curl", False, id="curl"),
        # A .curlrc that turns on redirects must not reach the request with the token.
        pytest.param("curl", True, id="curl-curlrc-location"),
        *(
            pytest.param("wget", False, id=p.id, marks=p.marks)
            for p in DOWNLOADERS
            if p.id == "wget"
        ),
    ],
)
def test_the_github_token_goes_to_the_release_origin_and_not_across_its_redirect(
    run: Run,
    signed: str,
    tls: tuple[ssl.SSLContext, Path],
    downloader: str,
    curlrc: bool,
) -> None:
    """The release origin is a local HTTPS server that redirects to another path on itself.

    The redirect stays on the same origin, so curl's own rule against carrying a header
    to another host cannot be what keeps the token away.
    """
    context, cert = tls
    if curlrc:
        for home in (run.home, run.home / "config"):
            home.mkdir(exist_ok=True)
            (home / ".curlrc").write_text("location\n", encoding="utf-8")
    release = Origin(run.release, redirect="/assets", tls=context)
    try:
        script, _url = _local_release(signed, release)
        path, env = _downloader_env(run, downloader, cert)
        result = run.install(script, env=env, path=path)
    finally:
        release.close()
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD
    assets = _requests_under(release, "/assets/")
    assert assets, release.requests
    assert all(auth is None for auth in assets), release.requests
    # curl carries the token to the release path; wget repeats headers on a redirect,
    # so it never carries the token.
    expected = f"Bearer {TOKEN}" if downloader == "curl" else None
    assert _requests_under(release, "/releases/") == [expected]


@pytest.mark.parametrize("spelling", ["separate", "equals"])
def test_a_download_url_naming_the_release_url_sends_no_token(
    run: Run, signed: str, tls: tuple[ssl.SSLContext, Path], spelling: str
) -> None:
    context, cert = tls
    release = Origin(run.release, tls=context)
    try:
        script, url = _local_release(signed, release)
        args = (
            ("--download-url", url)
            if spelling == "separate"
            else (f"--download-url={url}",)
        )
        path, env = _downloader_env(run, "curl", cert)
        result = run.install(script, *args, env=env, path=path)
    finally:
        release.close()
    assert result.returncode == 0, result.stderr
    assert run.binary.read_bytes() == PAYLOAD
    assert release.archive_requests()
    assert all(auth is None for _path, auth in release.requests), release.requests


# --- the release smoke check of the signed installer ------------------------------------


def _smoke_archives(tmp: Path) -> Path:
    return _release_dir(tmp / "assets")


def test_the_smoke_check_installs_genuine_and_refuses_tampered_archives(
    tmp_path: Path, signed: str
) -> None:
    installer = tmp_path / "slopvac-installer.sh"
    installer.write_text(signed, encoding="utf-8")
    smoke.check_installer(installer, _smoke_archives(tmp_path), TAG, tmp_path / "work")


def test_the_smoke_check_fails_a_release_installer_without_checksums(
    tmp_path: Path, unsigned: str
) -> None:
    installer = tmp_path / "slopvac-installer.sh"
    installer.write_text(unsigned, encoding="utf-8")
    with pytest.raises(ValueError):
        smoke.check_installer(
            installer, _smoke_archives(tmp_path), TAG, tmp_path / "work"
        )


def test_the_smoke_check_fails_an_installer_that_does_not_compare(
    tmp_path: Path, signed: str
) -> None:
    compare = 'if [ "$_calculated_checksum" != "$_checksum_value" ]; then'
    assert signed.count(compare) == 1
    installer = tmp_path / "slopvac-installer.sh"
    installer.write_text(signed.replace(compare, "if false; then"), encoding="utf-8")
    with pytest.raises(ValueError):
        smoke.check_installer(
            installer, _smoke_archives(tmp_path), TAG, tmp_path / "work"
        )


def test_the_smoke_command_reports_a_failed_check(tmp_path: Path, unsigned: str) -> None:
    installer = tmp_path / "slopvac-installer.sh"
    installer.write_text(unsigned, encoding="utf-8")
    archives = _smoke_archives(tmp_path)
    argv = ["check-installer", str(installer), str(archives), TAG, "--work"]
    assert smoke.main([*argv, str(tmp_path / "bad")]) == 1


# --- the release checks every embedded digest before it signs ---------------------------

MUSL = "slopvac-x86_64-unknown-linux-musl.tar.gz"


def test_the_digest_check_passes_an_installer_that_embeds_every_archive(
    tmp_path: Path, signed: str
) -> None:
    patcher.check_digests(signed, _release_dir(tmp_path / "built"))


def _musl_fault(raw: str, built: Path, fault: str) -> str:
    genuine = hashlib.sha256(_archive(PAYLOAD)).hexdigest()
    if fault == "missing":
        return patcher.patch(_embed_checksums(raw, genuine, skip=MUSL))
    if fault == "absent-archive":
        (built / MUSL).unlink()
    elif fault == "wrong":
        (built / MUSL).write_bytes(_archive(TAMPERED))
    return patcher.patch(_embed_checksums(raw, genuine))


@pytest.mark.parametrize("fault", ["missing", "wrong", "absent-archive"])
def test_the_digest_check_fails_when_only_the_musl_archive_is_not_covered(
    tmp_path: Path, raw: str, fault: str
) -> None:
    """No smoke runner selects x86-64 musl, so this check is what covers it."""
    built = _release_dir(tmp_path / "built")
    installer = _musl_fault(raw, built, fault)
    with pytest.raises(ValueError, match=re.escape(MUSL)):
        patcher.check_digests(installer, built)


def test_the_digest_check_fails_on_a_built_archive_it_cannot_see_selected(
    tmp_path: Path, signed: str
) -> None:
    built = _release_dir(tmp_path / "built")
    extra = "slopvac-riscv64gc-unknown-linux-gnu.tar.gz"
    (built / extra).write_bytes(_archive(PAYLOAD))
    with pytest.raises(ValueError, match=re.escape(extra)):
        patcher.check_digests(signed, built)


def test_the_digest_check_refuses_a_non_sha256_style(
    tmp_path: Path, sha512_signed: str
) -> None:
    with pytest.raises(ValueError):
        patcher.check_digests(sha512_signed, _release_dir(tmp_path / "built"))


def test_the_digest_check_command_reports_its_result(
    tmp_path: Path, raw: str, signed: str
) -> None:
    built = _release_dir(tmp_path / "built")
    good, bad = tmp_path / "good.sh", tmp_path / "bad.sh"
    good.write_text(signed, encoding="utf-8")
    bad.write_text(_musl_fault(raw, built, "missing"), encoding="utf-8")
    assert patcher.main(["--check-digests", str(good), str(built)]) == 0
    assert patcher.main(["--check-digests", str(bad), str(built)]) == 1


# --- the patch refuses a template it does not know ---------------------------------


def test_the_fixture_is_the_installer_of_the_pinned_dist(raw: str) -> None:
    pinned = tomllib.loads((ROOT / "dist-workspace.toml").read_text(encoding="utf-8"))
    receipt = next(line for line in raw.splitlines() if '"provider"' in line)
    provider = json.loads(receipt)["provider"]
    assert provider["version"] == pinned["dist"]["cargo-dist-version"], (
        "dist-workspace.toml pins another cargo-dist: render the installer again "
        "(dist build --artifacts=global) into tests/fixtures/slopvac-installer.generated.sh"
    )


@pytest.mark.parametrize(
    "anchor",
    [
        'for arg in "$@"; do',
        "    -h, --help\n            Print help information\n",
        'say "no checksums to verify" 1>&2',
        'if [ -z "$_checksum_value" ]; then',
        'if [ -n "${SLOPVAC_DOWNLOAD_URL:-}" ]; then',
        "    local _checksum_style\n    local _checksum_value\n",
        'curl -sSfL --header "Authorization: Bearer ${AUTH_TOKEN}" "$1" -o "$2"',
        'wget --header "Authorization: Bearer ${AUTH_TOKEN}" "$1" -O "$2"',
    ],
)
def test_a_changed_template_fails_the_patch(raw: str, anchor: str) -> None:
    assert anchor in raw
    with pytest.raises(ValueError):
        patcher.patch(raw.replace(anchor, "# changed"))


# Every arm of the template's verify_checksum `case`, by its pattern line.
VERIFY_ARMS = (
    "sha256)",
    "sha512)",
    "sha3-256)",
    "sha3-512)",
    "blake2s)",
    "blake2b)",
    "false)",
    "*)",
)


def _verify_block(raw: str) -> str:
    start = raw.index("verify_checksum() {\n")
    return raw[start : raw.index("\n}\n", start) + 3]


def _arm(block: str, pattern: str) -> str:
    match = re.search(
        rf"^        {re.escape(pattern)}\n(?:.*\n)*?            ;;\n", block, re.MULTILINE
    )
    assert match is not None, pattern
    return match.group(0)


def _verify_drift() -> list[object]:
    cases: list[object] = []
    for pattern in VERIFY_ARMS:
        cases.append(pytest.param(pattern, "drop", id=f"drop {pattern}"))
        cases.append(pytest.param(pattern, "edit", id=f"edit {pattern}"))
    cases.append(pytest.param("*)", "add", id="add an arm"))
    cases.append(pytest.param("", "compare", id="edit the comparison"))
    return cases


@pytest.mark.parametrize(("pattern", "change"), _verify_drift())
def test_a_changed_verification_block_fails_the_patch(
    raw: str, pattern: str, change: str
) -> None:
    block = _verify_block(raw)
    if change == "compare":
        drifted = block.replace('!= "$_checksum_value"', '= "$_checksum_value"')
    else:
        arm = _arm(block, pattern)
        header = f"        {pattern}\n"
        new = {
            "drop": "",
            "edit": arm.replace(header, header + "            : drift\n", 1),
            "add": "        md5)\n            ;;\n" + arm,
        }[change]
        drifted = block.replace(arm, new)
    assert drifted != block
    assert [line for line in VERIFY_ARMS if f"        {line}\n" in block] == list(
        VERIFY_ARMS
    )
    with pytest.raises(ValueError):
        patcher.patch(raw.replace(block, drifted))


def test_the_command_line_rewrites_the_file_and_reports_a_failed_patch(
    tmp_path: Path,
) -> None:
    target = tmp_path / "installer.sh"
    shutil.copy(FIXTURE, target)
    ok = subprocess.run(
        ["python3", str(SCRIPT), str(target)], capture_output=True, check=False
    )
    assert ok.returncode == 0
    assert target.read_text(encoding="utf-8") != FIXTURE.read_text(encoding="utf-8")
    again = subprocess.run(
        ["python3", str(SCRIPT), str(target)], capture_output=True, check=False
    )
    assert again.returncode == 1
