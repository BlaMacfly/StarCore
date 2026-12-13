# StarCore — session instructions

StarCore is a Rust rewrite of the core of the WildStar server emulator NexusForever (NF).
Repository: https://github.com/BlaMacfly/StarCore (public). Licence: AGPL-3.0-only (derivative work of NF).

## Languages
- **Talk to the user in French.**
- Project language is **English**: code, comments, docs, log messages, commit messages.
- French is the secondary language: `README.fr.md` (keep it in step with `README.md`) and the server message
  translations (Fluent, `en-US` → `fr-FR` → `de-DE`, `zh-CN`).

## Read first
1. `docs/roadmap.md` — approved decisions (single executable, Tokio, sqlx on NF's schema, Fluent) and phases.
2. `docs/architecture-analysis.md` — how NF works: services, protocol, authentication, databases, data files.

## Surroundings (read only)
StarCore lives inside the StarHome tree (`..` = `H:\Wilds Star`), which belongs to another project:
- `../nexusforever/NexusForever`: NF sources, branch `game_rework`, commit 65773cff, plus StarHome's patches
  (`../Build/nexusforever-patches`). The reference for every behaviour to port. **Never modify, never build there.**
- `../Server/bin/<Service>`: NF as published by StarHome. Its DLLs feed `tools/reference-vectors`.
- `../Server/Data/{tbl,map}`: game data extracted from the client; `../WildStar`: the client (1.7.8.16042, French only).
- Never modify anything outside `StarCore/`.

## Rules
- **Game data is never committed or redistributed** (`.tbl`, `.bin` language tables, `.nfmap`, client archives).
- **Database**: the schema is NF's and is owned by NF's EF migrations. Never write to `__EFMigrationsHistory`, never
  alter NF tables. Never connect to StarHome's MariaDB (port 3317, `../UserData`) and never read or print
  `../UserData/db-credentials.json`. Tests that need a database use a disposable MariaDB instance on another port:
  `starcore-testkit`'s `DisposableMariaDb` (set `STARCORE_TEST_MARIADB_BIN=../Server/Database/mariadb/bin`, then
  `cargo test -p starcore-testkit --test mariadb -- --include-ignored`).
- **Game data in tests**: tests reading the real client's tables are `#[ignore]`d and need `STARCORE_TEST_DATA=../Server/Data`
  (`cargo test -p starcore-data -p starcore-world --test client_data -- --include-ignored`). They never copy or print
  the data.
- **Ports**: StarHome runs MariaDB 3317, STS 6600, Auth 23115, World 24000, console 5000, APIs 4000/4001. While the
  StarHome launcher is open (`../UserData/.launcher.lock`), never bind those ports nor start/stop its services.
  Automated tests bind `127.0.0.1:0`.
- **Bit-exact with NF**: protocol and crypto changes are checked against `vectors/nexusforever-16042.json`. To add
  vectors, extend `tools/reference-vectors` (it references NF's compiled DLLs read-only) and regenerate.
- Reproduce NF's quirks the client depends on, and document them in code comments.
- Before committing: `cargo fmt --all`, `cargo clippy --workspace --all-targets` (no warnings), `cargo test --workspace`.
- PowerShell scripts: UTF-8 with BOM, no hard-coded absolute paths.
- Git identity is set at repository level (copied from StarHome). **Ask the user before any push** (public repository).

## Build
Rust stable via rustup: add `$env:USERPROFILE\.cargo\bin` to `PATH` in each shell. `cargo build --release` produces
`target/release/starcore.exe`.
