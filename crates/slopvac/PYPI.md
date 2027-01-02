# slopvac

Command-line prose linter for AI-generated text patterns. It reads Markdown, MDX, HTML, plain
text, reStructuredText, Office documents, PNG diagrams that embed their draw.io, Excalidraw or
PlantUML source and, with `--mode code-comments`, the comments of source files. This wheel contains the prebuilt `slopvac` binary, so no Rust toolchain is needed.

```sh
uvx slopvac lint README.md
uvx slopvac init
```

`lint` uses the built-in defaults until a project has a `slopvac.toml`. `init` writes `slopvac.toml` and the agent steering files: a block in
`AGENTS.md` and the `slopvac-prose` skill. Pass `--skip-agents` to leave the agent files alone.

`pipx run slopvac` and `pip install slopvac` work too. The wheel needs Python 3.9 or later and
ships for macOS (arm64), Linux x86_64 (glibc and musl) and Linux arm64 (glibc). On Windows, run it
inside WSL.

Documentation: <https://slopvac.dev/>. Source: <https://github.com/slopvac/slopvac>.
