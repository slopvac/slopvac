# slopvac

Command-line prose linter for AI-generated text patterns. It reads Markdown, MDX, HTML, plain
text, reStructuredText, Office documents, diagram files and, with `--mode code-comments`, the comments of source
files. This wheel contains the prebuilt `slopvac` binary, so no Rust toolchain is needed.

```sh
uvx slopvac init
uvx slopvac lint README.md
```

`pipx run slopvac` and `pip install slopvac` work too. The wheel needs Python 3.9 or later and
ships for macOS (arm64), Linux x86_64 (glibc and musl) and Linux arm64 (glibc). On Windows, run it
inside WSL.

Documentation: <https://slopvac.dev/>. Source: <https://github.com/slopvac/slopvac>.
