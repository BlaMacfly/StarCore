# StarCore roadmap

StarCore is a Rust rewrite of the core of NexusForever (NF), the WildStar server emulator. This document records the
design decisions and the order of work. The facts it relies on are in [`architecture-analysis.md`](architecture-analysis.md).

Status: **approved by the project owner on 2026-12-13** (single executable, sqlx, Fluent, first milestone STS + Auth).

## 1. Goals and non-goals

Goals:

- Serve the WildStar **1.7.8.16042** client, the only build NF supports.
- Stay **compatible with NF's MariaDB schema**: an existing installation (accounts, characters) keeps working, and NF
  services and StarCore services can be swapped on the same data during the transition.
- Read the game data NF's tools already extract (`.tbl`, `.bin`, `.nfmap`); never redistribute them.
- English first (code, docs, logs, commits); server messages translated through an i18n layer: English, then French,
  then German and Chinese (the languages of NF's `Language` enum).
- Simple to run for a personal server: one executable, one configuration file, no message broker.

Non-goals (for now):

- Other client builds, retail-scale clustering, the Aspire tooling, the read-only HTTP APIs.
- Extracting data from the client archives (NF's MapGenerator stays the extraction tool).
- Owning the database schema: NF's EF Core migrations keep that role (see 3.4).

## 2. Strategy: replace one service at a time

NF's services share state only through the database and the Rebus bus, and the login chain (STS → Auth → World) goes
through the `account` table alone. StarCore therefore replaces NF from the front, one service at a time, each step being
checked with the real client against the rest of NF:

1. StarCore STS + Auth, NF WorldServer and social services behind them.
2. StarCore World for the pregame (character list, creation, selection), NF still available for comparison.
3. StarCore World in the game world; NF's social services are then folded into StarCore.

At every step the database stays NF's, so going back to NF is always possible.

## 3. Design decisions

### 3.1 Process model — one executable, services as modules

A single `starcore` binary hosts the services as independent modules (STS, Auth, World, later chat/friends/groups), each
of which can be enabled or disabled in the configuration. In one process:

- the Rebus bus, the outbox tables, the HTTP APIs, the per-service caches and the realm TCP ping disappear: modules
  call each other directly or through in-process channels;
- STS, Auth and World can still run in separate processes (or next to NF's), because their handoff goes through the
  database exactly as in NF.

One realm per process. The multi-realm data model (`Identity = (characterId, realmId)`, `server` table) is kept.

### 3.2 Async runtime and concurrency — Tokio, one owner per state

- **Tokio** (multi-threaded) for sockets, timers and database access.
- Each connection is a task that decodes frames, decrypts, and forwards typed messages; outgoing messages go back
  through a per-session channel. No socket is ever written from game code.
- The game world is owned by a **world loop** (a dedicated task running at a fixed tick), which receives session
  messages through channels and owns all game state, so game code needs no locks. Maps can later be split across
  several loops if one is not enough; a personal server is unlikely to need it.
- Database work never blocks the world loop: it runs on Tokio and posts its result back as a message, which is the
  Rust equivalent of NF's per-session `EventQueue`.

### 3.3 Workspace layout

```
StarCore/
├── crates/
│   ├── starcore-crypto     SRP6, RC4, PacketCrypt (bit-exact with NF)
│   ├── starcore-protocol   bit stream, frame codec, opcodes, message traits, auth/world messages
│   ├── starcore-database   MariaDB access to NF's schema (auth, then character and world), schema check
│   ├── starcore-i18n       (phase 3) translations of server messages (Fluent), language from the client
│   ├── starcore-sts        STS server (port 6600)
│   ├── starcore-auth       Auth server (port 23115)
│   ├── starcore-server     the `starcore` binary: configuration, logging, services, account commands
│   ├── starcore-testkit    headless client for integration tests (STS + Auth + World handshakes)
│   ├── starcore-data       (phase 2) .tbl, .bin, .nfmap readers
│   ├── starcore-world      (phase 2) world server
│   └── starcore-macros     (phase 2) derive macro for message definitions
├── tools/reference-vectors C# program that records NF's exact outputs (crypto, packets, STS replies)
├── docs/                   analysis, roadmap, protocol notes, testing procedures
└── assets/                 logo
```

Crates are added when their phase starts, not before.

### 3.4 Database — sqlx, NF's schema unchanged

- **sqlx** (MySQL driver, pure Rust, works with MariaDB) with runtime-checked queries, so building StarCore never
  needs a database. Connection settings follow NF's: one connection string per database
  (`nexus_forever_auth`, `nexus_forever_character`, `nexus_forever_world`…).
- **The schema stays NF's and is owned by NF's EF migrations.** StarCore never writes to `__EFMigrationsHistory` and,
  at startup, checks read-only that each database has the expected latest migration; on mismatch it refuses to start
  with a clear message. If StarCore ever needs its own tables, they go to a separate database.
- Formats are reproduced exactly: upper-case hex salt, signed-encoding verifier, game token as `hex(Guid.ToByteArray())`,
  session key as hex.
- Tests that need a database use a **disposable MariaDB instance** (StarHome's portable binaries, another port, a
  temporary data directory), never StarHome's own server. Its schema is created from a DDL script captured once from
  NF's migration tool and committed under `crates/starcore-database/schema/`.

### 3.5 Messages — hand-written first, then a derive macro

Phase 1 needs about ten messages, written by hand on top of a `BitReader`/`BitWriter` pair. From phase 2, NF's 933 world
messages call for a declarative form:

```rust
#[derive(Message)]
#[message(opcode = 0x00AD)] // ServerChangeWorld
struct ServerChangeWorld {
    #[bits(15)] world_id: u16,
    position: Vector3,
    yaw: f32,
    pitch: f32,
}
```

Every message ported is checked against bytes produced by NF's own message classes (the reference-vector tool can
serialize NF's models with sample values), so a bit-width mistake shows up in a test, not in the client.

### 3.6 Translations — Fluent

Server messages shown to players (command replies, errors, realm messages, system chat) go through `starcore-i18n`,
based on **Fluent** (`.ftl` files, variables and plural rules, used by Firefox). The language comes from the client
(`ClientHelloAuth.Language`: English 1, German 2, French 3, Chinese 5), with English as the fallback. Order: `en-US`,
`fr-FR`, then `de-DE` and `zh-CN`. Logs stay in English. Game texts (zone and creature names) come from the client's
own `.bin` tables, with the same French fallback as StarHome's patch 0002.

### 3.7 Other choices

| Topic | Choice |
|---|---|
| Edition, toolchain | Rust 2024, stable toolchain |
| Logging | `tracing` + `tracing-subscriber`, console and rolling file |
| Configuration | one `starcore.toml`, environment variables override it |
| Errors | `thiserror` in libraries, `anyhow` in the binary |
| Command line | `clap`: `starcore run`, `starcore account create|delete|list`, `starcore check` |
| Binding | 127.0.0.1 by default, like StarHome |
| Licence | AGPL-3.0-only, the licence of NF (StarCore is a derivative work, see the README) |

## 4. Phases

### Phase 0 — Foundations *(this session)*

Repository, workspace, documentation, licence, reference-vector tool, crypto ported and checked against NF.

### Phase 1 — Login: STS and Auth *(first milestone, in progress)*

Status (2026-12-13): all the pieces below are written and tested — byte-exact replies against NF's vectors, the full
STS → Auth chain over TCP with the test client, and every auth database query on a disposable MariaDB carrying NF's
schema. What remains is the real-client test.

Deliberate differences from NF, both closing holes rather than changing what the client sees: the STS server issues a
game token only after a verified SRP6 proof (NF only needs `/Auth/LoginStart`, so a client could skip the password),
and it closes a connection after 5 failed logins. The auth server checks whether a realm is online when a client logs
in (a TCP connection with a 2-second limit) instead of polling every 15 seconds. Realm messages, at login and in the
realm list, have a text (empty if need be) for every language of the client: NF's stop at the last language its
`server_message` table has, German, and the French client then reads past the end of the list, which may crash it.

- `starcore-crypto`: SRP6 (server side), RC4, PacketCrypt.
- `starcore-protocol`: bit stream, frame codec, the auth messages (`ServerHello`, `ClientHelloAuth`, encrypted
  wrappers, `ServerAuthAccepted/Denied`, `ServerRealmMessages`, `ServerRealmInfo`).
- `starcore-database`: auth database (accounts, suspensions, realms, realm messages), schema check.
- `starcore-sts`, `starcore-auth`: both servers, with NF's behaviour (including its quirks that the client relies on).
- `starcore account create|delete|list`, writing accounts in NF's format.
- `starcore-testkit`: a Rust client that logs in over STS, gets a game token and completes the Auth handshake.

Done when: unit tests pass against NF's vectors; integration tests run the full STS → Auth chain on loopback against
a disposable database; and the **real client logs in through StarCore** and reaches the character list served by NF's
WorldServer. That last check needs ports 6600 and 23115, so it is done with the StarHome launcher closed, or once
StarHome can leave NF's STS and Auth stopped (a small launcher option, to be done in StarHome itself).

### Phase 2 — World gateway: up to the character list and selection *(in progress: real-client test)*

World listener (24000), `ClientHelloRealm` and the switch to the session key, `.tbl`/`.bin` readers, message derive
macro, character database, character list, creation (names, customisation, start locations, starting items), deletion,
realm list. Done when the real client creates, lists and deletes characters on StarCore.

Status (2026-12-13): written and tested; what remains is the real-client test.

- `starcore-data` reads every `.tbl` of the 16042 client (the record layout is computed from the field types; NF's
  heuristic misreads the last field of 13 tables) and the `.bin` text tables.
- `starcore-macros`: `#[derive(Field, Message)]` generates the bit-level encoding of messages. Every character-screen
  message encodes byte for byte like NF (world vectors from `NexusForever.Network.World`), client messages included
  (written in NF's read order and read back by NF's own classes).
- `starcore-database`: account data (currencies, entitlements, unlocks, RBAC permissions computed like NF's
  `AccountRBACManager`); characters of an account with appearance, bones, level stat and equipped items; start
  locations (`character_create`); new characters written in one transaction (character, paths, customisation,
  appearance, bones, spells, action bar, stats, items); NF's soft delete (`deleteTime`, name moved to `originalName`).
- `starcore-world`: the world listener, encrypted `ServerHello`, `ClientHelloRealm` (account by email and session key,
  then the session-key cipher), the six character-screen packets (character slots from the reward property tables,
  2 + the `BaseCharacterSlots` entitlement on the 16042 data), the realm list; character creation like NF's
  `ClientCharacterCreateHandler` (word filter and "First Last" names, unique names, `CharacterCreation` entries,
  promotion token for level 50, customisation validated and turned into looks like NF's `CustomisationManager`,
  start location, level from `XpPerLevel`, level 1 spells on the action bar, base stats, starting items placed like
  NF's inventory); deletion (refused with mail attachments or for a guild leader, like NF).
- Tests: the full STS → Auth → World chain with the test client, creation and deletion included, on memory stores and
  on a disposable MariaDB; every creation choice of the real client's tables builds.

NF quirks kept: `ServerCharacterCreate` carries its result on 3 bits, so results above 7 reach the client cut (an
invalid name arrives as 2); a guild leader's deletion fails with `DeleteFailed`, not `DeleteFailedGuildMaster`; the name
filter looks for English words anywhere in the name; `XpPerLevel` picks the first level whose minimum is at least the
starting experience.

Not yet: entering the world (`ClientCharacterSelect` is answered with `ServerCharacterSelectFail`: phase 3), the login
queue (every session is admitted; NF queues beyond `MaxPlayers`), costumes on the character screen (the equipped gear is
shown with every slot visible), one session per account, housing (NF drops a deleted character's residence from its
in-memory registry).

Deliberate differences, none visible to a regular client: an equipped item whose look cannot be resolved is left out of
the character's gear (NF drops the whole character from the list); a full account, a path outside 0–3 or a label chosen
twice is refused with `CreateFailed` (NF relies on the client, stores the path, or fails on the duplicate key); two
looks for one item slot keep the first (NF's save fails; it does not happen with the 16042 tables); database errors are
answered with `CreateFailed`/`DeleteFailed` (NF sends nothing). Like NF, new ids follow the highest ones found at
startup: StarCore must be the only server creating characters in its character database.

The real-client test needs the world port (24000) as well as STS and Auth: StarHome's NexusForever services stopped,
or the StarHome launcher closed.

### Phase 3 — In the world *(done, but for the real client test)*

`.nfmap` reader, maps/grids/cells with lazy activation, entities and `ServerEntityCreate`, player creation sequence up to
`ServerPlayerEnteredWorld`, movement (relaying entity commands first), visibility, say/yell/emote, creature spawns from
the world database, persistence on logout, first GM commands (translated). Done when a character can enter the world,
move, see creatures and other players, chat, log out and find itself back where it left.

Status (2026-12-13), step 1 done — commands, console and SOAP:

- `starcore-locale`: Fluent translations of the server's messages, `en-US` (reference) and `fr-FR`, compiled in; a
  missing message falls back to English, and a test keeps both languages' message lists identical.
- `starcore-command`: NexusForever's command system — categories and commands guarded by RBAC permissions (the same
  answer for unknown and forbidden commands), its parameter converters (quoted strings, roles, .NET `TimeSpan`
  forms), generated help, translated output. Commands so far: `help`, `account create|delete`,
  `realm shutdown start|cancel` (the server stops when the delay is over; announcements to players come with chat).
- The server console: commands typed in StarCore's window run with the `Console` role's permissions.
- `starcore-soap` (addition, asked for by the project's owner): SOAP remote commands as TrinityCore and AzerothCore
  offer them — `executeCommand` over HTTP (port 7878, off by default), HTTP Basic credentials of an account holding
  the `Administrator` role, the command run with that account's permissions, output in `result` with `\r\n` line
  ends, failures as SOAP faults carrying the output, any request namespace (`urn:TC`, `urn:AC`) echoed back. Added:
  AzerothCore's allowed-address list, a pause before answering wrong credentials, size and time limits,
  `Accept-Language`. Checked with tests over TCP, on MariaDB, and with Windows PowerShell's `Invoke-WebRequest` and
  curl.

Deliberate differences: "account already exists" and "account not found" are errors (NexusForever writes them as plain
messages), so that SOAP clients get a fault as with TrinityCore; an unreadable parameter gets the invalid-parameters
message (NexusForever prints the .NET exception); the help lists each command once.

Status (2026-12-13), step 2 done — entering the world, moving, local chat, logout:

- `starcore-data`: NexusForever's base map files (`.nfmap`): grid heights and the zone under a position.
- `starcore-protocol`: the 40-odd messages of the world entry, entity creation and commands, movement and chat,
  checked against NexusForever (new reference vectors).
- `starcore-database`: everything a character needs to enter the world (stats, spells, action sets, currencies,
  paths, items, appearance), `property_base`, and the logout save (position, rotation, world, zone, play time,
  `isOnline`, `lastOnline`).
- `starcore-world`: `ClientCharacterSelect` builds the player as NexusForever does (stats, the 150 properties from
  `UnitProperty2`, `CreatureLevel` and `property_base`, visible gear, the spells of the class and level as ability
  items, the four action sets and tier points, reward properties) and sends `Player.OnAddToMap`'s sequence, message
  of the day included, down to `ServerPlayerEnteredWorld`. Players see each other within 128 units (entities created
  and destroyed as they come and go), receive each other's movement (the client's commands, by group), and hear say,
  yell and emote within 155 units, filtered like NexusForever. A chat line starting with `!` runs a command with the
  account's permissions, answered in the system channel. Logout waits 30 seconds (none with the `InstantLogout`
  permission) and goes back to the character screen; logging out, disconnecting or stopping the server saves where
  the character is, and the zone from the base map.
- Tests: a two-player test over TCP (entry, seeing each other, movement, chat, a command, logout and save), and, on
  the real client's tables, a level 1 character of every class entering the world.

Not yet: other channels than say/yell/emote (party, guild, whispers: the chat server), periodic saves, the shutdown
announcement to players, everything else a character has but sends empty (titles, costumes, quests, achievements,
mail, reputations, pets, amps, cooldowns). Equipped items do not add their stats yet. Creatures came with phase 4's
first step.

Still to do: try the world entry with the real client.

### Phase 4 — Core gameplay *(done, but for the real client test)*

Items and inventory, stats, spells and combat basics, creature behaviour, experience and levels, loot, vendors, quests.

Steps, each needing the one before: (1) the world database's creatures in the world; (2) inventory and items (moving,
equipping, item stats); (3) spells and combat basics (casting, damage, death); (4) creature behaviour, experience and
levels; (5) loot and vendors; (6) quests.

Status (2026-12-13), step 1 done — the creatures of the world database:

- `starcore-protocol`: the entity models of every type the world database holds, checked against NexusForever (new
  reference vectors, and a creature's `ServerEntityCreate`).
- `starcore-database`: `WorldStore` reads a world's entities from NexusForever's world database (`entity` with its
  stats, emote and vendor flag; the entities of public events left out); `[database.world]` in `starcore.toml`, by
  default on the character database's server.
- `starcore-world`: when its first player arrives, a world spawns its entities as NexusForever's
  `WorldEntity.Initialise` and each type's do — stats of the row, the 150 properties of the level (scaled by the
  creature's archetype, difficulty and tier for non-players), full health and shield, the emote's stand state, closed
  doors with 101 base health, vendors flagged, simple entities' quest checklist index, active props and sockets.
  Players see the entities closer than 128 units, created and destroyed as they move. Movement commands now start as
  NexusForever's (`SetVelocityDefaults`, `SetMoveDefaults`, `SetStateDefault`, `SetModeDefault`).
- Tests: spawn rules (unit), a player meeting creatures over TCP, the world database on MariaDB, and on the real
  client's tables every `Creature2` row spawning and every entity type's packet read back. With the client's tables,
  the 78,070 entities of NexusForever.WorldDatabase's files outside events spawn in 35 ms (a one-off check).

Deliberate differences: StarCore spawns a world's entities all at once and keeps them (NexusForever: by 512-unit grid
as players come near, unloaded ten minutes after the last one left); taxis are left out (NexusForever throws when it
builds their model); a non-player whose creature is unknown is left out (NexusForever throws).

Not yet: the entities stand still, as on NexusForever's `game_rework`, which loads their splines but never starts
them; nothing can be done with them yet (vendors, doors, harvesting, mail, bind points).

Status (2026-12-14), step 2 done — inventory and items:

- `starcore-protocol`: the item messages (`ClientItemMove`, `ClientItemSplit`, `ClientItemDelete`, `ServerItemMove`,
  `ServerItemSwap`, `ServerItemDelete`, `ServerItemStackCountUpdate`, `ServerItemError`) and the entity updates
  (`ServerEntityVisualUpdate`, `ServerEntityPropertiesUpdate`, `ServerEntityHealthUpdate`,
  `ServerEntityStatUpdateInteger`), checked against NexusForever (new reference vectors).
- `starcore-world`: a character's bags as NexusForever's `Inventory` (equipped, inventory, bank and the shared, guild
  and war party banks; equipped bags widen the inventory and the bank); moving, swapping, stacking, splitting and
  destroying items with NexusForever's messages, checks and errors. `ItemInfo.CalculateProperties` is ported formula by
  formula (item power, budgets, primary ratings, armor, maximum health, shields): worn items add their properties
  (`Player.AddItemProperty`, by item slot) and their looks; the player and those who see it get the visual and
  property updates, health and shield brought down to a lower maximum (`DependantStatBalance`).
- `starcore-command`: `item add <itemId> [quantity] [charges]` (NexusForever's `Inventory.ItemCreate`, typed in the
  game only: elsewhere it gets the invalid target answer).
- `starcore-database`: the logout save writes the items created, changed and destroyed, in the same transaction as the
  character.
- Tests: the inventory and the equipment (unit), a player creating, wearing, splitting and destroying items over TCP
  and finding them again, the item save on MariaDB, and on the real client's tables the properties of all 71,918 items
  and every starting item placed in its bag.

Deliberate differences, where NexusForever loses or corrupts items: a bag taken out of a bag slot moves the items of
its slots down to free slots and is refused when they do not fit (NexusForever drops them); moving a bag between bag
slots, swapping two bags or destroying an equipped bag resizes the inventory and the bank; a swap needs the other item to be allowed where the first came from;
a swap or a stack into a full bag is allowed; an item dropped on itself changes nothing; destroying a worn item takes
its properties and looks away; StarCore sends the visual and property updates right after the operation
(NexusForever: at the next world tick).

Not yet: item imbuements and runes (NexusForever's TODOs), random stat groups, durability loss, buyback, the supply
satchel; the stats of creatures' items.

Status (2026-12-14), step 3 done — spells and combat basics:

- `starcore-protocol`: the spell and combat messages (`ClientCastSpell`, `ClientCastSpellContinuous`,
  `ClientSpellStopCast`, `ClientEntitySelect`, `ServerSpellStart`, `ServerSpellGo`, `ServerSpellCastResult`,
  `ServerSpellInterrupted1`, `ServerSpellCooldownStart`, `ServerSpellAbilityCharges`, `ServerEntityTargetUnit`,
  `ServerEntityDeathState`, `ServerUnitEnteredCombat`, the threat updates, `ServerEntityStandState`,
  `ServerCombatLog` with deflections), checked against NexusForever (new reference vectors).
- `starcore-world`: the spell tables (`Spell4` and its effects, telegraphs and cooldowns; factions and their
  relationships). A player casts from its action bar as NexusForever's `Spell` does: cooldowns, global cooldown,
  charges and their recharge, cast time, cancelling; the spell executes on the first world update after its cast time.
  Telegraphs are placed and searched as NexusForever does (circles, squares, rectangles, cones and pies, with its
  offsets and its map-cell search). The damage effect runs `DamageCalculator` ported formula by formula (deflection,
  attributes and powers, variance, armor, critical hits, glances, shields); proxies cast their spell; the other effects
  NexusForever handles reach the client as it sends them. Targets, threat lists, combat state (weapons out, stand
  state), death, and health and shield regeneration follow `UnitEntity`, `CreatureEntity` and `ThreatManager`. The world
  updates every 10 ms (NexusForever: as fast as it can).
- Tests: telegraph geometry, the damage formulas and the combat flow (unit); a player killing a creature over TCP; on
  the real client's tables, a level 1 character of each class casting each of its abilities at a creature.

Deliberate differences: players take no damage yet (creatures have no behaviour, and a player's death and
resurrection come later); a dead creature comes back as it spawned ten minutes after its death, once no player sees it
(NexusForever never brings it back, but reloads its grid ten minutes after the last player left); a player casts the
tier of the spell it knows (NexusForever casts the first tier of the spells it loads); prerequisites are not checked.

Not yet: creature behaviour, buffs and the effects other than damage and proxies (property modifiers, teleports,
mounts...), missiles, player against player, resurrection, rewards for a kill.

Status (2026-12-14), step 4 done — creature behaviour, experience and levels:

- `starcore-protocol`: `ServerEntityAggroSwitch`, `ServerPlayerHealthUpdate`, `ServerSpellUpdate`, the resurrection
  messages (`ServerResurrectionShow`, `ServerResurrectionUpdate`, `ClientResurrectAccept`), `ServerExperienceGained`
  and the ghost's entity model, checked against NexusForever (new reference vectors).
- `starcore-world`: creatures behave as StarCore designs it, in the manner of TrinityCore (NexusForever's creatures do
  nothing, and the client's tables do not say which spells they cast): a creature hostile to a player attacks it when
  it comes within 15 units, give or take a unit by level of difference (5 to 25); a creature attacked fights back; it
  runs to its most hated enemy on the ground of the map, hits it with the creatures' auto attack (`Spell4` 5649, every
  two seconds, at its primary target as NexusForever's `Spell.SelectTargets` aims it), and goes home, health and shield
  full again, when drawn 40 units away from it or left without enemies. Players take damage: a player at no health
  dies as NexusForever's `Player.OnDeath` has it (its ghost, which the client moves, the resurrection offer) and wakes
  up where it fell with half its health (`ResurrectionManager`, wake here). Experience: `XpManager` ported (rest
  experience at login, signature bonus, levels, the spells of the new level, `!character xp` and `!character level`);
  a kill rewards the players who fought the creature with StarCore's own formula on the client's tables (the quest
  experience of the creature's level, its rank and group, the level difference). Level, experience and rest
  experience are saved at logout.
- Tests: the formulas, the behaviour and death (unit); over TCP, a hostile creature running to a player and killing
  it, the player waking up, and a kill bringing a level; on the real client's tables, a hostile creature hitting a
  level 1 player, and the kill experience at every level.

Deliberate differences: creatures attack, chase and fight back (NexusForever's stand still); kills give experience
(NexusForever: none; quests only); health and shield are not saved at logout (NexusForever saves them with the other
stats), so a character comes back with the health it was created or last saved with; creature paths
follow the ground of the map without avoiding obstacles.

Not yet: the creatures' own spells and patrols, other resurrection choices (at a holocrypt, by another player),
death penalties, group experience sharing beyond those who fought.

Status (2026-12-14), step 5 done — loot and vendors:

- `starcore-protocol`: the loot messages (`ServerLootNotify`, `ServerLootGrant`, `ServerLootRemove`,
  `ServerLootCanLoot`, `ClientLootItem`, `ClientLootVacuum`), the vendor messages (`ClientEntityInteract`,
  `ServerVendorItemsUpdated`, `ClientVendorPurchase`, `ClientVendorSell`, `ClientBuybackItemFromVendor`, the buyback
  list and its updates, `ServerGenericError`) and the currency updates (`ServerCombatReward`,
  `ServerChannelUpdateLoot`), checked against NexusForever (new reference vectors).
- `starcore-database`: `WorldStore` reads the vendors' categories and items (`entity_vendor_category`,
  `entity_vendor_item`) and the loot tables (`loot_group`, `loot_item`, `entity_loot`); the logout save writes the
  character's currencies (`character_currency`).
- `starcore-world`: currencies as NexusForever's `CurrencyManager` (caps of `CurrencyType`, the client told each new
  amount, loot shown in the loot channel); prices as `ItemInfo` calculates them (the item's own prices, or the
  calculated price from its power level, quality and the vendor multipliers of its category, family and type, of which
  vendors pay a share). A creature's death leaves each player who fought it loot of their own, drawn from the world
  database's loot groups as NexusForever draws them (groups within groups, chances, minimum and maximum counts, class
  conditions); the player takes it piece by piece or all at once, and it goes when taken or after ten minutes. Talking
  to a vendor opens its list; buying, selling, and buying back what was sold during thirty minutes (`BuybackManager`,
  kept by character until the server stops, sent at login).
- `starcore-command`: `currency character add <currencyId> <amount>` and `currency character list`.
- Tests: currencies, prices, loot draws, purchases, sales and buybacks (unit); over TCP, a creature leaving loot, the
  player taking it, selling it to a vendor, buying it back, buying, and finding the buyback list at the next login;
  vendors, loot and currencies on MariaDB; on the real client's tables, the prices of every item and the equipment
  creatures drop at every level.

Deliberate differences: NexusForever's world database has no loot and no vendor lists (its tables are empty), so
NexusForever's creatures leave nothing and its vendors throw. A creature linked to no loot group leaves StarCore's own
loot: credits worth a tenth of what its level's equipment sells for (times two by rank above standard, halved by rank
below, times its group size, give or take a quarter), and once in ten kills (by the same factors) a piece of equipment
of its level or of the four below, average or good (good once in three) — equippable items with stats that need no
class, race, faction, quest or prerequisite. Every vendor opens, with its list or an empty one, where items can still
be sold and bought back. NexusForever draws a loot item when the roll is above its chance (a 100% item never drops):
StarCore when it is below, with counts from the minimum to the maximum included. Vendor lists carry their items'
circuit and glyph data (NexusForever leaves them unset and cannot send them). A purchase checks the room in the
inventory before anything is paid, and a purchase or buyback the player cannot afford is answered with
`VendorNotEnoughCash` (NexusForever: nothing). An item is paid once at its own sell price or the calculated one
(NexusForever pays an item with its own price both); part of a stack can be sold; only items of the inventory bag are
sold. Loot that cannot be delivered yet (quest items, account currencies) is not offered, nothing is sent for a
creature that left a player nothing, and a player's loot goes when they leave the game.

Not yet: items as a price, loot for groups (master loot, rolls), account currencies as loot, the account currency
commands, durability and repairs.

Status (2026-12-14), step 6 done — quests:

- `starcore-protocol`: the quest messages (`ServerQuestInit` with its lists, `ServerQuestStateChange`,
  `ServerQuestObjectiveUpdate`, `ClientQuestAccept`, `ClientQuestComplete`, `ClientQuestAbandon`,
  `ClientQuestSetTracked`, `ClientQuestSetIgnore`, `ClientQuestRetry`, `ServerDialogStart`,
  `ServerCommunicatorMessage`, `ClientCommunicatorAction`, `ClientActivateUnit` and `ClientActivateUnitCast`), checked
  against NexusForever (new reference vectors).
- `starcore-database`: the character's quests and their objectives (`character_quest`,
  `character_quest_objective`), read at login and written by the logout save.
- `starcore-world`: the quest tables (`Quest2` and its objectives, rewards and difficulties, who gives and receives
  each quest, `CommunicatorMessages`, `Prerequisite`, the target groups down to their creatures). A character's quests
  follow NexusForever's `QuestManager`: taking a quest from a creature in sight that gives it, an item or a call
  (faction, race, class, level, quests done before, prerequisites, the limit of quests under way), the items it gives
  to carry, objectives moving on in order (kills, in thousandths for counts above one; talking, using and activating
  creatures and their target groups; zones; collected items), optional objectives, achieving it, handing it in to a
  creature in sight or through the communicator (its items back, the reward items, the chosen reward, experience and
  credits), abandoning, retrying, ignoring and tracking it, time limits, daily and weekly resets. Talking to a creature
  opens its dialog. The client gets its quests at login (done, set aside and under way).
- `starcore-command`: `quest list`, `quest add`, `quest achieve`, `quest achieveobjective`, `quest objective` and
  `quest kill`, as NexusForever's.
- Tests: the objectives, the log, the resets (unit); over TCP, a quest taken from its giver, its creature killed, the
  item its kind leaves picked up, a creature talked to, the quest handed in for its rewards, the call it unlocks, a
  quest taken and handed in through the communicator, the commands, and the log found again at the next login; the
  quests on MariaDB; on the real client's tables, every one of the 5,194 quests given and achieved, and those the game
  offers (from a creature, a call or an item) handed in with their rewards: 3,616 of 3,644, the others having nobody
  to hand them in to.

Deliberate differences (StarCore's own, chosen for quests NexusForever cannot finish): activating an object moves on
the objectives of a successful interaction with it and of a checklist of objects (one per object, by its quest
checklist index; NexusForever counts neither); the creatures of the target group a virtual collect objective shows
leave its items to the players whose quests want them (the world database names none); calls that deliver a quest ring
when the character enters the world, levels and changes a quest's state (NexusForever sends none, so the quests only
calls deliver are out of reach), their level window using the call's minimum level and their race checked. Where NexusForever loses or
blocks: kill counts of more than one round each kill up and stay whole (NexusForever rounds down, an objective of 3
needs a fourth kill); a quest without objectives is achieved as it is taken; a quest is handed in only when its reward
items fit, and an invalid reward choice is refused before anything is taken; only quests not under way nor done can be
ignored; daily and weekly resets come at the next 10:00 UTC (NexusForever skips the first one after a start before
10:00); a prerequisite of a type NexusForever has no check for counts as met (the client checks it too). Also fixed in
passing: game data without equipment no longer stops the world when a creature would drop some (a step 5 bug, only
with test data).

Not yet: quests shared with a group, path missions, public events, contracts' daily choice, quests started by
scripted events, the objectives NexusForever does not count either (escorts, scripted challenges); a call is checked
again only when the character enters, levels or changes a quest's state.

Next steps: the real client test of phases 2 to 4; phase 5, social.

### Phase 5 — Social *(done, but for the real client test)*

Chat channels and whispers, friends, groups, guilds, mail. NF's ChatServer, Friendship and GroupServer are folded into
StarCore as modules, on their existing databases.

Steps: (1) whispers, chat channels and `/who`; (2) friends; (3) groups; (4) guilds; (5) mail.

Status (2026-12-14), step 1 done — whispers, chat channels and `/who`:

- `starcore-protocol`: the chat channel messages (`ClientChatWhisper`, `ServerChatWhisperFail`, `ClientChatJoin`,
  `ServerChatJoinResult`, `ServerChatJoin`, `ClientChatLeave`, `ServerChatLeave`, `ClientChatList`, `ServerChatList`,
  `ClientChatKick`, `ClientChatModerator`, `ClientChatMute`, `ClientChatOwner`, `ClientChatPassword`,
  `ServerChatAction`, `ServerChatZoneChange`) and `/who` (`ClientWhoRequest` with its criteria,
  `ServerWhoResponse`), checked against NexusForever (new reference vectors).
- `starcore-database`: `ChatStore` on NexusForever's chat database (`nexus_forever_chat`: `character`,
  `chat_channel`, its members and owner); `[database.chat]` in `starcore.toml`, by default on the character database's
  server; `starcore check` reports it.
