-- NexusForever's group schema (nexus_forever_group), transcribed from NexusForever's EF Core migration
-- (NexusForever.Database.Group/Migrations/20250713123550_HelloWorld.cs, game_rework 65773cff), without its
-- InternalMessage outbox. For tests on a disposable MariaDB only: real databases are created by NexusForever's
-- migrations.

CREATE TABLE `__EFMigrationsHistory` (
  `MigrationId` varchar(150) NOT NULL,
  `ProductVersion` varchar(32) NOT NULL,
  PRIMARY KEY (`MigrationId`)
);
INSERT INTO `__EFMigrationsHistory` VALUES ('20250713123550_HelloWorld', '9.0.6');

CREATE TABLE `character` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `realmName` longtext NOT NULL,
  `name` longtext NOT NULL,
  `sex` tinyint unsigned NOT NULL,
  `race` tinyint unsigned NOT NULL,
  `class` tinyint unsigned NOT NULL,
  `path` tinyint unsigned NOT NULL,
  `faction` int unsigned NOT NULL,
  `currentRealm` smallint unsigned NOT NULL,
  `worldZoneId` smallint unsigned NOT NULL,
  `mapId` int unsigned NOT NULL,
  `positionX` float NOT NULL,
  `positionY` float NOT NULL,
  `positionZ` float NOT NULL,
  `statsDirty` tinyint(1) NOT NULL DEFAULT 0,
  `realmDirty` tinyint(1) NOT NULL DEFAULT 0,
  PRIMARY KEY (`characterId`, `realmId`)
);

CREATE TABLE `group` (
  `groupId` bigint unsigned NOT NULL AUTO_INCREMENT,
  `flags` int unsigned NOT NULL,
  `lootRule` tinyint unsigned NOT NULL,
  `lootRuleThreshold` tinyint unsigned NOT NULL,
  `lootThreshold` tinyint unsigned NOT NULL,
  `lootRuleHarvest` tinyint unsigned NOT NULL,
  `match` char(36) CHARACTER SET ascii COLLATE ascii_general_ci NULL,
  `matchTeam` int NULL,
  PRIMARY KEY (`groupId`),
  UNIQUE KEY `IX_group_match_matchTeam` (`match`, `matchTeam`)
);

CREATE TABLE `character_property` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `property` tinyint unsigned NOT NULL,
  `value` float NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `property`),
  KEY `IX_character_property_characterId_realmId` (`characterId`, `realmId`),
  CONSTRAINT `FK_character_property_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE
);

CREATE TABLE `character_stat` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `stat` tinyint unsigned NOT NULL,
  `value` float NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `stat`),
  KEY `IX_character_stat_characterId_realmId` (`characterId`, `realmId`),
  CONSTRAINT `FK_character_stat_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE
);

