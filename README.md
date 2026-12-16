<p align="center">
  <img src="assets/StarCore.png" alt="StarCore" width="360">
</p>

<p align="center">
  <b>A WildStar server emulator core, written in Rust.</b><br>
  <a href="README.fr.md">Version française</a> · <a href="https://discord.gg/MYWSXw3Kef">Join the Discord server</a>
</p>

---

StarCore is a rewrite in Rust of the core of [NexusForever](https://github.com/NexusForever/NexusForever), the WildStar
server emulator written in C#. It targets the **WildStar 1.7.8.16042** client and keeps NexusForever's **MariaDB
schema unchanged**, so that an existing installation (accounts, characters) keeps working and both servers can be
swapped on the same data.

> **Status: early development.** The login servers (STS and Auth), the world server's character screen (realm login,
> character list, creation and deletion, realm list) and the first steps in the world work: a character enters the
> world, moves, sees the other players and the creatures of NexusForever's world database, talks to them (say, yell,
> emote), whispers to other players, talks in chat channels (its own, trade, nexus, its zone's), finds players with
> `/who`, keeps friends, rivals, ignored players and account friends, groups with other players (invites, leader,
> roles, ready checks, markers, the party channel, shared kills), founds and joins guilds, circles, war parties and
> arena teams (invites, ranks, channels, holomark), sends and receives mail with items and credits, types commands in
> the chat, moves, wears, splits and destroys its items (worn items add their stats and show on the character), fights
> the creatures, which attack, chase and hit back, gains experience and levels for them, takes their loot (credits and
> equipment), sells to vendors and buys from them, takes quests from those who give them or from communicator calls,
> does them and hands them in for their rewards, dies and wakes up again, logs out and finds itself back where it
> left. They are checked byte for byte against NexusForever and tested end to end with a headless client, on a real
> MariaDB carrying NexusForever's schema; the world itself has not yet been tried with the real game client.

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
| `crates/starcore-macros` | derive macros generating the bit-level encoding of messages |
| `crates/starcore-data` | readers for the client's game tables (`.tbl`), text tables (`.bin`) and NexusForever's base maps (`.nfmap`) |
| `crates/starcore-database` | NexusForever's auth, character, world, chat, friendship and group databases (sqlx), schema check, in-memory stores |
| `crates/starcore-sts` | STS server (port 6600): SRP6 login, game tokens |
| `crates/starcore-auth` | Auth server (port 23115): game token check, realm hand-off |
| `crates/starcore-world` | World server (port 24000): realm login, character screen, character creation and deletion, realm list; in the world: entry, creatures of the world database, visibility, movement, local chat, chat commands, chat channels and whispers, friends, groups, guilds, inventory and equipment (item stats), spells and combat, creature behaviour, death and resurrection, experience and levels, loot, vendors and currencies, logout and save |
| `crates/starcore-locale` | translations of the server's messages (Fluent): `en-US`, `fr-FR` |
| `crates/starcore-command` | server commands (NexusForever's): RBAC permissions, parameters, help, shutdown, items |
| `crates/starcore-soap` | SOAP remote commands, compatible with TrinityCore's and AzerothCore's `executeCommand` |
| `crates/starcore-server` | the `starcore` executable: configuration, logs, servers, console, account commands |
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

The tests that read a real client's game tables need the extracted data (the folder holding `tbl/`):

```powershell
$env:STARCORE_TEST_DATA = "C:\path\to\Data"
cargo test -p starcore-data -p starcore-world --test client_data -- --include-ignored
```

## Running

Copy `starcore.example.toml` to `starcore.toml`, set the connections to NexusForever's auth, character, world, chat,
friendship and group databases (created and migrated by NexusForever; StarCore checks their migration version but
never changes their schema; without `[database.world]`, `[database.chat]`, `[database.friendship]` or
`[database.group]`, these databases are looked for on the character database's server) and
`data_directory`, the folder of extracted game data. Then:

```powershell
starcore account create player@example.com MyPassword   # --role game-master|administrator
starcore account list
starcore check                                          # databases, schema versions, game tables
starcore run                                            # STS (6600), Auth (23115), World (24000); Ctrl+C stops
                                                        # (and SOAP, 7878, when enabled)
```

The client is pointed at StarCore as at NexusForever (`/auth=` and `/sts=` on its command line). The realm it is sent
to is the first row of the `server` table whose world server answers: StarCore's own, at the row's address and port
(`realm_id` in `[world]`). StarCore and NexusForever's servers cannot listen on the same ports at the same time: stop
those, or disable StarCore's servers you do not want (`enabled = false`).

New characters start where the `character_create` table of the character database says (NexusForever's migrations
fill it). The worlds are peopled from the world database, filled by
[NexusForever.WorldDatabase](https://github.com/NexusForever/NexusForever.WorldDatabase)'s files; StarCore only
reads it. Like NexusForever, StarCore numbers new characters and items after the highest ids it finds at startup, so
it must be the only server creating characters in that database. Custom chat channels (`/join name [password]`) are
kept in NexusForever's chat database, which StarCore reads at startup and writes as players use them, as
NexusForever's chat server does; friends, rivals, ignored players and account friends likewise in its friendship
database; groups in its group database, where a player who leaves the game finds its group again; guilds in its
character database. Unlike NexusForever, an ignored player's whispers fail and its lines do not reach the one ignoring
it, the members of a group who see a creature die share the experience, quest credit and loot of those who fought it,
founding a guild costs its price, and a guild's leader can hand it over. Letters are in the character database too,
written at once with the items and credits they carry; after thirty days, one that still holds something returns to its
sender.

### Commands: console and SOAP

`starcore run` reads commands typed in its window (`help` lists them; NexusForever's `Console` role decides what is
allowed): `account create someone@example.com Password GameMaster`, `account delete …`,
`realm shutdown start 00:05:00`, `realm shutdown cancel`. The language of the answers is set in `[console]`
(`fr-FR`). In the game, a chat line starting with `!` runs a command with the permissions of the player's account
(`!help`), answered in the system channel in the language of `[world]`; there, as on NexusForever,
`!item add <itemId> [quantity] [charges]` puts items in the player's inventory, `!character xp <amount>` grants
experience, `!character level <level>` raises the player to a level, `!currency character add <currencyId>
<amount>` gives currencies (`currency character list` lists them; credits are 1), and `!quest list`, `!quest add
<questId>`, `!quest achieve <questId>`, `!quest achieveobjective <questId> <index>`, `!quest objective <type> <data>
[progress]` and `!quest kill <creatureId> [quantity]` manage the player's quests.

Letters go to any character, in the game or not, from the game, the console and SOAP alike:
`send mail <name> "<subject>" "<text>"`, `send items <name> "<subject>" "<text>" <itemId>[:<quantity>] …` and
`send money <name> "<subject>" "<text>" <credits>` (in copper). A name with a space goes between quotes.

With `[soap] enabled = true`, the same commands are open to other programs the way TrinityCore and AzerothCore open
theirs: SOAP 1.1 over HTTP on port 7878, one operation `executeCommand(command) → result`, HTTP Basic credentials of
an account holding the `Administrator` role (its email and password). Tools written for those servers (account
registration pages, Discord bots, panels) work unchanged, whether they use the `urn:TC` or `urn:AC` namespace. A
command that fails is answered with a SOAP fault carrying its output; `Accept-Language: fr` gets the output in
French. From PowerShell:

```powershell
$body = '<?xml version="1.0"?><SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/" xmlns:ns1="urn:TC"><SOAP-ENV:Body><ns1:executeCommand><command>help</command></ns1:executeCommand></SOAP-ENV:Body></SOAP-ENV:Envelope>'
$credentials = Get-Credential   # an Administrator account's email and password
Invoke-WebRequest -Uri http://127.0.0.1:7878/ -Method Post -Body $body -ContentType 'text/xml' -Credential $credentials
```

(PowerShell 7 also needs `-AllowUnencryptedAuthentication` for plain HTTP.) Plain HTTP shows the password to the
network: keep SOAP on `127.0.0.1`, or behind a TLS proxy; `allowed_ips` limits the clients.

## Game data

StarCore needs data extracted from a WildStar client you own (game tables, maps), produced by NexusForever's
MapGenerator: the world server reads the game tables in `<data_directory>/tbl` and the base maps in
`<data_directory>/map` (for the zone a character is saved in). **This data is never distributed with StarCore** and
must never be committed to this repository.

## Licence and credits

StarCore is a port of NexusForever, so it is a derivative work of it and is distributed under the same licence, the
**GNU Affero General Public License v3.0** ([`LICENSE`](LICENSE), SPDX `AGPL-3.0-only`). In short: you may use, modify
and share it, but any modified version you distribute, **or make available to players over a network**, must come
with its source code under the same licence.

Most of what StarCore knows about the WildStar protocol and game comes from the NexusForever project and its
contributors; their work is gratefully acknowledged.

WildStar is a trademark of NCSOFT Corporation. StarCore is a fan project, not affiliated with or endorsed by NCSOFT or
Carbine Studios.
