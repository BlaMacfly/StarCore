-- The part of NexusForever's character schema (nexus_forever_character) that StarCore uses, transcribed from
-- NexusForever's EF Core model snapshot (NexusForever.Database.Character/Migrations/CharacterContextModelSnapshot.cs,
-- game_rework 65773cff). For tests on a disposable MariaDB only: real databases are created by NexusForever's
-- migrations.

CREATE TABLE `__EFMigrationsHistory` (
  `MigrationId` varchar(150) NOT NULL,
  `ProductVersion` varchar(32) NOT NULL,
  PRIMARY KEY (`MigrationId`)
);
INSERT INTO `__EFMigrationsHistory` VALUES
  ('20200229014627_HelloWorld', '8.0.4'),
  ('20260726061619_StatData', '8.0.4');

CREATE TABLE `character` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `accountId` int(10) unsigned NOT NULL DEFAULT 0,
  `activeCostumeIndex` tinyint(4) NOT NULL DEFAULT -1,
  `activePath` int(10) unsigned NOT NULL DEFAULT 0,
  `activeSpec` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `class` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `createTime` datetime NOT NULL DEFAULT current_timestamp(),
  `deleteTime` datetime NULL,
  `factionId` smallint(5) unsigned NOT NULL DEFAULT 0,
  `flags` int unsigned NOT NULL DEFAULT 0,
  `guildAffiliation` bigint unsigned NULL,
  `innateIndex` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `inputKeySet` tinyint(4) NOT NULL DEFAULT 0,
  `isOnline` tinyint(1) NOT NULL DEFAULT 0,
  `lastOnline` datetime NULL,
  `level` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `locationX` float NOT NULL DEFAULT 0,
  `locationY` float NOT NULL DEFAULT 0,
  `locationZ` float NOT NULL DEFAULT 0,
  `name` varchar(50) NOT NULL DEFAULT '',
  `originalName` varchar(50) NOT NULL DEFAULT '',
  `pathActivatedTimestamp` datetime NOT NULL DEFAULT current_timestamp(),
  `race` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `restBonusXp` int unsigned NOT NULL DEFAULT 0,
  `rotationX` float NOT NULL DEFAULT 0,
  `rotationY` float NOT NULL DEFAULT 0,
  `rotationZ` float NOT NULL DEFAULT 0,
  `sex` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `timePlayedLevel` int(10) unsigned NOT NULL DEFAULT 0,
  `timePlayedTotal` int(10) unsigned NOT NULL DEFAULT 0,
  `title` smallint(5) unsigned NOT NULL DEFAULT 0,
  `totalXp` int unsigned NOT NULL DEFAULT 0,
  `worldId` smallint(5) unsigned NOT NULL DEFAULT 0,
  `worldZoneId` smallint(5) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`),
  KEY `accountId` (`accountId`)
);

CREATE TABLE `character_appearance` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `slot` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `displayId` smallint(5) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `slot`),
  CONSTRAINT `FK__character_appearance_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `character_bone` (
  `id` bigint(20) unsigned NOT NULL,
  `boneIndex` tinyint(4) unsigned NOT NULL,
  `bone` float NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `boneIndex`),
  CONSTRAINT `FK_character_bone_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_customisation` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `label` int(10) unsigned NOT NULL DEFAULT 0,
  `value` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `label`),
  CONSTRAINT `FK__character_customisation_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `character_stats` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `stat` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `data` int(10) unsigned NOT NULL DEFAULT 0,
  `value` float NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `stat`),
  CONSTRAINT `FK__character_stats_stat_id_character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `item` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `bagIndex` int(10) unsigned NOT NULL DEFAULT 0,
  `charges` int(10) unsigned NOT NULL DEFAULT 0,
  `durability` float NOT NULL DEFAULT 0,
  `expirationTimeLeft` int(10) unsigned NOT NULL DEFAULT 0,
  `itemId` int(10) unsigned NOT NULL DEFAULT 0,
  `location` smallint(5) unsigned NOT NULL DEFAULT 0,
  `ownerId` bigint(20) unsigned NULL,
  `stackCount` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`),
  KEY `FK__item_ownerId__character_id` (`ownerId`),
  CONSTRAINT `FK__item_ownerId__character_id` FOREIGN KEY (`ownerId`) REFERENCES `character` (`id`)
    ON DELETE CASCADE
);
