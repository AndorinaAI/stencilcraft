# Assets

Every image, icon, font, cursor or other creative asset bundled into this repository must
have a row here: path, author, source URL, licence, notes. Origins allowed: original work
by a contributor (licensing it MIT OR Apache-2.0), OSI open source, public domain / CC0,
or Creative Commons with redistribution allowed. `cargo xtask ci` fails on an
unattributed asset.

Prefer art generated in code for defaults (cursors, panel icons,
sample documents' content); if the provenance of an asset is unclear, don't add it.

| Path | Author | Source | Licence | Notes |
| --- | --- | --- | --- | --- |
| `assets/app-icon/stencilcraft.svg` | StencilCraft contributors (project owner) | original, drawn for this project (no external source) | MIT OR Apache-2.0 | App icon: paper stencil with a bridged ring cut-out and a craft knife on a dashed cut; single source of truth |
| `assets/app-icon/stencilcraft-1024.png`, `stencilcraft-macos-512.png`, `stencilcraft.ico`, `stencilcraft.icns`, `hicolor/**/ai.storyteller.stencilcraft.{png,svg}` | StencilCraft contributors (project owner) | rendered from `assets/app-icon/stencilcraft.svg` by `packaging/icons.sh` | MIT OR Apache-2.0 | Platform icon renders; regenerable |
| `assets/app-icon/stencilcraft-nightly.{svg,png,ico,icns}`, `assets/app-icon/stencilcraft-nightly-1024.png`, `assets/app-icon/nightly-provenance.json` | StencilCraft contributors (project owner) | code-generated deep-background derivative of `assets/app-icon/stencilcraft.svg` (method and hashes in `assets/app-icon/nightly-provenance.json`) | MIT OR Apache-2.0 | Nightly build window, tar, Windows EXE, and macOS bundle icons plus provenance record |
| `docs/images/starter-preview.png` | StencilCraft contributors (project owner) | rendered by `stencilcraft-svg` export of `examples/starter.stencilcraft` | MIT OR Apache-2.0 | Developer fixture preview; regenerable (`cargo run -p stencilcraft-cli -- run … --export` + `rsvg-convert`) |
| `docs/images/stencil-frame-preview.png` | StencilCraft contributors (project owner) | rendered by `stencilcraft-svg` export of `examples/stencil-frame.stencilcraft` | MIT OR Apache-2.0 | Developer fixture preview; regenerable same way |
| `docs/images/poster-tile-preview.png` | StencilCraft contributors (project owner) | rendered by `stencilcraft-tiling` + `stencilcraft-svg` export of `examples/poster.stencilcraft` tile 0 | MIT OR Apache-2.0 | Developer fixture preview; regenerable same way |
| `docs/images/poster-tile-01-preview.png` | StencilCraft contributors (project owner) | rendered by `stencilcraft-tiling` + `stencilcraft-svg` export of `examples/poster.stencilcraft` tile 1 | MIT OR Apache-2.0 | Developer fixture preview (spare tile render); regenerable same way |
| `docs/brand/artcraft-logo.svg`, `docs/brand/artcraft-logo-white.svg` | ArtCraft / Storytold | official ArtCraft brand assets (`docs/brand/LICENSE-brand.txt`) | Brand asset (see `docs/brand/LICENSE-brand.txt`) | README header logo (light and dark mode) |
| `examples/botanical-stencil.stencilcraft` | StencilCraft contributors | Adapted from the botanical design in #164, with crossing engraving guides removed | MIT OR Apache-2.0 | Botanical stencil with 33 closed cut paths |
| `docs/images/stencilcraft-botanical-stencil-dark.png`, `docs/images/stencilcraft-botanical-stencil-light.png` | StencilCraft contributors | desktop captures of the botanical project above in the default StencilCraft workspace on Linux | MIT OR Apache-2.0 | README hero, light and dark modes |
| `docs/images/stencilcraft-editor-rosette-dark.png`, `docs/images/stencilcraft-editor-rosette-light.png`, `docs/images/stencilcraft-editor-herbs-label-dark.png`, `docs/images/stencilcraft-editor-herbs-label-light.png` | StencilCraft contributors | desktop captures of the projects below in the default StencilCraft workspace on Linux | MIT OR Apache-2.0 | README artwork showcase |
| `examples/editor-rosette.stencilcraft`, `examples/editor-herbs-label.stencilcraft` | StencilCraft contributors | original artwork built from blank documents using StencilCraft’s live editor commands; label lettering created by its text tool with DejaVu fonts | MIT OR Apache-2.0 | Editable showcase project files |
| `examples/phase6/*.stencilcraft`, `examples/phase6/expected/*.gcode` | StencilCraft contributors | generated from code (rectangles and an 8×8 gradient PNG); no external art or fonts | MIT OR Apache-2.0 | Phase 6 Fill/Raster UAT fixtures and their deterministic CLI exports; regenerate with `examples/phase6/README.md` |
| `examples/phase6/assets/cat-photo.png` | AdinaVoicu (photograph); StencilCraft contributors (downscale) | https://commons.wikimedia.org/wiki/File:Tabby_cat_with_blue_eyes-3336579.jpg (original on pixabay.com, id 3336579) | CC0 1.0 (https://creativecommons.org/publicdomain/zero/1.0/) | 120×144 downscale of a black tabby and white cat portrait, used by `raster-photo.stencilcraft` and the Import Image UAT journey |
| `examples/phase6/uat17-operator.stencilcraft` | StencilCraft contributors (project owner) | operator's own document, placed by its owner to report 06-UAT item 17 and used locally under the clean-room rule for user files | MIT OR Apache-2.0 | A Cut over one placed photo with no strategy chosen, the state the profile-link regression starts from |
| `examples/phase3/operations-mixed.stencilcraft`, `examples/phase3/expected/operations-mixed.gcode` | StencilCraft contributors | generated from code (rectangles and lines); no external art or fonts | MIT OR Apache-2.0 | Phase 3 per-operation output UAT fixture and its deterministic CLI export; see `examples/phase3/README.md` |
