-- The part of NexusForever's chat schema (nexus_forever_chat) that StarCore uses, transcribed from NexusForever's EF
-- Core migration (NexusForever.Database.Chat/Migrations/20250804092512_HelloWorld.cs, game_rework 65773cff). For tests
-- on a disposable MariaDB only: real databases are created by NexusForever's migrations.

CREATE TABLE `__EFMigrationsHistory` (
  `MigrationId` varchar(150) NOT NULL,
  `ProductVersion` varchar(32) NOT NULL,
  PRIMARY KEY (`MigrationId`)
);
INSERT INTO `__EFMigrationsHistory` VALUES ('20250804092512_HelloWorld', '9.0.7');

CREATE TABLE `character` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `realmName` longtext NULL,
  `name` longtext NULL,
  `faction` int unsigned NOT NULL,
  `isOnline` tinyint(1) NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`)
);

CREATE TABLE `chat_channel` (
  `chatId` bigint unsigned NOT NULL AUTO_INCREMENT,
  `type` int NOT NULL,
  `name` varchar(255) NULL,
  `password` longtext NULL,
  `referenceType` tinyint unsigned NULL,
  `referenceValue` bigint unsigned NULL,
  PRIMARY KEY (`chatId`),
  UNIQUE KEY `IX_chat_channel_type_name` (`type`, `name`),
  UNIQUE KEY `IX_chat_channel_type_referenceType_referenceValue` (`type`, `referenceType`, `referenceValue`)
);

CREATE TABLE `chat_channel_member` (
  `chatId` bigint unsigned NOT NULL,
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `flags` int NOT NULL,
  PRIMARY KEY (`chatId`, `characterId`, `realmId`),
  KEY `IX_chat_channel_member_characterId_realmId` (`characterId`, `realmId`),
  CONSTRAINT `FK_chat_channel_member_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_chat_channel_member_chat_channel_chatId` FOREIGN KEY (`chatId`)
    REFERENCES `chat_channel` (`chatId`) ON DELETE CASCADE
);

CREATE TABLE `character_chat_channel` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `chatId` bigint unsigned NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `chatId`),
  UNIQUE KEY `IX_character_chat_channel_chatId_characterId_realmId` (`chatId`, `characterId`, `realmId`),
  CONSTRAINT `FK_character_chat_channel_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`)
    REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_character_chat_channel_chat_channel_member_chatId_characterI~` FOREIGN KEY (`chatId`, `characterId`, `realmId`)
    REFERENCES `chat_channel_member` (`chatId`, `characterId`, `realmId`) ON DELETE CASCADE
);

CREATE TABLE `chat_channel_owner` (
  `chatId` bigint unsigned NOT NULL,
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  PRIMARY KEY (`chatId`),
  UNIQUE KEY `IX_chat_channel_owner_chatId_characterId_realmId` (`chatId`, `characterId`, `realmId`),
  CONSTRAINT `FK_chat_channel_owner_chat_channel_chatId` FOREIGN KEY (`chatId`)
    REFERENCES `chat_channel` (`chatId`) ON DELETE CASCADE,
  CONSTRAINT `FK_chat_channel_owner_chat_channel_member_chatId_characterId_re~` FOREIGN KEY (`chatId`, `characterId`, `realmId`)
    REFERENCES `chat_channel_member` (`chatId`, `characterId`, `realmId`) ON DELETE CASCADE
);