CREATE TABLE `group_invite` (
  `groupId` bigint unsigned NOT NULL,
  `inviteeCharacterId` bigint unsigned NOT NULL,
  `inviteeRealmId` smallint unsigned NOT NULL,
  `InviterCharacterId` bigint unsigned NOT NULL,
  `inviterRealmId` smallint unsigned NOT NULL,
  `expiration` datetime(6) NOT NULL,
  PRIMARY KEY (`groupId`, `inviteeCharacterId`, `inviteeRealmId`),
  KEY `IX_group_invite_groupId` (`groupId`),
  UNIQUE KEY `IX_group_invite_inviteeCharacterId_inviteeRealmId` (`inviteeCharacterId`, `inviteeRealmId`),
  CONSTRAINT `FK_group_invite_character_inviteeCharacterId_inviteeRealmId` FOREIGN KEY (`inviteeCharacterId`, `inviteeRealmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_group_invite_group_groupId` FOREIGN KEY (`groupId`) REFERENCES `group` (`groupId`) ON DELETE CASCADE
);

CREATE TABLE `group_marker` (
  `groupId` bigint unsigned NOT NULL,
  `marker` int NOT NULL,
  `unitId` int unsigned NOT NULL,
  PRIMARY KEY (`groupId`, `marker`),
  KEY `IX_group_marker_groupId` (`groupId`),
  UNIQUE KEY `IX_group_marker_groupId_unitId` (`groupId`, `unitId`),
  CONSTRAINT `FK_group_marker_group_groupId` FOREIGN KEY (`groupId`) REFERENCES `group` (`groupId`) ON DELETE CASCADE
);

CREATE TABLE `group_member` (
  `groupId` bigint unsigned NOT NULL,
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `index` int unsigned NOT NULL,
  `flags` int unsigned NOT NULL,
  `positionDirty` tinyint(1) NOT NULL DEFAULT 0,
  PRIMARY KEY (`groupId`, `characterId`, `realmId`),
  KEY `IX_group_member_characterId_realmId` (`characterId`, `realmId`),
  KEY `IX_group_member_groupId` (`groupId`),
  UNIQUE KEY `IX_group_member_groupId_index` (`groupId`, `index`),
  CONSTRAINT `FK_group_member_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_group_member_group_groupId` FOREIGN KEY (`groupId`) REFERENCES `group` (`groupId`) ON DELETE CASCADE
);

CREATE TABLE `group_request` (
  `groupId` bigint unsigned NOT NULL,
  `requesterCharacterId` bigint unsigned NOT NULL,
  `requesterRealmId` smallint unsigned NOT NULL,
  `requesteeCharacterId` bigint unsigned NOT NULL,
  `requesteeRealmId` smallint unsigned NOT NULL,
  `requestType` int NOT NULL,
  `expiration` datetime(6) NOT NULL,
  PRIMARY KEY (`groupId`),
  UNIQUE KEY `IX_group_request_requesteeCharacterId_requesteeRealmId` (`requesteeCharacterId`, `requesteeRealmId`),
  UNIQUE KEY `IX_group_request_requesterCharacterId_requesterRealmId` (`requesterCharacterId`, `requesterRealmId`),
  CONSTRAINT `FK_group_request_character_requesteeCharacterId_requesteeRealmId` FOREIGN KEY (`requesteeCharacterId`, `requesteeRealmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_group_request_character_requesterCharacterId_requesterRealmId` FOREIGN KEY (`requesterCharacterId`, `requesterRealmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_group_request_group_groupId` FOREIGN KEY (`groupId`) REFERENCES `group` (`groupId`) ON DELETE CASCADE
);

CREATE TABLE `character_group` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `groupId` bigint unsigned NOT NULL,
  `index` int unsigned NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `groupId`),
  KEY `IX_character_group_characterId_realmId` (`characterId`, `realmId`),
  UNIQUE KEY `IX_character_group_characterId_realmId_index` (`characterId`, `realmId`, `index`),
  UNIQUE KEY `IX_character_group_groupId_characterId_realmId` (`groupId`, `characterId`, `realmId`),
  CONSTRAINT `CK_character_group_onlytwogroups` CHECK (`index` < 2),
  CONSTRAINT `FK_character_group_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_character_group_group_member_groupId_characterId_realmId` FOREIGN KEY (`groupId`, `characterId`, `realmId`)
    REFERENCES `group_member` (`groupId`, `characterId`, `realmId`) ON DELETE CASCADE
);

CREATE TABLE `group_leader` (
  `groupId` bigint unsigned NOT NULL,
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  PRIMARY KEY (`groupId`),
  UNIQUE KEY `IX_group_leader_groupId_characterId_realmId` (`groupId`, `characterId`, `realmId`),
  CONSTRAINT `FK_group_leader_group_groupId` FOREIGN KEY (`groupId`) REFERENCES `group` (`groupId`) ON DELETE CASCADE,
  CONSTRAINT `FK_group_leader_group_member_groupId_characterId_realmId` FOREIGN KEY (`groupId`, `characterId`, `realmId`)
    REFERENCES `group_member` (`groupId`, `characterId`, `realmId`) ON DELETE CASCADE
);