- `starcore-world`: the social side of the world (`social`), NexusForever's chat server folded in. Whispers to a
  character of the same faction in the game; the realm's trade and nexus channels, joined on entering the world (and
  created in the chat database when missing); custom channels created by joining them, with a password, an owner
  (handed over to the first moderator, else the first member, when the owner leaves; disbanded when empty),
  moderators, muted members, kicks and the member list, kept in the chat database, which a single task writes in the
  order of the changes; NexusForever's answers to channels a character is not in (party, guild...), checks of names,
  passwords and text; `/who` over the characters in the game (level, race, class, path, zone, name, faction, the
  search box; groups of criteria; 50 at most, 10 requests a minute).
- Tests: the channels, whispers and `/who` (unit); over TCP, a whisper, a custom channel with a password, its text and
  the trade channel's, the member list, `/who`, a kick, the channel kept in the chat database and found again at the
  next login; the chat database on MariaDB.

Deliberate differences: the zone channel, StarCore's own (the characters in the same main zone, Algoroc, Thayd...,
told by `ServerChatZoneChange` as they move; NexusForever answers that it is not implemented); members who leave a
channel or are kicked are told (`ServerChatLeave`; NexusForever never sends it); text goes to the custom channel the
client names (NexusForever: the character's first custom channel); `ServerChatJoin` carries the member's flags;
names typed by players are compared ignoring case; the realm channels' members stay in memory (NexusForever writes
them to the chat database at each login and logout); an empty `/who` criteria group matches nothing (NexusForever
fails on it). Also fixed: `ServerChatAccept` carries NexusForever's premium tier (1) instead of 0.

