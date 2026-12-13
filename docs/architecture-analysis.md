# NexusForever architecture analysis

This document describes the C# WildStar server emulator **NexusForever** as StarCore found it, so that the Rust port can
be planned against facts rather than guesses. It was written from the sources, read only, at:

| Reference | Location | Version |
|---|---|---|
| NexusForever | `nexusforever/NexusForever` (sibling of this repository, in the StarHome tree) | branch `game_rework`, commit `65773cff` (2026-12-04), plus StarHome's two patches |
| World database | `nexusforever/worlddb` (NexusForever.WorldDatabase) | commit `1873ef8` |
| Client | WildStar 1.7.8.**16042** | French data only (`ClientDataFR`) |

Paths below are relative to `nexusforever/NexusForever/Source` unless written in full. "NF" stands for NexusForever.

## 1. Size and shape

About **247,000 lines of C#** in 45 projects (.NET 11). The weight is very uneven:

| Project | `.cs` files | Role |
|---|---:|---|
| `NexusForever.Network.World` | 1,193 | world packet models (client and server messages) |
| `NexusForever.Game` | 466 | game logic (entities, maps, spells, quests, housing, guilds…) |
| `NexusForever.GameTable` | 432 | `.tbl` readers, mostly one record type per table |
| `NexusForever.Game.Abstract` | 374 | interfaces of the game layer |
| `NexusForever.WorldServer` | 314 | world host, packet handlers, GM commands, web console |
| `NexusForever.Game.Static` | 278 | enums and constants |
| `NexusForever.Network.Internal` | 182 | inter-service messages (Rebus) |
| `NexusForever.Script*` | ~170 | content scripts (instances, zones, events) |
| `NexusForever.Database.*` | ~330 | EF Core contexts, models and migrations (7 databases) |
| `NexusForever.Server.{Character,ChatServer,Friendship,GroupServer}` | 216 | dedicated social services |
| Network, Sts, Auth, Cryptography, IO, Shared, StsServer, AuthServer | ~260 | network layer, authentication, file formats |

The whole authentication path (network layer, cryptography, STS, Auth) is under 7,000 lines; the world server and the
game layer are where the effort lies.

## 2. Processes and how they talk

The `game_rework` branch splits the server into **9 services plus a migration tool**:

| Service | Listens on | Databases | Purpose |
|---|---|---|---|
| StsServer | TCP **6600** (STS protocol) | auth | login: SRP6, game token |
| AuthServer | TCP **23115** (game protocol) | auth | game token → realm address + session key |
| WorldServer | TCP **24000** (game protocol), HTTP **5000** (web console, WebSocket `/ws/commands`, no authentication) | auth, character, world | the game itself: characters, maps, entities, local chat, guilds, housing… |
| Server.Character | bus only | query | read model for *Who* and player info |
| Server.ChatServer | bus only | chat | chat channels (party, guild, trade, nexus…), whispers, profanity filter |
| Server.Friendship | bus only | friendship | friends, account friends, invites |
| Server.GroupServer | bus only | group | groups, raids, ready checks, markers |
| API.Account | HTTP **4001** | auth | `GET /account/{id|email}` (read only) |
| API.Character | HTTP **4000** | auth + one character DB per realm | `GET /character/{realm}/{id|name}` (read only) |
| Aspire.Database.Migrations | one-shot | all 7 | EF migrations, seed account, world SQL files |

Three channels connect them:

1. **The auth database.** The whole login handoff goes through the `account` table: STS writes `gameToken`, Auth
   checks it and writes `sessionKey`, World checks that. No message is exchanged. Realms are rows of the `server` table;
   AuthServer considers a realm online when a TCP connect to its `host:port` succeeds (polled every 15 s, so no realm is
   offered during the first ~15 s after start).
