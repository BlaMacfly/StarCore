-- NexusForever's friendship schema (nexus_forever_friendship), transcribed from NexusForever's EF Core migration
-- (NexusForever.Database.Friendship/Migrations/20260508031521_HelloWorld.cs, game_rework 65773cff), without its
-- InternalMessage outbox. For tests on a disposable MariaDB only: real databases are created by NexusForever's
-- migrations.

CREATE TABLE `__EFMigrationsHistory` (
  `MigrationId` varchar(150) NOT NULL,
  `ProductVersion` varchar(32) NOT NULL,
  PRIMARY KEY (`MigrationId`)
);
INSERT INTO `__EFMigrationsHistory` VALUES ('20260508031521_HelloWorld', '9.0.9');

CREATE TABLE `account` (
  `accountId` int unsigned NOT NULL AUTO_INCREMENT,
  `email` varchar(255) NULL,
  `nickname` varchar(255) NULL,
  `status` longtext NULL,
  `presence` int NOT NULL,
  `blockAccountFriendRequests` tinyint(1) NOT NULL,
  `invitePrivilegesSuspended` tinyint(1) NOT NULL,
  `activeCharacterId` bigint unsigned NULL,
  `activeRealmId` smallint unsigned NULL,
  `lastOnline` datetime(6) NULL,
  PRIMARY KEY (`accountId`),
  UNIQUE KEY `IX_account_activeCharacterId_activeRealmId` (`activeCharacterId`, `activeRealmId`),
  UNIQUE KEY `IX_account_email` (`email`),
  UNIQUE KEY `IX_account_nickname` (`nickname`)
);

