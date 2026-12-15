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
  ('20200229014638_HelloWorld', '8.0.4'),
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
  `name` varchar(50) NULL DEFAULT '',
  `originalName` varchar(50) NULL,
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

CREATE TABLE `character_path` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `path` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `levelRewarded` tinyint(4) unsigned NOT NULL DEFAULT 0,
  `totalXp` int(10) unsigned NOT NULL DEFAULT 0,
  `unlocked` tinyint(1) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `path`),
  CONSTRAINT `FK__character_path_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_spell` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `spell4BaseId` int(10) unsigned NOT NULL DEFAULT 0,
  `tier` tinyint(3) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `spell4BaseId`),
  CONSTRAINT `FK__character_spell_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_action_set_shortcut` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `specIndex` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `location` smallint(5) unsigned NOT NULL DEFAULT 0,
  `objectId` int(10) unsigned NOT NULL DEFAULT 0,
  `shortcutType` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `tier` tinyint(3) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `specIndex`, `location`),
  CONSTRAINT `FK__character_action_set_shortcut_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `character_currency` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `currencyId` tinyint(4) unsigned NOT NULL DEFAULT 0,
  `amount` bigint(20) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `currencyId`),
  CONSTRAINT `FK__character_currency_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_quest` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `questId` smallint(5) unsigned NOT NULL DEFAULT 0,
  `flags` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `reset` datetime NULL,
  `state` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `timer` int(10) unsigned NULL,
  PRIMARY KEY (`id`, `questId`),
  CONSTRAINT `FK__character_quest_id__character_id` FOREIGN KEY (`id`) REFERENCES `character` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_quest_objective` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `questId` smallint(5) unsigned NOT NULL DEFAULT 0,
  `index` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `progress` int(10) unsigned NOT NULL DEFAULT 0,
  `timer` int(10) unsigned NULL,
  PRIMARY KEY (`id`, `questId`, `index`),
  CONSTRAINT `FK__character_quest_objective_id__character_id` FOREIGN KEY (`id`, `questId`)
    REFERENCES `character_quest` (`id`, `questId`) ON DELETE CASCADE
);

CREATE TABLE `character_mail` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `createTime` datetime NOT NULL DEFAULT current_timestamp(),
  `creatureId` int(10) unsigned NOT NULL DEFAULT 0,
  `currencyAmount` bigint(20) unsigned NOT NULL DEFAULT 0,
  `currencyType` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `deliveryTime` tinyint(8) unsigned NOT NULL DEFAULT 0,
  `flags` tinyint(8) unsigned NOT NULL DEFAULT 0,
  `hasPaidOrCollectedCurrency` tinyint(8) unsigned NOT NULL DEFAULT 0,
  `isCashOnDelivery` tinyint(8) unsigned NOT NULL DEFAULT 0,
  `message` varchar(2000) NOT NULL DEFAULT '',
  `recipientId` bigint(20) unsigned NOT NULL DEFAULT 0,
  `senderId` bigint(20) unsigned NOT NULL DEFAULT 0,
  `senderType` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `subject` varchar(200) NOT NULL DEFAULT '',
  `textEntryMessage` int(10) unsigned NOT NULL DEFAULT 0,
  `textEntrySubject` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`),
  KEY `FK__character_mail_recipientId__character_id` (`recipientId`),
  CONSTRAINT `FK__character_mail_recipientId__character_id` FOREIGN KEY (`recipientId`) REFERENCES `character` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `character_mail_attachment` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `index` int(10) unsigned NOT NULL DEFAULT 0,
  `itemGuid` bigint(20) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `index`),
  UNIQUE KEY `itemGuid` (`itemGuid`),
  CONSTRAINT `FK__character_mail_attachment_id__character_mail_id` FOREIGN KEY (`id`) REFERENCES `character_mail` (`id`)
    ON DELETE CASCADE,
  CONSTRAINT `FK__character_mail_attachment_itemGuid__item_id` FOREIGN KEY (`itemGuid`) REFERENCES `item` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `guild` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `createTime` datetime NOT NULL DEFAULT current_timestamp(),
  `deleteTime` datetime NULL,
  `flags` int(10) unsigned NOT NULL DEFAULT 0,
  `leaderId` bigint(20) unsigned NULL,
  `name` varchar(30) NULL DEFAULT '',
  `originalLeaderId` bigint(20) unsigned NULL,
  `originalName` varchar(30) NULL,
  `type` tinyint(3) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`)
);

CREATE TABLE `guild_member` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `characterId` bigint(20) unsigned NOT NULL DEFAULT 0,
  `communityPlotReservation` int(11) NOT NULL DEFAULT -1,
  `note` varchar(32) NULL DEFAULT '',
  `rank` tinyint(3) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `characterId`),
  CONSTRAINT `FK__guild_member_id__guild_id` FOREIGN KEY (`id`) REFERENCES `guild` (`id`) ON DELETE CASCADE
);

CREATE TABLE `guild_rank` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `index` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `bankWithdrawPermission` bigint(20) unsigned NOT NULL DEFAULT 0,
  `moneyWithdrawalLimit` bigint(20) unsigned NOT NULL DEFAULT 0,
  `name` varchar(16) NULL DEFAULT '',
  `permission` int(10) unsigned NOT NULL DEFAULT 0,
  `repairLimit` bigint(20) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `index`),
  CONSTRAINT `FK__guild_rank_id__guild_id` FOREIGN KEY (`id`) REFERENCES `guild` (`id`) ON DELETE CASCADE
);