2. **Rebus publish/subscribe** (`Network.Internal`, 120 message types). RabbitMQ or Azure Service Bus upstream; StarHome's
   patch 0001 adds a file-system transport. Everything is `Publish`: "requests" are message pairs carrying the
   requester's `Identity {CharacterId, RealmId}`, and every world server receives every reply and drops those for
   players it does not host. Chat, Friendship and Group publish through a database **outbox** polled every second
   (Quartz), with a fast path for urgent chat acknowledgements.
3. **Two read-only HTTP APIs**, used only by the dedicated services to fill their local caches of accounts and
   characters. STS, Auth and World never call them.

What lives where matters for a port: **character list, creation, selection, say/yell/emote chat, guilds, housing and
matching stay in WorldServer**; only channel chat, whispers, friends, groups and *Who* were moved out.

Threading (all services): one "world thread" (`Shared/WorldManager.cs`) calls `Update(lastTick)` in a loop with
`Thread.Sleep(1)`; sockets are read on I/O callbacks into concurrent queues that the world thread drains. Database work
is asynchronous and its continuation is marshalled back to the world thread through a per-session `EventQueue`.
WorldServer updates its maps in parallel (`Task.Run` per map) unless `Realm:Map:SynchronousUpdate` is set, and Rebus
handlers run on their own threads, touching game state through concurrent collections and `SynchroniseAsync` queues.

The multi-realm design is built in: an `Identity` is `(characterId, realmId)`, each WorldServer process is one realm,
and each realm may have its own character database.

## 3. Network protocol

### 3.1 STS (port 6600)

An HTTP-like text protocol (`StsServer/Network`):

```
POST /Auth/LoginStart STS/1.0\r\n      request line: method, URI, protocol
l:123\r\n                               body length in bytes (mandatory)
s:1\r\n                                 sequence number
\r\n
<Request><LoginName>…</LoginName></Request>
```

Replies are `STS/1.0 200  OK` (NF writes **two spaces** before the status text), headers `l:<length>` and
`s:<sequence>R`, a blank line, then an XML body written by .NET's `XmlWriter` (no declaration, one element per line)
followed by `\n`. Errors are `400  Bad Request` with `<Error code="3002" server="0" module="0" line="0" text="0" />`
(3002 = invalid account name or password).

| URI | Handling |
|---|---|
| `/Sts/Connect` | marks the session connected, no reply |
| `/Sts/Ping` | heartbeat (sessions are dropped after 300 s of silence) |
| `/Auth/LoginStart` | looks up `account` by `LoginName`, replies `KeyData` = base64(`i32 len, salt, i32 len, B`) |
| `/Auth/KeyData` | request `KeyData` = base64(`i32 len, A, i32 len, M1`); verifies M1, replies base64(`i32 len, M2`), then **RC4** |
| `/Auth/LoginFinish` | fixed reply (`LocationId`, `UserId`, `UserCenter`, `UserName`, `AccessMask=1`) |
| `/Auth/RequestGameToken` | new GUID: stores `hex(guid.ToByteArray())` in `account.gameToken`, replies `guid.ToString()` |
| `/GameAccount/ListMyAccounts` | fixed placeholder reply |

RC4 (`Arc4Provider`) is keyed with the SRP6 session key K. Incoming data is decrypted as soon as `/Auth/KeyData` is
processed; outgoing data switches to RC4 **after** the `/Auth/KeyData` reply has been sent in clear.

### 3.2 Game protocol (Auth 23115 and World 24000)

- **Framing**: `u32 size` (little-endian, includes the 4 bytes of the size itself and the opcode), `u16 opcode`, payload.
  NF truncates the server frame size to 16 bits (`ServerGamePacket`), so it never sends payloads above ~64 KiB.
- **Bit stream**: every payload is a continuous LSB-first bit stream (`GamePacketReader/Writer`). Integers of any width
  (e.g. 5, 13, 21 bits) are written least significant bit first; byte arrays are not realigned. Strings: `String`
  (1 bit "extended" + 7 or 15-bit length + ASCII), `WideString` (same, length in UTF-16 units), `WideStringFixed`
  (u16 length including the terminating NUL, then UTF-16LE). Floats can be "packed" into 16-bit halves.
  `FlushBits` pads the last byte at the end of each message.
