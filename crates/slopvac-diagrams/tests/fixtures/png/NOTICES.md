# Notices for the PNG fixtures

Four fixtures here hold content from other projects. Each project keeps its
copyright. `README.md` describes every fixture, and the full license texts are
in `licenses/`.

## jgraph/drawio-diagrams

- Repository: <https://github.com/jgraph/drawio-diagrams>
- Commit: `844e04e13de45dec8e5c57b503b66ef859517bca`
- Copyright: the upstream `LICENSE` names no copyright holder.
- License: [Apache-2.0](https://github.com/jgraph/drawio-diagrams/blob/844e04e13de45dec8e5c57b503b66ef859517bca/LICENSE).
  The repository has no `NOTICE` file at that commit.
- License text: `licenses/jgraph_drawio-diagrams.txt`, the upstream `LICENSE`
  file, unchanged.
- Files:
  - `ochre-chunk.drawio.png`, from
    <https://github.com/jgraph/drawio-diagrams/blob/844e04e13de45dec8e5c57b503b66ef859517bca/diagrams/from-ochre-to-online.drawio.png>
- Changes: slopvac keeps the `tEXt mxfile` chunk of the original byte for byte
  and replaces the image chunks with a 2x2 white image.

## excalidraw/excalidraw

- Repository: <https://github.com/excalidraw/excalidraw>
- Commit: `30a4c631a5e4ffc1c1f9dab6a54b6dca495bc676`
- Copyright: Copyright (c) 2020 Excalidraw
- License: [MIT](https://github.com/excalidraw/excalidraw/blob/30a4c631a5e4ffc1c1f9dab6a54b6dca495bc676/LICENSE)
- License text: `licenses/excalidraw_excalidraw.txt`, the upstream `LICENSE`
  file, unchanged.
- Files:
  - `excalidraw-smiley_embedded_v2.png`, from
    <https://github.com/excalidraw/excalidraw/blob/30a4c631a5e4ffc1c1f9dab6a54b6dca495bc676/packages/excalidraw/tests/fixtures/smiley_embedded_v2.png>,
    unchanged.
  - `excalidraw-test_embedded_v1.png`, from
    <https://github.com/excalidraw/excalidraw/blob/30a4c631a5e4ffc1c1f9dab6a54b6dca495bc676/packages/excalidraw/tests/fixtures/test_embedded_v1.png>,
    unchanged.
  - `excalidraw-smiley_embedded_v2-uncompressed-derived.png`, derived from
    `smiley_embedded_v2.png`.
- Changes: in the derived file, slopvac keeps the image chunks of the original and
  rebuilds its `tEXt` chunk with the same scene in an uncompressed wrapper.