Status (2026-12-14), step 2 done — friends:

- `starcore-protocol`: the friendship messages (adding by name and identity, invites and their answers, removing,
  notes, locations, the block settings; account friends by email or from a friend, their invites, notes, nickname,
  public note, presence, and the updates of their characters) and the player information requests
  (`ClientPlayerInfoRequest`, `ServerPlayerInfoBasicResponse`, `ServerPlayerInfoFullResponse`), checked against
  NexusForever (new reference vectors).
- `starcore-database`: `FriendStore` on NexusForever's friendship database (`nexus_forever_friendship`: `account`,
  `character` and its level, `friendship`, `friendship_invite`, `friendship_account`, `friendship_account_invite` and
  the tables linking them); `[database.friendship]` in `starcore.toml`, by default on the character database's server;
  `starcore check` reports it. `CharacterStore` finds a character of any account by id or name (its card).
- `starcore-world`: NexusForever's friendship server folded in (`friends`). Friends by invite (a week to answer,
  accepted one way or both, or answered by ignoring), rivals, friend-and-rival, ignored characters, with
  NexusForever's checks (faction, limits of 100, 10 invites waiting, notes, filter words); account friends by email or
  from a character, both ways, with their nickname, public and private notes and presence; friends and account friends
  told of logins, logouts, levels and the active character; locations; what the client asks about a character (basic,
  or in full for friends, rivals and neighbours). In memory, read at startup, written behind in order by one task.