- **Encryption** (`PacketCrypt`): a 128-byte key and a 64-bit chaining value derived from a 64-bit key integer with
  multiply-add steps. Every packet is processed independently (no state across packets). The key integer is
  `f(build 16042, 0x097998A0)` on a fresh connection, then `f(session key)` on the world server once
  `ClientHelloRealm` is accepted. Encrypted messages travel inside wrapper messages: the client sends
  `ClientEncrypted (0x0244)` = `u32 length+4, ciphertext`, where the ciphertext decrypts to `u16 opcode + payload`;
  the server answers with `ServerAuthEncrypted (0x0076)` on the auth server and `ServerRealmEncrypted (0x03DC)` on the
  world server. `ClientPacked (0x025C)` carries an unencrypted inner packet.
- **Opcodes**: one enum, `Network/Message/GameMessageOpcode.cs` (~960 entries). Messages are classes with
  `[Message(opcode)]` and hand-written `Read`/`Write` methods; handlers are classes implementing
  `IMessageHandler<TSession, TMessage>`, discovered by reflection and resolved through dependency injection.

### 3.3 Cryptography summary (`NexusForever.Cryptography`)

| Primitive | Used for | Notes for the port |
|---|---|---|
| SRP6 (`Srp6Provider`) | STS login | g = 2, 1024-bit N (little-endian constant). Big integers are serialised as .NET `BigInteger.ToByteArray(isUnsigned: true)`: minimal little-endian. Hash = SHA-256 over each integer padded to a multiple of 4 bytes, with 4-byte groups reversed for most uses. The session key comes from a quirky variable-length SHA_Interleave whose input length depends on where the first zero byte of the secret is. The verifier is stored with the *signed* encoding (possible trailing `00`). |
| RC4 (`Arc4Provider`) | STS stream after login | textbook RC4 |
| `PacketCrypt` | auth and world packets | custom, stateless per packet |

All three are reproduced bit for bit by StarCore and checked against vectors produced by the C# assemblies (see
`tools/reference-vectors`).

## 4. Authentication flow end to end

```
Client                     STS 6600                  Auth 23115                 World 24000
  │ /Sts/Connect ────────────▶│                          │                          │
  │ /Auth/LoginStart(email) ─▶│ account.s, account.v     │                          │
  │ ◀──────────── salt, B     │                          │                          │
  │ /Auth/KeyData(A, M1) ────▶│ verify M1                │                          │
  │ ◀──────────── M2          │ → RC4 on both directions │                          │
  │ /Auth/LoginFinish ───────▶│                          │                          │
  │ /Auth/RequestGameToken ──▶│ account.gameToken = hex  │                          │
  │ ◀──────────── GUID        │                          │                          │
  │                                                      │                          │
  │ ◀──────────────────────────────── ServerHello (clear, build 16042) │            │
  │ ClientEncrypted{ClientHelloAuth(build, email, GUID, language, hardware…)} ─────▶│
  │                              check build, (email, gameToken), suspensions,      │
  │                              pick first online realm, account.sessionKey = hex  │
  │ ◀── ServerAuthEncrypted{ServerAuthAccepted, ServerRealmMessages, ServerRealmInfo(ip, port, session key, name)}
  │                                                                                 │
  │ ◀────────────────────────────────────────────────────────── ServerHello         │
  │ ClientEncrypted{ClientHelloRealm(accountId, session key, email)} ──────────────▶│
  │                                         (email, sessionKey) → re-key PacketCrypt│
  │ … character list, creation, selection, world entry (section 6)                  │
```

Facts worth keeping in mind:

- Accounts are looked up by email with an exact `=` comparison; case-insensitivity comes from the database collation
  (`utf8mb4_general_ci` in StarHome). The SRP6 identity used in M1 is the login name **as typed**, while the verifier is
  computed from the lower-cased email.
- Game tokens and session keys never expire and are never cleared; they stay valid until overwritten.
- Suspensions: any `account_suspension` row with a NULL `endTime` is a permanent ban; otherwise the latest `endTime`
  is compared with the server's **local** time.
- The client language (`ClientHelloAuth.Language`: English 1, German 2, French 3, Chinese 5) is known from the auth
  exchange, which is where StarCore's per-session translations can hook in.
- The client's command line names only the STS and Auth **hosts** (`/auth`, `/authNc`); their ports are the client's
  defaults, 6600 and 23115. The world address and port, on the other hand, are data (`server` table) sent in
  `ServerRealmInfo`.

## 5. Databases

Seven MariaDB/MySQL databases, created and migrated by **EF Core** (Pomelo-compatible provider):

| Database (default name) | Migrations | Latest migration | Main content |
|---|---:|---|---|
| `nexus_forever_auth` | 23 | `20241129224234_AccountExternalReferenceMultiple` | `account` (+ currency, entitlement, keybinding, unlocks, permission, role, suspension, external reference), `permission` (128 seeded), `role` (5 seeded), `role_permission`, `server`, `server_message` |
| `nexus_forever_character` | 18 | `20260726061619_StatData` | `character` and ~25 child tables, `item`, mail, guilds, housing (`residence*`), seeds `character_create` (24 start positions), `property_base` |
| `nexus_forever_world` | 9 | `20261006101007_LootTableGenerationUpdates` | `entity` spawns and side tables (stats, spline, event, emote, vendor), loot, `map_entrance`, `tutorial`, `disable`, store, `version` (applied world SQL files) |
| `nexus_forever_chat` | 1 | `20250804092512_HelloWorld` | channels, members, local character copy, outbox |
| `nexus_forever_friendship` | 1 | `20260508031521_HelloWorld` | friends, invites, local account/character copies, outbox |
| `nexus_forever_group` | 1 | `20250713123550_HelloWorld` | groups, members, invites, markers, outbox |
| `nexus_forever_query` | 1 | `20260516075523_HelloWorld` | *Who* projection |

Formats that StarCore must reproduce exactly:

- `account.s`: 16 random bytes, upper-case hex. `account.v`: verifier, signed little-endian encoding, upper-case hex
  (up to 258 characters). `account.gameToken` and `account.sessionKey`: 16 bytes, upper-case hex.
- `account.email` has no unique index; uniqueness is enforced by code.
- `character.id`, `item.id` and other ids are **not** auto-increment: NF seeds in-memory counters with `MAX(id)+1` at
  startup. Two servers writing the same character database at the same time would collide.
- Deleting a character is a soft delete (`deleteTime`, `originalName = name`, `name = NULL`).
- The displayed level comes from `character_stats` (Level stat), not from `character.level`.
- Timestamps mix UTC (written by code) and `current_timestamp()` defaults; suspension checks use local time.

Migrations: WorldServer migrates auth, character and world at startup; the Aspire tool migrates all seven and applies
the world SQL files (tracked in `version` by file name and SHA-256). Each database has the default
`__EFMigrationsHistory` table. **The C# migrations own the schema**: a compatible server must not write to that table
and should only check, read-only, that the expected latest migration is present.

World SQL files: 33 files, 28 of which apply on `game_rework`; 5 (New Player Experience, Evil from the Ether,
Protostar Supermall, Shades Eve, Winterfest) need tables and columns that only exist on the
`expedition-evil-from-the-ether` branch.

## 6. World server and game layer

### 6.1 Messages and dispatch

- `Network.World` holds **933 message classes** (315 client, 616 server, 2 bidirectional) in ~40 topic folders (Guild 69,
  PlayerPath 62, Spell 55, Housing 52, Friendship 49, Item 43…), plus 30 entity-command models, 37 entity models (one
  per entity type) and 36 combat-log structures. No opcode is used twice.
