//! Realm selection: the first realm of the `server` table whose world server accepts TCP connections.
//!
//! NexusForever's auth server keeps the realm list in memory, reloads it every 60 seconds and marks each realm online
//! or offline by connecting to it every 15 seconds. StarCore checks when a client logs in instead, which gives the same
//! answer without a background task.

use starcore_database::{Realm, RealmMessageRow};
use starcore_protocol::messages::auth::RealmMessage;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;
use tokio::net::TcpStream;

/// A realm that answered, with the address to give the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlineRealm {
    pub realm: Realm,
    pub address: Ipv4Addr,
}

/// The realm's IPv4 address: the client only takes 4 bytes. A host name resolves to its first IPv4 address.
pub async fn resolve(host: &str) -> Option<Ipv4Addr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => Some(v4),
            IpAddr::V6(_) => None,
        };
    }
    tokio::net::lookup_host((host, 0)).await.ok()?.find_map(|address| match address.ip() {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(_) => None,
    })
}

/// The realm's address if its world server accepts a connection within `timeout`.
pub async fn check_online(realm: &Realm, timeout: Duration) -> Option<Ipv4Addr> {
    let Some(address) = resolve(&realm.host).await else {
        tracing::warn!(realm = realm.id, host = %realm.host, "realm host has no IPv4 address");
        return None;
    };
    match tokio::time::timeout(timeout, TcpStream::connect((address, realm.port))).await {
        Ok(Ok(_)) => Some(address),
        _ => {
            tracing::debug!(realm = realm.id, %address, port = realm.port, "realm offline");
            None
        }
    }
}

/// The first realm, in id order, whose world server accepts a connection within `timeout`.
pub async fn first_online(realms: Vec<Realm>, timeout: Duration) -> Option<OnlineRealm> {
    for realm in realms {
        if let Some(address) = check_online(&realm, timeout).await {
            return Some(OnlineRealm { realm, address });
        }
    }
    None
}

/// The texts each realm message carries at least: one for every language of the client. NexusForever's `Language`
/// numbers them from 1 (English, German, French, then Chinese, 5), and the client reads the text of its own.
const CLIENT_LANGUAGES: usize = 5;

/// Realm messages as the client expects them (NexusForever's `ServerMessageInfo`): one entry per index, each holding
/// a list of texts indexed by language, with empty strings for missing languages.
///
/// Deliberate difference: every list goes up to the client's last language. NexusForever stops at the last one the
/// `server_message` table has (German, as it comes), but the character screen of the 16042 client reads the text of its
/// language without checking the list's length: the French client reads past the end, and may crash. It shows the first
/// text when its own is empty.
pub fn realm_messages(rows: &[RealmMessageRow]) -> Vec<RealmMessage> {
    let mut indexes: Vec<u8> = rows.iter().map(|row| row.index).collect();
    indexes.sort_unstable();
    indexes.dedup();
    indexes
        .into_iter()
        .map(|index| {
            let group: Vec<&RealmMessageRow> = rows.iter().filter(|row| row.index == index).collect();
            let last = group.iter().map(|row| usize::from(row.language) + 1).max().unwrap_or(0);
            let count = last.max(CLIENT_LANGUAGES);
            let mut messages = vec![String::new(); count];
            for row in group {
                messages[usize::from(row.language)] = row.message.clone();
            }
            RealmMessage { index: index.into(), messages }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_messages_by_index_and_language() {
        let row = |index, language, message: &str| RealmMessageRow { index, language, message: message.into() };
        let rows = [row(2, 1, "Willkommen"), row(1, 0, "Hello"), row(2, 0, "Welcome"), row(1, 2, "Bonjour")];
        let messages = realm_messages(&rows);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].index, 1);
        // Every client finds a text for its language, the French (2) and Chinese (4) ones included.
        assert_eq!(messages[0].messages, ["Hello", "", "Bonjour", "", ""]);
        assert_eq!(messages[1].messages, ["Welcome", "Willkommen", "", "", ""]);

        let beyond = realm_messages(&[row(1, 6, "Hola")]);
        assert_eq!(beyond[0].messages, ["", "", "", "", "", "", "Hola"]);
        assert!(realm_messages(&[]).is_empty());
    }

    #[tokio::test]
    async fn resolves_ipv4_only() {
        assert_eq!(resolve("127.0.0.1").await, Some(Ipv4Addr::LOCALHOST));
        assert_eq!(resolve("::1").await, None);
    }

    #[tokio::test]
    async fn picks_the_first_realm_that_answers() {
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        let open = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open_port = open.local_addr().unwrap().port();
        let realm = |id, port| Realm { id, name: format!("Realm {id}"), host: "127.0.0.1".into(), port, realm_type: 0 };

        let online = first_online(vec![realm(1, closed_port), realm(2, open_port)], Duration::from_secs(2)).await;
        assert_eq!(online.map(|r| r.realm.id), Some(2));
        assert_eq!(first_online(vec![realm(1, closed_port)], Duration::from_secs(2)).await, None);
    }
}
