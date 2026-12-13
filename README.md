<p align="center">
  <img src="assets/StarCore.png" alt="StarCore" width="360">
</p>

<p align="center">
  <b>A WildStar server emulator core, written in Rust.</b><br>
  <a href="README.fr.md">Version française</a>
</p>

---

StarCore is a rewrite in Rust of the core of [NexusForever](https://github.com/NexusForever/NexusForever), the WildStar
server emulator written in C#. It targets the **WildStar 1.7.8.16042** client and keeps NexusForever's **MariaDB
schema unchanged**, so that an existing installation (accounts, characters) keeps working and both servers can be
swapped on the same data.

> **Status: early development.** The login servers (STS and Auth) work: they are checked byte for byte against
> NexusForever and tested end to end with a headless client, on a real MariaDB carrying NexusForever's schema. They
> have not yet been tried with the real game client. StarCore cannot run the game world yet: use NexusForever's
> WorldServer for that.

## Goals

- **One executable**, one configuration file, no message broker: STS, Auth and World run as modules of a single
  `starcore` process (each can be disabled, for instance to run next to NexusForever's own services).
- **Compatible with NexusForever's data**: same databases, same account format, same extracted game data
  (`.tbl`, `.bin`, `.nfmap`).
- **Bit-exact protocol**: every primitive and packet is checked against outputs recorded from NexusForever's compiled
  assemblies (see [`tools/reference-vectors`](tools/reference-vectors)).
- **Translated server messages**: English first, then French, German and Chinese, chosen from the client's language.

The plan, phase by phase, is in [`docs/roadmap.md`](docs/roadmap.md); the study of NexusForever it builds on is in
[`docs/architecture-analysis.md`](docs/architecture-analysis.md).

## Layout

| Path | Content |
|---|---|
| `crates/starcore-crypto` | SRP6 (server and client side), RC4, PacketCrypt |
| `crates/starcore-protocol` | bit stream, frames, opcodes, messages |
| `crates/starcore-database` | NexusForever's auth database (sqlx), schema check, in-memory store for tests |
| `crates/starcore-sts` | STS server (port 6600): SRP6 login, game tokens |
| `crates/starcore-auth` | Auth server (port 23115): game token check, realm hand-off |
| `crates/starcore-server` | the `starcore` executable: configuration, logs, servers, account commands |
| `crates/starcore-testkit` | headless client and disposable MariaDB for integration tests |
| `starcore.example.toml` | configuration template |
| `tools/reference-vectors` | C# program recording NexusForever's exact outputs |
| `vectors/` | the recorded reference vectors |
| `docs/` | analysis, roadmap, protocol and testing notes |

## Building

Requires a recent stable Rust toolchain (edition 2024).

```powershell
cargo build --release
cargo test
```

The database integration test runs on a throwaway MariaDB (fresh data directory, ephemeral port). Point it at a
folder of MariaDB binaries (`mariadbd`, `mariadb-install-db`, `mariadb`); a relative path starts at the repository
root:

```powershell
$env:STARCORE_TEST_MARIADB_BIN = "C:\path\to\mariadb\bin"
cargo test -p starcore-testkit --test mariadb -- --include-ignored
```

## Running

Copy `starcore.example.toml` to `starcore.toml` and set the connection to NexusForever's auth database (created and
migrated by NexusForever; StarCore checks its migration version but never changes its schema). Then:

```powershell
starcore account create player@example.com MyPassword   # --role game-master|administrator
starcore account list
starcore check                                          # database connection and schema version
starcore run                                            # STS (6600) and Auth (23115); Ctrl+C stops
```

The client is pointed at StarCore as at NexusForever (`/auth=` and `/sts=` on its command line). The realm it is sent
to is the first row of the `server` table whose world server answers: NexusForever's WorldServer for now. StarCore and
NexusForever's own STS and Auth servers cannot listen on the same ports at the same time: stop those, or disable one of
StarCore's servers (`enabled = false`).

## Game data

StarCore needs data extracted from a WildStar client you own (game tables, maps), produced by NexusForever's
MapGenerator. **This data is never distributed with StarCore** and must never be committed to this repository.

## Licence and credits

StarCore is a port of NexusForever, so it is a derivative work of it and is distributed under the same licence, the
**GNU Affero General Public License v3.0** ([`LICENSE`](LICENSE), SPDX `AGPL-3.0-only`). In short: you may use, modify
and share it, but any modified version you distribute, **or make available to players over a network**, must come
with its source code under the same licence.

Most of what StarCore knows about the WildStar protocol and game comes from the NexusForever project and its
contributors; their work is gratefully acknowledged.

WildStar is a trademark of NCSOFT Corporation. StarCore is a fan project, not affiliated with or endorsed by NCSOFT or
Carbine Studios.
