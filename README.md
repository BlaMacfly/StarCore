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

> **Status: early development.** The cryptography is ported and checked byte for byte against NexusForever; the login
> servers (STS and Auth) are the first milestone. StarCore cannot run the game world yet: use NexusForever for that.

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
| `crates/…` | further crates are added phase by phase (database, STS, Auth, World…) |
| `tools/reference-vectors` | C# program recording NexusForever's exact outputs |
| `vectors/` | the recorded reference vectors |
| `docs/` | analysis, roadmap, protocol and testing notes |

## Building

Requires a recent stable Rust toolchain (edition 2024).

```powershell
cargo build --release
cargo test
```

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