- Tests: friends, invites, rivals, ignoring, expiry, account friends, levels and departures, the database's rows
  (unit); over TCP, two players befriend each other, rival, ignore and stop ignoring, become account friends, set a
  nickname, presence and notes, ask about each other, and the second leaves and comes back to its settings; the
  friendship database on MariaDB.

Deliberate differences: an ignored character's whispers fail as if it were absent, and its lines in shared channels,
say, yell and emote do not reach the one ignoring it (NexusForever leaves ignoring to the client); "block friend
requests" refuses account friend requests and is kept in the friendship database, "ignore stranger invites" is kept
until the server stops and sent back at login (NexusForever reads both and does nothing; groups, step 3, will use the
second); removing and setting a note by name work (NexusForever has no handler for them); expired invites are dropped
(NexusForever keeps them); the queue of 10 invites limits friend invites only; a note too long answers "invalid note"
(NexusForever: "invalid display name"); the friendship database's character row is refreshed at each login and its
zone written at logout.

Status (2026-12-14), step 3 done — groups:

- `starcore-protocol`: the group messages (invites and requests to join by name, their answers and results, referrals
  to the leader, joining and leaving, kicks, promotion, member flags and roles, group flags and size, loot rules, ready
  checks, markers, the members' vitals, positions and zones, `ServerEntityGroupAssociation`), checked against
  NexusForever (new reference vectors).
- `starcore-database`: `GroupStore` on NexusForever's group database (`nexus_forever_group`: `character` and its
  stats and properties, `group`, `group_member`, `group_marker`); `[database.group]` in `starcore.toml`, by default on
  the character database's server; `starcore check` reports it.