CREATE TABLE `guild_guild_data` (
  `id` bigint(20) unsigned NOT NULL DEFAULT 0,
  `additionalInfo` varchar(400) NULL DEFAULT '',
  `backgroundIconPartId` smallint(5) unsigned NOT NULL DEFAULT 0,
  `foregroundIconPartId` smallint(5) unsigned NOT NULL DEFAULT 0,
  `motd` varchar(200) NULL DEFAULT '',
  `scanLinesPartId` smallint(5) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`),
  CONSTRAINT `FK__guild_guild_data_id__guild_id` FOREIGN KEY (`id`) REFERENCES `guild` (`id`) ON DELETE CASCADE
);

-- Start locations, with NexusForever's seed rows (migration 20210906140425_StartingLocations).
CREATE TABLE `character_create` (
  `race` tinyint(4) unsigned NOT NULL DEFAULT 0,
  `faction` smallint(5) unsigned NOT NULL DEFAULT 0,
  `creationStart` tinyint(4) unsigned NOT NULL DEFAULT 0,
  `comment` varchar(200) NULL DEFAULT '',
  `rx` float NOT NULL DEFAULT 0,
  `ry` float NOT NULL DEFAULT 0,
  `rz` float NOT NULL DEFAULT 0,
  `worldId` int(10) unsigned NOT NULL DEFAULT 0,
  `x` float NOT NULL DEFAULT 0,
  `y` float NOT NULL DEFAULT 0,
  `z` float NOT NULL DEFAULT 0,
  PRIMARY KEY (`race`, `faction`, `creationStart`)
);
INSERT INTO `character_create` (race, faction, creationStart, comment, rx, ry, rz, worldId, x, y, z) VALUES
  (1, 167, 4, 'Exile Human - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (1, 167, 3, 'Exile Human - Veteran', 0.317613, 0, 0, 426, 4110.71, -658.6249, -5145.48),
  (1, 167, 5, 'Exile Human - Level 50', 0, 0, 0, 51, 4074.34, -797.8368, -2399.37),
  (3, 167, 4, 'Exile Granok - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (3, 167, 3, 'Exile Granok- Veteran', 0.317613, 0, 0, 426, 4110.71, -658.6249, -5145.48),
  (3, 167, 5, 'Exile Granok - Level 50', 0, 0, 0, 51, 4074.34, -797.8368, -2399.37),
  (4, 167, 4, 'Exile Aurin - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (4, 167, 3, 'Exile Aurin - Veteran', -1.1214035, 0, 0, 990, -771.823, -904.2852, -2269.56),
  (4, 167, 5, 'Exile Aurin - Level 50', 0, 0, 0, 51, 4074.34, -797.8368, -2399.37),
  (16, 167, 4, 'Exile Mordesh - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (16, 167, 3, 'Exile Mordesh - Veteran', -1.1214035, 0, 0, 990, -771.823, -904.2852, -2269.56),
  (16, 167, 5, 'Exile Mordesh - Level 50', 0, 0, 0, 51, 4074.34, -797.8368, -2399.37),
  (13, 166, 4, 'Dominion Chua - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (13, 166, 3, 'Dominion Chua - Veteran', -2.215535, 0, 0, 870, -8261.398, -995.471, -242.3648),
  (13, 166, 5, 'Dominion Chua - Level 50', -0.7632219, 0, 0, 22, -3343.58, -887.4646, -536.03),
  (5, 166, 4, 'Dominion Draken - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (5, 166, 3, 'Dominion Draken - Veteran', -2.215535, 0, 0, 870, -8261.398, -995.471, -242.3648),
  (5, 166, 5, 'Dominion Draken - Level 50', -0.7632219, 0, 0, 22, -3343.58, -887.4646, -536.03),
  (1, 166, 4, 'Dominion Cassian - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (1, 166, 3, 'Dominion Cassian - Veteran', -0.45682, 0, 0, 1387, -3835.341, -980.2174, -6050.524),
  (1, 166, 5, 'Dominion Cassian - Level 50', -0.7632219, 0, 0, 22, -3343.58, -887.4646, -536.03),
  (12, 166, 4, 'Dominion Mechari - Novice', -2.751458, 0, 0, 3460, 29.1286, -853.8716, -560.188),
  (12, 166, 3, 'Dominion Mechari - Veteran', -0.45682, 0, 0, 1387, -3835.341, -980.2174, -6050.524),
  (12, 166, 5, 'Dominion Mechari - Level 50', -0.7632219, 0, 0, 22, -3343.58, -887.4646, -536.03);

-- From NexusForever's BaseProperties migration (the five player rows), plus one class row for the tests.
CREATE TABLE `property_base` (
  `type` int unsigned NOT NULL DEFAULT '0',
  `subtype` int unsigned NOT NULL DEFAULT '0',
  `property` int unsigned NOT NULL DEFAULT '0',
  `modType` smallint unsigned NOT NULL DEFAULT '0',
  `value` float NOT NULL DEFAULT '0',
  `note` varchar(100) NOT NULL DEFAULT '',
  PRIMARY KEY (`type`, `subtype`, `property`)
);
INSERT INTO `property_base` (property, subtype, type, modType, value, note) VALUES
  (0, 0, 0, 0, 0, 'Player - Base Strength'),
  (1, 0, 0, 0, 0, 'Player - Base Dexterity'),
  (2, 0, 0, 0, 0, 'Player - Base Technology'),
  (3, 0, 0, 0, 0, 'Player - Base Magic'),
  (4, 0, 0, 0, 0, 'Player - Base Wisdom'),
  (7, 1, 1, 3, 20.5, 'Warrior - Base Health');
