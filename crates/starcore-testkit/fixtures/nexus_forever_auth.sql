-- The part of NexusForever's auth schema (nexus_forever_auth) that StarCore uses, transcribed from NexusForever's EF
-- Core model snapshot (NexusForever.Database.Auth/Migrations/AuthContextModelSnapshot.cs, game_rework 65773cff),
-- with its seed rows. For tests on a disposable MariaDB only: real databases are created by NexusForever's migrations.

CREATE TABLE `__EFMigrationsHistory` (
  `MigrationId` varchar(150) NOT NULL,
  `ProductVersion` varchar(32) NOT NULL,
  PRIMARY KEY (`MigrationId`)
);
INSERT INTO `__EFMigrationsHistory` VALUES
  ('20200229014621_HelloWorld', '8.0.4'),
  ('20241129014903_AccountExternalReference', '8.0.4'),
  ('20241129224234_AccountExternalReferenceMultiple', '8.0.4');

CREATE TABLE `account` (
  `id` int(10) unsigned NOT NULL AUTO_INCREMENT,
  `email` varchar(128) NOT NULL DEFAULT '',
  `s` varchar(32) NOT NULL DEFAULT '',
  `v` varchar(512) NOT NULL DEFAULT '',
  `gameToken` varchar(32) NOT NULL DEFAULT '',
  `sessionKey` varchar(32) NOT NULL DEFAULT '',
  `createTime` datetime NOT NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`),
  KEY `email` (`email`),
  KEY `gameToken` (`gameToken`),
  KEY `sessionKey` (`sessionKey`)
);

CREATE TABLE `role` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `flags` int(10) unsigned NOT NULL DEFAULT 0,
  `name` varchar(64) DEFAULT '',
  PRIMARY KEY (`id`)
);
INSERT INTO `role` VALUES (1, 1, 'Player'), (2, 1, 'GameMaster'), (3, 2, 'Administrator'), (4, 2, 'Console'),
  (5, 2, 'WebSocket');

CREATE TABLE `account_role` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `roleId` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `roleId`),
  KEY `IX_account_role_roleId` (`roleId`),
  CONSTRAINT `FK__account_role_id__account_id` FOREIGN KEY (`id`) REFERENCES `account` (`id`) ON DELETE CASCADE,
  CONSTRAINT `FK__account_role_role_id__role_id` FOREIGN KEY (`roleId`) REFERENCES `role` (`id`) ON DELETE CASCADE
);

CREATE TABLE `account_suspension` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `banId` int(10) unsigned NOT NULL AUTO_INCREMENT,
  `startTime` datetime NOT NULL DEFAULT current_timestamp(),
  `endTime` datetime NULL,
  `Reason` longtext NULL,
  PRIMARY KEY (`id`, `banId`),
  KEY `banId` (`banId`),
  CONSTRAINT `FK__account_suspension_account_id__account_id` FOREIGN KEY (`id`) REFERENCES `account` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `server` (
  `id` tinyint(3) unsigned NOT NULL AUTO_INCREMENT,
  `name` varchar(64) NOT NULL DEFAULT 'NexusForever',
  `host` varchar(64) NOT NULL DEFAULT '127.0.0.1',
  `port` smallint(5) unsigned NOT NULL DEFAULT 24000,
  `type` tinyint(3) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`)
);
INSERT INTO `server` VALUES (1, 'NexusForever', '127.0.0.1', 24000, 0);

CREATE TABLE `server_message` (
  `index` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `language` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `message` varchar(256) NOT NULL DEFAULT '',
  PRIMARY KEY (`index`, `language`)
);
INSERT INTO `server_message` VALUES
  (0, 0, 'Welcome to this NexusForever server!\nVisit: https://github.com/NexusForever/NexusForever'),
  (0, 1, 'Willkommen auf diesem NexusForever server!\nBesuch: https://github.com/NexusForever/NexusForever');

CREATE TABLE `permission` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `name` varchar(64) NOT NULL DEFAULT '',
  PRIMARY KEY (`id`)
);
-- A few of NexusForever's seeded permissions (the full list has about two hundred).
INSERT INTO `permission` VALUES (1, 'Category: Account'), (2, 'Command: AccountCreate'), (10001, 'Other: Signature'),
  (10003, 'Other: GMFlag');

CREATE TABLE `role_permission` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `permissionId` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `permissionId`),
  KEY `IX_role_permission_permissionId` (`permissionId`),
  CONSTRAINT `FK__role_permission_id__role_id` FOREIGN KEY (`id`) REFERENCES `role` (`id`) ON DELETE CASCADE,
  CONSTRAINT `FK__role_permission_permission_id__permission_id` FOREIGN KEY (`permissionId`)
    REFERENCES `permission` (`id`) ON DELETE CASCADE
);

CREATE TABLE `account_permission` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `permissionId` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `permissionId`),
  CONSTRAINT `FK__account_permission_id__account_id` FOREIGN KEY (`id`) REFERENCES `account` (`id`) ON DELETE CASCADE
);

CREATE TABLE `account_currency` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `currencyId` tinyint(4) unsigned NOT NULL DEFAULT 0,
  `amount` bigint(20) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `currencyId`),
  CONSTRAINT `FK__account_currency_id__account_id` FOREIGN KEY (`id`) REFERENCES `account` (`id`) ON DELETE CASCADE
);

CREATE TABLE `account_entitlement` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `entitlementId` tinyint(3) unsigned NOT NULL DEFAULT 0,
  `amount` int(10) unsigned NOT NULL DEFAULT 0,
  PRIMARY KEY (`id`, `entitlementId`),
  CONSTRAINT `FK__account_entitlement_id__account_id` FOREIGN KEY (`id`) REFERENCES `account` (`id`)
    ON DELETE CASCADE
);

CREATE TABLE `account_generic_unlock` (
  `id` int(10) unsigned NOT NULL DEFAULT 0,
  `entry` int(10) unsigned NOT NULL DEFAULT 0,
  `timestamp` datetime NOT NULL DEFAULT current_timestamp(),
  PRIMARY KEY (`id`, `entry`),
  CONSTRAINT `FK__account_generic_unlock_id__account_id` FOREIGN KEY (`id`) REFERENCES `account` (`id`)
    ON DELETE CASCADE
);
