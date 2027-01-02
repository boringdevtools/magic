# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.42](https://github.com/boringdevtools/magic/compare/v0.1.41...v0.1.42) - 2027-01-02

### Added

- magic tunnel, a public https address for a local port, encrypted end to end ([#123](https://github.com/boringdevtools/magic/pull/123))

## [0.1.41](https://github.com/boringdevtools/magic/compare/v0.1.40...v0.1.41) - 2027-01-01

### Added

- palette and web pages in the look of cospace ([#121](https://github.com/boringdevtools/magic/pull/121))
- record the screen, and copy text and QR codes from it ([#120](https://github.com/boringdevtools/magic/pull/120))

## [0.1.40](https://github.com/boringdevtools/magic/compare/v0.1.39...v0.1.40) - 2026-12-31

### Added

- *(palette)* the theme cospace follows the desktop ([#118](https://github.com/boringdevtools/magic/pull/118))

## [0.1.39](https://github.com/boringdevtools/magic/compare/v0.1.38...v0.1.39) - 2026-12-30

### Fixed

- *(palette)* show the caret and every space, and allow several lines ([#116](https://github.com/boringdevtools/magic/pull/116))

## [0.1.38](https://github.com/boringdevtools/magic/compare/v0.1.37...v0.1.38) - 2026-12-30

### Fixed

- *(config)* wait for the file watcher without waking up five times per second ([#113](https://github.com/boringdevtools/magic/pull/113))

## [0.1.37](https://github.com/boringdevtools/magic/compare/v0.1.36...v0.1.37) - 2026-12-30

### Added

- *(palette)* your cospace layouts in >cs and for agents ([#111](https://github.com/boringdevtools/magic/pull/111))
- *(search)* show a search as a web page, with Claude beside it ([#109](https://github.com/boringdevtools/magic/pull/109))
- a search uses the Claude account of the cospace profile in use, and keeps it ([#108](https://github.com/boringdevtools/magic/pull/108))

### Fixed

- *(palette)* mark copied secrets, so that clipboard programs do not keep them ([#112](https://github.com/boringdevtools/magic/pull/112))

## [0.1.36](https://github.com/boringdevtools/magic/compare/v0.1.35...v0.1.36) - 2026-12-29

### Added

- magic search, several search engines, a checked answer, every search kept ([#106](https://github.com/boringdevtools/magic/pull/106))
- magic config is in step at login, wake and unlock, and takes no mistakes ([#104](https://github.com/boringdevtools/magic/pull/104))
- the palette restarts and shuts down through cospace, where Esc takes it back ([#107](https://github.com/boringdevtools/magic/pull/107))

## [0.1.35](https://github.com/boringdevtools/magic/compare/v0.1.34...v0.1.35) - 2026-12-29

### Added

- magic mcp, your AI agent changes settings and works the desktop ([#102](https://github.com/boringdevtools/magic/pull/102))

## [0.1.34](https://github.com/boringdevtools/magic/compare/v0.1.33...v0.1.34) - 2026-12-28

### Added

- magic config takes along the wallpapers that the config names ([#99](https://github.com/boringdevtools/magic/pull/99))
- magic settings, every setting of cospace and magic on one page ([#100](https://github.com/boringdevtools/magic/pull/100))

### Fixed

- the install hint for offline translation gives commands that work ([#98](https://github.com/boringdevtools/magic/pull/98))

## [0.1.33](https://github.com/boringdevtools/magic/compare/v0.1.32...v0.1.33) - 2026-12-28

### Added

- screenshots on cospace, a key for the Bluetooth headset, offline translation ([#97](https://github.com/boringdevtools/magic/pull/97))
- mon align lines monitors up so the pointer does not jump ([#96](https://github.com/boringdevtools/magic/pull/96))

### Fixed

- magic config takes pictures up to 50 MiB ([#94](https://github.com/boringdevtools/magic/pull/94))

## [0.1.32](https://github.com/boringdevtools/magic/compare/v0.1.31...v0.1.32) - 2026-12-28

### Added

- magic config: cospace and magic settings in a private repository, in step everywhere ([#92](https://github.com/boringdevtools/magic/pull/92))

## [0.1.31](https://github.com/boringdevtools/magic/compare/v0.1.30...v0.1.31) - 2026-12-28

### Added

- magic media, everyday jobs for pictures and videos ([#90](https://github.com/boringdevtools/magic/pull/90))
- change cospace layouts and move windows from the palette ([#89](https://github.com/boringdevtools/magic/pull/89))

## [0.1.30](https://github.com/boringdevtools/magic/compare/v0.1.29...v0.1.30) - 2026-12-27

### Added

- magic edit, a text editor in a window of its own ([#87](https://github.com/boringdevtools/magic/pull/87))

## [0.1.29](https://github.com/boringdevtools/magic/compare/v0.1.28...v0.1.29) - 2026-12-26

### Added

- magic app: web apps from one list, installed by Chrome and focused if open ([#85](https://github.com/boringdevtools/magic/pull/85))
- magic monitors (mon) and magic audio (au) ([#82](https://github.com/boringdevtools/magic/pull/82))
- -magic-voice,-speech-in-your-own-voice-English-and-German ([#81](https://github.com/boringdevtools/magic/pull/81))
- vv wraps long lines by default and selects with Shift+arrows and the mouse ([#84](https://github.com/boringdevtools/magic/pull/84))

### Fixed

- *(site)* list and document every magic tool ([#86](https://github.com/boringdevtools/magic/pull/86))

## [0.1.28](https://github.com/boringdevtools/magic/compare/v0.1.27...v0.1.28) - 2026-12-23

### Other

- super-minimal IDE with git integration and comprehensive vim modes ([#78](https://github.com/boringdevtools/magic/pull/78))
- drop-receive-files-from-an-iPhone-over-HTTPS ([#79](https://github.com/boringdevtools/magic/pull/79))

## [0.1.27](https://github.com/boringdevtools/magic/compare/v0.1.26...v0.1.27) - 2026-12-21

### Added

- *(palette)* force = true on a github.toml watch approves PRs whatever their state ([#76](https://github.com/boringdevtools/magic/pull/76))

## [0.1.26](https://github.com/boringdevtools/magic/compare/v0.1.25...v0.1.26) - 2026-12-20

### Added

- magic transcribe (tx) + palette dictation mode ([#72](https://github.com/boringdevtools/magic/pull/72))

## [0.1.25](https://github.com/boringdevtools/magic/compare/v0.1.24...v0.1.25) - 2026-12-18

### Added

- *(share-pick)* xdph share picker with app filter and window previews ([#70](https://github.com/boringdevtools/magic/pull/70))

## [0.1.24](https://github.com/boringdevtools/magic/compare/v0.1.23...v0.1.24) - 2026-12-18

### Added

- *(palette)* power profile mode (>pp) ([#67](https://github.com/boringdevtools/magic/pull/67))

### Fixed

- *(share)* portal checks in magic doctor, grim fallback when the portal is down ([#69](https://github.com/boringdevtools/magic/pull/69))

## [0.1.23](https://github.com/boringdevtools/magic/compare/v0.1.22...v0.1.23) - 2026-12-16

### Added

- *(palette)* enter a shadowed prefix at once (>p lists prompts) ([#65](https://github.com/boringdevtools/magic/pull/65))

## [0.1.22](https://github.com/boringdevtools/magic/compare/v0.1.21...v0.1.22) - 2026-12-16

### Fixed

- *(update)* link new aliases (cg) with the new binary after an update ([#63](https://github.com/boringdevtools/magic/pull/63))

## [0.1.21](https://github.com/boringdevtools/magic/compare/v0.1.20...v0.1.21) - 2026-12-16

### Added

- *(changes)* git changes TUI (cg) ([#61](https://github.com/boringdevtools/magic/pull/61))

### Fixed

- *(palette)* clipboard rows newest copy first, pinned rows included ([#60](https://github.com/boringdevtools/magic/pull/60))

## [0.1.20](https://github.com/boringdevtools/magic/compare/v0.1.19...v0.1.20) - 2026-12-16

### Added

- *(palette)* annotate bar gets Copy and Save buttons with key hints ([#58](https://github.com/boringdevtools/magic/pull/58))

## [0.1.19](https://github.com/boringdevtools/magic/compare/v0.1.18...v0.1.19) - 2026-12-16

### Added

- magic shot: screenshot + annotate (rect, arrow, 10 colors) + palette mode ss ([#56](https://github.com/boringdevtools/magic/pull/56))

## [0.1.18](https://github.com/boringdevtools/magic/compare/v0.1.17...v0.1.18) - 2026-12-16

### Added

- *(palette)* waybar PR indicator always visible, with count and error state ([#55](https://github.com/boringdevtools/magic/pull/55))
- *(palette)* hibernate in the system mode (>z) ([#53](https://github.com/boringdevtools/magic/pull/53))

## [0.1.17](https://github.com/boringdevtools/magic/compare/v0.1.16...v0.1.17) - 2026-12-15

### Added

- *(palette)* >pr approve all from Ctrl+K (alt+a), notify on PRs ready to approve ([#48](https://github.com/boringdevtools/magic/pull/48))

## [0.1.16](https://github.com/boringdevtools/magic/compare/v0.1.15...v0.1.16) - 2026-12-15

### Added

- *(palette)* >pr GitHub mode, >c Claude launcher + claude.toml, >u 429 backoff, config docs ([#46](https://github.com/boringdevtools/magic/pull/46))

## [0.1.15](https://github.com/boringdevtools/magic/compare/v0.1.14...v0.1.15) - 2026-12-15

### Added

- *(palette)* plugin add, usage setup, file search, ee/eee, workspaces, plugin manager, parity fixes ([#44](https://github.com/boringdevtools/magic/pull/44))

## [0.1.14](https://github.com/boringdevtools/magic/compare/v0.1.13...v0.1.14) - 2026-12-15

### Added

- ship magic-palette in the magic release archive ([#42](https://github.com/boringdevtools/magic/pull/42))

## [0.1.13](https://github.com/boringdevtools/magic/compare/v0.1.12...v0.1.13) - 2026-12-15

### Added

- command palette (magic-palette), plugins, kh CLI ([#35](https://github.com/boringdevtools/magic/pull/35))

### Other

- Claude/cool tesla s5kqrl ([#38](https://github.com/boringdevtools/magic/pull/38))

## [0.1.12](https://github.com/boringdevtools/magic/compare/v0.1.11...v0.1.12) - 2026-12-14

### Added

- eee favorites ([#34](https://github.com/boringdevtools/magic/pull/34))
- feat-teach-overlays-guide ([#33](https://github.com/boringdevtools/magic/pull/33))

## [0.1.11](https://github.com/boringdevtools/magic/compare/v0.1.10...v0.1.11) - 2026-12-11

### Added

- feat-magic-teach ([#30](https://github.com/boringdevtools/magic/pull/30))

## [0.1.10](https://github.com/boringdevtools/magic/compare/v0.1.9...v0.1.10) - 2026-12-11

### Added

- feat-ee-bidirectional-sync ([#29](https://github.com/boringdevtools/magic/pull/29))

### Other

- Add `magic slack` command for Slack interaction as user ([#27](https://github.com/boringdevtools/magic/pull/27))

## [0.1.9](https://github.com/boringdevtools/magic/compare/v0.1.8...v0.1.9) - 2026-12-09

### Fixed

- *(eee)* start CLI explorer in the picked repo ([#24](https://github.com/boringdevtools/magic/pull/24))

## [0.1.8](https://github.com/boringdevtools/magic/compare/v0.1.7...v0.1.8) - 2026-12-09

### Other

- Add file manager and CLI explorer modes to `eee` repo picker ([#22](https://github.com/boringdevtools/magic/pull/22))

## [0.1.7](https://github.com/boringdevtools/magic/compare/v0.1.6...v0.1.7) - 2026-12-09

### Other

- Secure key file handling and pending sync reminders ([#20](https://github.com/boringdevtools/magic/pull/20))

## [0.1.6](https://github.com/boringdevtools/magic/compare/v0.1.5...v0.1.6) - 2026-12-08

### Fixed

- ee builds on macOS (no pipe2 there) ([#17](https://github.com/boringdevtools/magic/pull/17))

### Other

- Add backup and sync commands with encrypted archives and file watching ([#18](https://github.com/boringdevtools/magic/pull/18))

## [0.1.5](https://github.com/boringdevtools/magic/compare/v0.1.4...v0.1.5) - 2026-12-08

### Added

- ee-encrypted-secrets-management ([#15](https://github.com/boringdevtools/magic/pull/15))

## [0.1.4](https://github.com/boringdevtools/magic/compare/v0.1.3...v0.1.4) - 2026-12-01

### Fixed

- *(share)* Hyprland control, window-only capture, Alt+C/Alt+M, doctor checks ([#13](https://github.com/boringdevtools/magic/pull/13))

## [0.1.3](https://github.com/boringdevtools/magic/compare/v0.1.2...v0.1.3) - 2026-12-01

### Added

- *(share)* TUI picker, --output and Wayland control for grim shares ([#11](https://github.com/boringdevtools/magic/pull/11))

## [0.1.2](https://github.com/boringdevtools/magic/compare/v0.1.1...v0.1.2) - 2026-12-01

### Added

- share --backend grim --window on Hyprland/sway, --windows lists clients