- `starcore-world`: NexusForever's group server folded in (`groups`, with `grouping` between it and the world).
  Invites (by the leader, or referred to it by a member who may not invite), requests to join, 30 seconds to answer;
  groups of 5, raids of 20; leaving, disbanding, kicks, promotion (and a new leader when the leader leaves), member
  roles and rights, ready checks, markers, loot rules; the members' vitals every 2 seconds and positions every 5, their
  zone as they move, disconnected members kept and given their group back at their return; each member's entity names
  its group. The group's chat channel (party, instance), with chat bubbles, kept in the chat database as NexusForever
  does. In memory, read at startup, written behind in order by one task.
- Tests: invites, refusals and expiry, requests and referrals, leaders, kicks, flags, roles, ready checks, markers,
  loot rules, departures and returns, vitals and positions, the database's rows and a restart (unit); the group's chat
  channel (unit); over TCP, two players group, speak in the party channel, share a kill, hand the lead over, disband,
  group again, and the second leaves the game and finds its group again; the group database on MariaDB.

Deliberate differences: the members of a group that see a creature die share the experience, quest credit and loot of
those who fought it (NexusForever shares nothing; loot rules are kept and shown, without rolls); only characters in the
game can be invited or asked; "ignore stranger invites" makes the invitee decline invites from characters who are
neither friends nor of an account friend; a character may not ask to join a group of the other faction; groups of one
left without a member are disbanded, also at startup; the leader is told the disband result; a raid assistant may
change the other members' flags (NexusForever checks the flag on the member changed); the open world flag stays; every
member is marked disconnected at startup; groups of matches are left untouched. Also fixed: the realm and custom
channels are announced at login and their lines carry the channel's id, as the client's `ChatChannel` table says; lines
of channels with chat bubbles carry the speaker's unit for those who see it.