- WorldServer has **164 handlers** in 26 folders. Each packet is handled on the world thread; any received packet
  resets the 300 s heartbeat (NF notes that `ClientPing` does not work).
- Entity creation (`ServerEntityCreate`) is the most intricate structure: guid, 6-bit entity type, type-specific model,
  stats (5-bit count), commands, properties (8-bit count, base and current value), visible items, spell init,
  14-bit factions, 17-bit display info, 15-bit outfit info… Entity commands (`ClientEntityCommand` /
  `ServerEntityCommand`) carry movement: position, rotation, velocity, splines, each as a 5-bit command id plus model.

### 6.2 World entry, packet by packet

1. Accept → `ServerHello` (16042, realm id, `ConnectionType` 11), wrapped in `ServerRealmEncrypted`.
2. `ClientHelloRealm (0x058F)` → account by `(email, sessionKey)`, packet key switched to the session key.
3. `ClientCharacterList (0x07E0)` → login queue (`ServerQueueStatus` when `MaxPlayers` is reached), then
   `ServerAccountCurrencies`, `ServerGenericUnlockAccountList`, `ServerAccountEntitlements`, `ServerAccountTier`,
   `ServerMaxCharacterLevelAchieved`, **`ServerCharacterList (0x0117)`**. Realm list and realm switch are here too.
4. `ClientCharacterCreate (0x025B)` → name filter, uniqueness, `CharacterCreation` table, customisation, starting
   location, level-1 spells and action set, starting items, base stats → `ServerCharacterCreate`.
5. `ClientCharacterDelete (0x0352)` → soft delete → `ServerCharacterDeleteResult`.
6. `ClientCharacterSelect (0x07DD)` → `Player` built with ~20 per-character managers, queued for its map.
7. Next tick: the map adds the player (per-map guid) → **`ServerChangeWorld (0x00AD)`** (the client starts loading the
   map), `ServerEntityCreate` for every visible entity, `ServerPlayerChanged` ("this guid is you"), then about twenty
   state packets (time of day, instance settings, movement control, **`ServerPlayerCreate`** with inventory, money, XP,
   reputations…, spells, action sets, quests, achievements, mail…). Which of them the client strictly needs to leave
   the loading screen is not documented anywhere: it will be established by testing.
8. `ClientEnteredWorld (0x00F2)` → `ServerPlayerEnteredWorld`; the player is in the world.
9. In the world: movement is `ClientEntityCommand (0x0637)` relayed as `ServerEntityCommand (0x0638)` to the players who
   see the entity; chat is `ClientChat (0x01C3)` (a `!` prefix is a GM command), say/yell/emote answered locally with
   `ServerChat` within 155 m, other channels forwarded to ChatServer.

### 6.3 Game layer

`NexusForever.Game` is ~49,000 lines (plus 9,600 of interfaces and 5,500 of enums):

| Subsystem | Lines | Subsystem | Lines |
|---|---:|---|---:|
| Entity (incl. movement 5.1k, Player 1.5k, inventory, quests, mail, spells managers) | 19.0k | Matching / PvP | 3.8k |
| Map (base maps, grids, cells, instances, residences) | 3.6k | Guild | 3.5k |
| Spell | 2.4k | Public events | 2.0k |
| Housing | 1.9k | Loot | 1.5k |
| Cinematics | 1.4k | Account (currency, costumes, entitlements, unlocks) | 1.1k |
| Quest | 1.1k | Chat | 0.9k |
| Prerequisites, combat, achievements, options, mail, RBAC, storefront, reputation | 0.4k–0.8k each | | |

- **Maps**: a world is 128×128 grids of 512 units, each grid 16×16 cells of 32 units. One base map per world, plus
  instances. Adds, removals and moves are queued and applied per tick (at most 100 per tick); grids activate lazily
  around players and unload after a timeout; spawns are read from the world database when a grid activates. Vision
  range is 128 units (unlimited in instances); visibility is a diff of grid searches.