CREATE TABLE `character` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `realmName` longtext NULL,
  `name` longtext NULL,
  `AccountId` int unsigned NOT NULL,
  `race` tinyint unsigned NOT NULL,
  `class` tinyint unsigned NOT NULL,
  `path` tinyint unsigned NOT NULL,
  `faction` int unsigned NOT NULL,
  `worldZoneId` smallint unsigned NOT NULL,
  `worldId` int unsigned NOT NULL,
  `lastOnline` datetime(6) NULL,
  PRIMARY KEY (`characterId`, `realmId`),
  KEY `IX_character_AccountId` (`AccountId`),
  CONSTRAINT `FK_character_account_AccountId` FOREIGN KEY (`AccountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE
);

CREATE TABLE `friendship_account` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `inviterAccountId` int unsigned NOT NULL,
  `inviteeAccountId` int unsigned NOT NULL,
  `note` longtext NULL,
  PRIMARY KEY (`id`),
  CONSTRAINT `FK_friendship_account_account_inviteeAccountId` FOREIGN KEY (`inviteeAccountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE,
  CONSTRAINT `FK_friendship_account_account_inviterAccountId` FOREIGN KEY (`inviterAccountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE
);

CREATE TABLE `friendship_account_invite` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `inviteeAccountId` int unsigned NOT NULL,
  `inviterAccountId` int unsigned NOT NULL,
  `seen` tinyint(1) NOT NULL,
  `note` longtext NULL,
  `expiration` datetime(6) NOT NULL,
  PRIMARY KEY (`id`),
  CONSTRAINT `FK_friendship_account_invite_account_inviteeAccountId` FOREIGN KEY (`inviteeAccountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE,
  CONSTRAINT `FK_friendship_account_invite_account_inviterAccountId` FOREIGN KEY (`inviterAccountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE
);

CREATE TABLE `character_stat` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `stat` tinyint unsigned NOT NULL,
  `value` float NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `stat`),
  CONSTRAINT `FK_character_stat_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE
);

CREATE TABLE `friendship` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `inviterCharacterId` bigint unsigned NOT NULL,
  `inviterRealmId` smallint unsigned NOT NULL,
  `friendCharacterId` bigint unsigned NOT NULL,
  `friendRealmId` smallint unsigned NOT NULL,
  `note` longtext NULL,
  `type` int NOT NULL,
  PRIMARY KEY (`id`),
  CONSTRAINT `FK_friendship_character_friendCharacterId_friendRealmId` FOREIGN KEY (`friendCharacterId`, `friendRealmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_friendship_character_inviterCharacterId_inviterRealmId` FOREIGN KEY (`inviterCharacterId`, `inviterRealmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE
);

CREATE TABLE `friendship_invite` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `inviteeCharacterId` bigint unsigned NOT NULL,
  `inviteeRealmId` smallint unsigned NOT NULL,
  `inviterCharacterId` bigint unsigned NOT NULL,
  `inviterRealmId` smallint unsigned NOT NULL,
  `seen` tinyint(1) NOT NULL,
  `note` longtext NULL,
  `expiration` datetime(6) NOT NULL,
  PRIMARY KEY (`id`),
  CONSTRAINT `FK_friendship_invite_character_inviteeCharacterId_inviteeRealmId` FOREIGN KEY (`inviteeCharacterId`, `inviteeRealmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_friendship_invite_character_inviterCharacterId_inviterRealmId` FOREIGN KEY (`inviterCharacterId`, `inviterRealmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE
);

CREATE TABLE `account_friend` (
  `accountId` int unsigned NOT NULL,
  `friendAccountId` bigint unsigned NOT NULL,
  PRIMARY KEY (`accountId`, `friendAccountId`),
  UNIQUE KEY `IX_account_friend_friendAccountId` (`friendAccountId`),
  CONSTRAINT `FK_account_friend_account_accountId` FOREIGN KEY (`accountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE,
  CONSTRAINT `FK_account_friend_friendship_account_friendAccountId` FOREIGN KEY (`friendAccountId`) REFERENCES `friendship_account` (`id`) ON DELETE CASCADE
);

CREATE TABLE `account_friend_inverse` (
  `accountId` int unsigned NOT NULL,
  `friendAccountId` bigint unsigned NOT NULL,
  PRIMARY KEY (`accountId`, `friendAccountId`),
  UNIQUE KEY `IX_account_friend_inverse_friendAccountId` (`friendAccountId`),
  CONSTRAINT `FK_account_friend_inverse_account_accountId` FOREIGN KEY (`accountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE,
  CONSTRAINT `FK_account_friend_inverse_friendship_account_friendAccountId` FOREIGN KEY (`friendAccountId`) REFERENCES `friendship_account` (`id`) ON DELETE CASCADE
);

CREATE TABLE `account_friend_invite` (
  `accountId` int unsigned NOT NULL,
  `friendAccountInviteId` bigint unsigned NOT NULL,
  PRIMARY KEY (`accountId`, `friendAccountInviteId`),
  UNIQUE KEY `IX_account_friend_invite_friendAccountInviteId` (`friendAccountInviteId`),
  CONSTRAINT `FK_account_friend_invite_account_accountId` FOREIGN KEY (`accountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE,
  CONSTRAINT `FK_account_friend_invite_friendship_account_invite_friendAccoun~` FOREIGN KEY (`friendAccountInviteId`) REFERENCES `friendship_account_invite` (`id`) ON DELETE CASCADE
);

CREATE TABLE `account_friend_invite_pending` (
  `accountId` int unsigned NOT NULL,
  `friendAccountInviteId` bigint unsigned NOT NULL,
  PRIMARY KEY (`accountId`, `friendAccountInviteId`),
  UNIQUE KEY `IX_account_friend_invite_pending_friendAccountInviteId` (`friendAccountInviteId`),
  CONSTRAINT `FK_account_friend_invite_pending_account_accountId` FOREIGN KEY (`accountId`) REFERENCES `account` (`accountId`) ON DELETE CASCADE,
  CONSTRAINT `FK_account_friend_invite_pending_friendship_account_invite_frie~` FOREIGN KEY (`friendAccountInviteId`) REFERENCES `friendship_account_invite` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_friend` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `friendId` bigint unsigned NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `friendId`),
  UNIQUE KEY `IX_character_friend_friendId` (`friendId`),
  CONSTRAINT `FK_character_friend_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_character_friend_friendship_friendId` FOREIGN KEY (`friendId`) REFERENCES `friendship` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_friend_inverse` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `friendId` bigint unsigned NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `friendId`),
  UNIQUE KEY `IX_character_friend_inverse_friendId` (`friendId`),
  CONSTRAINT `FK_character_friend_inverse_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_character_friend_inverse_friendship_friendId` FOREIGN KEY (`friendId`) REFERENCES `friendship` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_friend_invite` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `friendInviteId` bigint unsigned NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `friendInviteId`),
  UNIQUE KEY `IX_character_friend_invite_friendInviteId` (`friendInviteId`),
  CONSTRAINT `FK_character_friend_invite_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_character_friend_invite_friendship_invite_friendInviteId` FOREIGN KEY (`friendInviteId`) REFERENCES `friendship_invite` (`id`) ON DELETE CASCADE
);

CREATE TABLE `character_friend_invite_pending` (
  `characterId` bigint unsigned NOT NULL,
  `realmId` smallint unsigned NOT NULL,
  `friendInviteId` bigint unsigned NOT NULL,
  PRIMARY KEY (`characterId`, `realmId`, `friendInviteId`),
  UNIQUE KEY `IX_character_friend_invite_pending_friendInviteId` (`friendInviteId`),
  CONSTRAINT `FK_character_friend_invite_pending_character_characterId_realmId` FOREIGN KEY (`characterId`, `realmId`) REFERENCES `character` (`characterId`, `realmId`) ON DELETE CASCADE,
  CONSTRAINT `FK_character_friend_invite_pending_friendship_invite_friendInvi~` FOREIGN KEY (`friendInviteId`) REFERENCES `friendship_invite` (`id`) ON DELETE CASCADE
);