Status (2026-12-15), step 4 done — guilds:

- `starcore-protocol`: the guild messages (registering with a standard, the operations, invites and their answers, the
  holomark settings; the guilds at login, joining, the roster, results, members and ranks that change, the message of
  the day, the info, the flags, the guild under a character's name and its guilds), checked against NexusForever (new
  reference vectors).
- `starcore-database`: `GuildStore` on the guild tables of NexusForever's character database (`guild`, `guild_rank`,
  `guild_member`, `guild_guild_data`, and `guildAffiliation` and `flags` of `character`); `starcore check` reports the
  guilds and their members.
- `starcore-world`: NexusForever's guilds (`guilds`, with `guilding` between them and the world): guilds of 40, circles
  of 20 (five per character), war parties of 30, arena teams. Registering with NexusForever's checks (name, standard,
  one per type); invites and their answers; promotion, demotion, kicks, quitting, disbanding; ranks added, deleted,
  renamed and their permissions; notes, the roster, the message of the day, the info, taxes; members told of logins and
  logouts; the guild shown under the character's name and its holomark, with its settings. The members', officers',
  circles' and war parties' chat channels follow the ranks' permissions, kept in the chat database as NexusForever
  does. In memory, read at startup, written behind in order by one task.
- Tests: registering, invites, ranks, kicks, handing over, disbanding, the guild-only operations, logins and logouts,
  the holomark, the database's rows and a restart (unit); the guilds' chat channels (unit); over TCP, a player founds a
  guild it pays for, another sees its holomark, joins, speaks in the guild channel, is handed the guild, and finds it
  again at its next login; the guild tables on MariaDB; every standard part and dye of the real client makes a guild.

