//! NexusForever's role-based access control (RBAC), as stored in the auth database: `role` (with flags),
//! `role_permission`, `account_role`, `account_permission` and the `permission` list.

use std::collections::BTreeSet;

/// Role flag: the role has the permissions listed in `role_permission`.
pub const ROLE_INCLUSIVE: u32 = 0x01;
/// Role flag: the role has every permission except those listed in `role_permission`.
pub const ROLE_EXCLUSIVE: u32 = 0x02;

/// Roles seeded by NexusForever's migrations.
pub mod role {
    pub const PLAYER: u32 = 1;
    pub const GAME_MASTER: u32 = 2;
    pub const ADMINISTRATOR: u32 = 3;
    pub const CONSOLE: u32 = 4;
    pub const WEB_SOCKET: u32 = 5;
}

/// Permissions StarCore checks (NexusForever's `Permission` enum).
pub mod permission {
    /// No permission needed.
    pub const NONE: u32 = 0;
    pub const ACCOUNT: u32 = 1;
    pub const ACCOUNT_CREATE: u32 = 2;
    pub const ACCOUNT_DELETE: u32 = 3;
    pub const HELP: u32 = 4;
    pub const ITEM_ADD: u32 = 6;
    pub const CHARACTER: u32 = 20;
    pub const CHARACTER_XP: u32 = 21;
    pub const CHARACTER_LEVEL: u32 = 22;
    pub const CURRENCY: u32 = 23;
    pub const CURRENCY_CHARACTER: u32 = 27;
    pub const CURRENCY_CHARACTER_ADD: u32 = 28;
    pub const CURRENCY_CHARACTER_LIST: u32 = 29;
    pub const ITEM: u32 = 59;
    pub const QUEST: u32 = 76;
    pub const QUEST_ADD: u32 = 77;
    pub const QUEST_ACHIEVE: u32 = 78;
    pub const QUEST_ACHIEVE_OBJECTIVE: u32 = 79;
    pub const QUEST_OBJECTIVE: u32 = 80;
    pub const QUEST_KILL: u32 = 81;
    pub const REALM: u32 = 82;
    pub const REALM_SHUTDOWN: u32 = 107;
    pub const REALM_SHUTDOWN_START: u32 = 108;
    pub const REALM_SHUTDOWN_CANCEL: u32 = 109;
    pub const QUEST_LIST: u32 = 110;
    /// Logging out of the game takes no time (no 30 second countdown).
    pub const INSTANT_LOGOUT: u32 = 10000;
    /// Signature (subscriber) account tier.
    pub const SIGNATURE: u32 = 10001;
    /// Game master: bypasses the login queue, shows the GM flag.
    pub const GM_FLAG: u32 = 10003;

    /// Every permission above except [`NONE`] (NexusForever seeds them all in its `permission` table).
    pub const ALL: [u32; 27] = [
        ACCOUNT,
        ACCOUNT_CREATE,
        ACCOUNT_DELETE,
        HELP,
        ITEM_ADD,
        CHARACTER,
        CHARACTER_XP,
        CHARACTER_LEVEL,
        CURRENCY,
        CURRENCY_CHARACTER,
        CURRENCY_CHARACTER_ADD,
        CURRENCY_CHARACTER_LIST,
        ITEM,
        QUEST,
        QUEST_ADD,
        QUEST_ACHIEVE,
        QUEST_ACHIEVE_OBJECTIVE,
        QUEST_OBJECTIVE,
        QUEST_KILL,
        REALM,
        REALM_SHUTDOWN,
        REALM_SHUTDOWN_START,
        REALM_SHUTDOWN_CANCEL,
        QUEST_LIST,
        INSTANT_LOGOUT,
        SIGNATURE,
        GM_FLAG,
    ];
}

/// A role and the permissions listed for it in `role_permission`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleDefinition {
    pub id: u32,
    pub flags: u32,
    pub permissions: Vec<u32>,
}

/// The permissions an account holds, like NexusForever's `AccountRBACManager.HasPermission`: those of its roles
/// (inclusive roles grant their list, exclusive roles every known permission but their list) and its own.
///
/// `known` is the `permission` table: NexusForever refuses to load unknown ids, StarCore ignores them.
pub fn effective_permissions(roles: &[RoleDefinition], own: &[u32], known: &BTreeSet<u32>) -> BTreeSet<u32> {
    let mut permissions: BTreeSet<u32> = own.iter().copied().filter(|p| known.contains(p)).collect();
    for role in roles {
        if role.flags & ROLE_INCLUSIVE != 0 {
            permissions.extend(role.permissions.iter().copied().filter(|p| known.contains(p)));
        } else if role.flags & ROLE_EXCLUSIVE != 0 {
            permissions.extend(known.iter().copied().filter(|p| !role.permissions.contains(p)));
        }
    }
    permissions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inclusive_exclusive_and_own_permissions() {
        let known: BTreeSet<u32> = [1, 2, 3, permission::SIGNATURE].into();
        let player = RoleDefinition { id: role::PLAYER, flags: ROLE_INCLUSIVE, permissions: vec![1, 99] };
        let admin = RoleDefinition { id: role::ADMINISTRATOR, flags: ROLE_EXCLUSIVE, permissions: vec![2] };
        assert_eq!(effective_permissions(std::slice::from_ref(&player), &[], &known), [1].into());
        assert_eq!(effective_permissions(std::slice::from_ref(&player), &[3, 42], &known), [1, 3].into());
        assert_eq!(effective_permissions(&[admin], &[], &known), [1, 3, permission::SIGNATURE].into());
        let none = RoleDefinition { id: 9, flags: 0, permissions: vec![1] };
        assert!(effective_permissions(&[none], &[], &known).is_empty());
    }
}