- **Tick**: one world thread, "as fast as possible" with a 1 ms sleep (not a fixed rate). Order: network → maps →
  global managers (buyback, quests, guilds, residences, login queue, matching, scripts, shutdown) → console commands.
  Maps run in parallel on the thread pool unless configured otherwise.
- **Scripts**: C# assemblies loaded at startup (or compiled with Roslyn and hot-reloaded), attached by owner id
  (world, creature, quest, spell, public event). Content is thin: Script.Main and Script.Instance hold most of it.
- **GM commands**: ~3,300 lines, reachable from chat (`!`), the console and the WebSocket console.

## 7. Game data files

StarCore reads the files that StarHome already extracted from the client (`Server/Data/tbl`, `Server/Data/map`); they
are never redistributed.

### 7.1 Game tables (`.tbl`, 384 files)

Little-endian. A 96-byte header (`"DTBL"` signature, version, record size, field count and offset, record count,
total record size, record offset, max id, lookup offset), 24-byte field descriptors (only the data type is used:
u32 = 3, f32 = 4, bool-as-u32 = 11, u64 = 20, string = 130), fixed-size records, then a block of NUL-terminated UTF-16
strings. A string field is stored as two u32 whose larger value, minus the size of the records, is the offset in the
string block (with an alignment quirk: 4 extra bytes are skipped when the first half is 0 and the next field is not a
string). The first column is the id; NF builds a dense `id → row` array and ignores the file's own lookup table.

NF declares 377 tables but loads only the **130 tagged `[GameData]`** at startup (in parallel, ~12 s on StarHome's
machine); the others are never loaded. There is no lazy loading.

### 7.2 Text tables (`.bin`)

A 96-byte header (`"XETL"`, version, language, names, record count and offset, string table length and offset), records
`{u32 id, u32 offset}` sorted by id, and NUL-terminated UTF-16 strings. NF binds `en-US.bin`, `de-DE.bin` and
`fr-FR.bin` (Chinese is not supported, `GetTextTable(Chinese)` throws). StarHome's patch 0002 makes `fr-FR.bin` stand in
for the missing English and German tables. These texts are the game's own (zone names, creature names…) and are used
by searches and GM commands; they are distinct from the server's own messages, which StarCore will translate itself.

### 7.3 Maps (`.nfmap`, 115 files, 3.4 GB)

Produced by NF's MapGenerator from the client's `.area` files. Little-endian: `"NFMP"`, version 4, build 16042, the
asset name (.NET length-prefixed string), then grids `{x, y, cells}` and cells `{x, y, flags}` with optional sections:
4 zone ids, a 17×17 half-float height map, a 64×64 zone-bound mask. The server uses them for terrain height and zone
detection. NF reads a whole map file when the map is first created. Two lookups in NF's reader look inconsistent
(grid key order, height flag check) and will be verified against real files.

The client archives themselves (`.index` / `.archive`) are read by an external NuGet package (`Nexus.Archive`), not by
NF; StarCore keeps using the extracted files.

## 8. Consequences for StarCore

See [`roadmap.md`](roadmap.md) for the decisions. In short:

- The authentication chain is small, self-contained and fully specified: it is the natural first milestone, and it can
  be validated with the real client **in front of NF's own WorldServer**, because the services only share the database.
- The world server is the bulk of the work, and its packet definitions (1,193 files) call for a declarative message
  format (derive macro) rather than hand-written readers and writers.
- Running one process removes Rebus, the outboxes, the HTTP APIs, the per-service caches and the realm TCP ping, but the
  wire behaviour the client sees (ordering of acknowledgements, for instance) must be preserved.
- The database schema stays NF's, unchanged, so that StarCore and NF (and the StarHome launcher's account tools) can be
  swapped on the same data.