Deliberate differences: creating a guild costs its price (NexusForever only checks that it can be paid); the leader can
hand the guild over, after which it may leave (NexusForever has no handler for it), and promoting stops below the
leader's rank (NexusForever makes a second leader); only characters of the same faction are invited; an invite that
cannot be accepted any more is dropped, as is that of a character leaving the game; members who are not in the game can
be kicked (NexusForever fails); members join or leave the chat channels as soon as their rank's permissions change, and
a disbanded guild's channels are deleted; a deleted character leaves its guilds; the holomark shows only with the guild
under the character's name; those who see a character are told when its guilds change; the rank names chosen at creation
are checked; the info takes 400 characters (NexusForever checks it as a guild name); the operations NexusForever does
not handle are answered "unable to process". The dyes of a standard last until the server stops: NexusForever's schema
has no column for them.

Status (2026-12-16), step 5 done — mail, which completes the phase:

- `starcore-protocol`: the mail messages (`ClientMailSend`, `ClientMailOpen`, `ClientMailTakeAttachment`,
  `ClientMailTakeCash`, `ClientMailTakeAllFromSelection`, `ClientMailPayCod`, `ClientMailReturn`, `ClientMailDelete`,
  `ServerMailAvailable`, `ServerMailResult`, `ServerMailTakeAttachment`, `ServerMailUnavailable`), checked against
  NexusForever (new reference vectors).
