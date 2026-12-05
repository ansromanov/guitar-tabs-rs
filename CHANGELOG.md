# Changelog

All notable changes are recorded here. Releases are cut from Conventional
Commits with `git-cliff`; see [releases](docs/src/releases.md).

## v0.5.0 - 2026-12-05

### Breaking Changes
- Rename the crate to guitar-tabs (#82) (b369053)


### Bug Fixes
- Bump minor for breaking changes in 0.x and refuse 1.0 without STABLE (#86) (62714f1)

## v0.4.0 - 2026-12-04

### Features
- Tempo map, voices, velocity and DAW import examples (#63) (7ce066f)

## v0.3.0 - 2026-11-30

### Bug Fixes
- Keep the checkout clean so cargo publish runs (#60) (ce91baa)


### Features
- Diff API for two versions of a score; tabs diff shows the differences (#56) (a5547f3)
- Compare a result with a reference in one call (#59) (798ae10)
- WebAssembly build checked in CI (#58) (971a731)

## v0.2.1 - 2026-11-30

### Bug Fixes
- Every feature compiles on its own (#39) (ee3226a)

## v0.2.0 - 2026-11-30

### Bug Fixes
- Retune returns InvalidSelection for a track outside the document (#19) (901de7d)
- An assert pattern needs a word boundary (#21) (b61ecf3)


### Features
- Machine-readable --json output (#29) (1b1f17c)

## 0.1.1 - 2026-11-22

### Bug fixes

- Build against `zip` 2.6, which a dependent resolves without the lockfile;
  0.1.0 failed to compile there. CI now also tests with the newest compatible
  dependencies.

### Changes

- Minimum supported Rust version is 1.88 for every feature (was 1.85 for all
  but the AI connectors); the newest compatible dependencies need it.

## 0.1.0 - 2026-11-22

### Features

- Initial public release: GP7/8, MIDI and MusicXML codecs; ASCII, HTML, PDF and
  WAV renderers; inspection; deterministic edits; style-neutral generation,
  arrangement and assessment; optional AI connectors for Anthropic,
  OpenAI-compatible services, Gemini and Ollama, configured through `AiConfig`.

### Bug fixes

- `EditError`, `PitchError` and `SelectionError` implement `std::error::Error`,
  so they propagate with `?` (#4).
- Index-free iteration in five loops flagged by clippy on Rust 1.100 (#1).

### Documentation

- Every public item is documented and `missing_docs` is enforced (#4).
- The tabslib book and API reference on GitHub Pages (#5).

### Licensing

- Dual-licensed under MIT OR Apache-2.0 (#3).
