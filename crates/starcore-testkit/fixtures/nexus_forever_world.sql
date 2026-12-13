-- The part of NexusForever's world schema (nexus_forever_world) that StarCore uses, transcribed from NexusForever's
-- EF Core model snapshot (NexusForever.Database.World/Migrations/WorldContextModelSnapshot.cs, game_rework
-- 65773cff). For tests on a disposable MariaDB only: real databases are created by NexusForever's migrations and
-- filled by NexusForever.WorldDatabase.

CREATE TABLE `__EFMigrationsHistory` (
  `MigrationId` varchar(150) NOT NULL,
  `ProductVersion` varchar(32) NOT NULL,
  PRIMARY KEY (`MigrationId`)
);
INSERT INTO `__EFMigrationsHistory` VALUES
  ('20200229014652_HelloWorld', '8.0.4'),
  ('20261006101007_LootTableGenerationUpdates', '10.0.10');

CREATE TABLE `entity` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `activePropId` bigint(20) unsigned NOT NULL DEFAULT 0,
  `area` smallint(5) unsigned NOT NULL DEFAULT 0,
  `creature` int(10) unsigned NOT NULL DEFAULT 0,
  `displayInfo` int(10) unsigned NOT NULL DEFAULT 0,
  `faction1` smallint(5) unsigned NOT NULL DEFAULT 0,
  `faction2` smallint(5) unsigned NOT NULL DEFAULT 0,
  `outfitInfo` smallint(5) unsigned NOT NULL DEFAULT 0,
  `questChecklistIdx` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `rx` float NOT NULL DEFAULT 0,
  `ry` float NOT NULL DEFAULT 0,
  `rz` float NOT NULL DEFAULT 0,
  `type` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `world` smallint(5) unsigned NOT NULL DEFAULT 0,
  `worldSocketId` smallint(5) unsigned NOT NULL DEFAULT 0,
  `x` float NOT NULL DEFAULT 0,
  `y` float NOT NULL DEFAULT 0,
  `z` float NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`)
);

CREATE TABLE `entity_stats` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `stat` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `value` float NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `stat`),
  CONSTRAINT `FK__entity_stats_stat_id_entity_id` FOREIGN KEY (`id`) REFERENCES `entity` (`id`) ON DELETE CASCADE
);

CREATE TABLE `entity_emote` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `emoteId` smallint(5) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `emoteId`),
  CONSTRAINT `FK__entity_emote_id__entity_id` FOREIGN KEY (`id`) REFERENCES `entity` (`id`) ON DELETE CASCADE
);

CREATE TABLE `entity_event` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `eventId` int(10) unsigned NOT NULL DEFAULT 0,
  `phase` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `eventId`, `phase`),
  CONSTRAINT `FK__entity_event_id__entity_id` FOREIGN KEY (`id`) REFERENCES `entity` (`id`) ON DELETE CASCADE
);

CREATE TABLE `entity_vendor` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `buyPriceMultiplier` float NOT NULL DEFAULT 1,
  `sellPriceMultiplier` float NOT NULL DEFAULT 1,
  PRIMARY KEY (`id`),
  CONSTRAINT `FK__entity_vendor_id__entity_id` FOREIGN KEY (`id`) REFERENCES `entity` (`id`) ON DELETE CASCADE
);