- `starcore-database`: the letters of NexusForever's character database (`character_mail`,
  `character_mail_attachment`), written in one transaction with the character they concern (`save_mail`).
- `starcore-world`: letters (`mail`) and what a connection does with them (`mailing`): sending text, credits and up to
  ten items to any character, in the game or not, delivered at once, after an hour or after a day, at NexusForever's
  prices; payment on delivery; reading, taking, paying, returning, deleting; mailboxes, from the game's own range.
  Letters return or are deleted when their time is over, in the game as it plays, for the others at startup and every
  hour.
- `starcore-command`: `send mail`, `send items` and `send money`, after AzerothCore's, from the console, SOAP and the
  game.
- Tests: prices, stacks, delivery and expiry, what returns and what stays, the orders of the commands (unit); over
  TCP, two players send, refuse, take, pay for, return and delete letters, the database failing in between, and find
  their items and credits again at the next login; letters on MariaDB; the prices of the real client's tables.

Deliberate differences: a letter arrives as soon as it is sent (NexusForever keeps it until the sender's next save); the
items and credits of a letter are written with the character at once, so that a crash neither loses nor duplicates
them; nothing can be taken from a letter that asks for payment before it is paid, and a returned one no longer asks for
any; the cost and the credits sent are paid together or not at all; an item cannot be sent twice in a letter, nor from
the bank; a letter with something in it cannot be deleted; credits that would go over the cap stay in the letter; a
letter from an ignored character is refused, as are texts longer than the database keeps; taking everything from
several letters works (NexusForever does not handle it); thirty days after its delivery, a letter with items or
credits left returns to its sender and a read, empty one is deleted (NexusForever only shows the delay), while a letter
never read, or which cannot return, stays.

To see with the real client: what it shows for a letter refused by a player who ignores the sender (`MailSquelched`),
and how it counts the items left in a letter once one is taken.

Not yet: the guild bank, perks, influence and recruitment (NexusForever has none of them either), communities
(they need housing), letters from creatures and from the auction house, other realms (whispers, channels, friends,
groups, guilds and mail stay within this realm), the auto-response message, loot rolls, matches and instances.

### Phase 6 — Content

Housing, paths, achievements, instances, public events, PvP and matching, storefront, and a scripting model for content
(Rust traits compiled in first; an embedded language only if content authors need one).

### Phase 7 — Operations

Administration console (compatible with what the StarHome launcher uses), StarHome integration, optional schema
bootstrap without .NET.

## 5. Risks

| Risk | Mitigation |
|---|---|
| Bit-level mistakes in hundreds of messages | derive macro + per-message vectors from NF's own classes |
| Undocumented client expectations (e.g. which packets end the loading screen) | follow NF's sequence first, trim later; real-client tests at each phase |
| Real-client tests need ports the StarHome stack uses | test with StarHome closed, or add a StarHome option; automated tests use other ports |
| Two servers writing the same character database (NF allocates ids as `MAX(id)+1` in memory) | never run StarCore World and NF WorldServer on the same character database at the same time |
| NF quirks (SHA_Interleave, two-space STS status line, 16-bit frame size) | reproduce them, documented and covered by tests |
| Schema drift when NF adds migrations | startup schema check; vectors and schema script regenerated from a known NF commit |
