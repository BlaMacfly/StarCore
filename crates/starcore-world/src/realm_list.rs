//! The realm selection screen (NexusForever's `ClientRealmListHandler`).

use starcore_auth::realm::{check_online, realm_messages};
use starcore_database::{AuthStore, DbError};
use starcore_protocol::messages::auth::RealmType;
use starcore_protocol::messages::world::{AccountRealmData, RealmInfo, RealmPopulation, RealmStatus, ServerRealmList};
use std::time::Duration;

/// Every realm of the `server` table, up or down, and the realm messages. This realm is always up; the others are
/// checked with a connection attempt of at most `check_timeout` (NexusForever polls them every 15 seconds).
pub async fn realm_list<S: AuthStore>(
    store: &S,
    own_realm_id: u16,
    check_timeout: Duration,
) -> Result<ServerRealmList, DbError> {
    let mut list = ServerRealmList::default();
    for realm in store.realms().await? {
        let own = u16::from(realm.id) == own_realm_id;
        let status = if own || check_online(&realm, check_timeout).await.is_some() {
            RealmStatus::Up
        } else {
            RealmStatus::Down
        };
        list.realms.push(RealmInfo {
            realm_id: realm.id.into(),
            realm_name: realm.name,
            realm_type: if realm.realm_type == 1 { RealmType::Pvp } else { RealmType::Pve },
            status,
            population: RealmPopulation::Low,
            account_realm_data: AccountRealmData { realm_id: realm.id.into(), ..Default::default() },
            ..Default::default()
        });
    }
    list.messages = realm_messages(&store.realm_messages().await?);
    Ok(list)
}
