//! A map that enumerates like .NET's `Dictionary<TKey, TValue>`, whose order NexusForever's messages inherit: in
//! insertion order, except that an entry added after removals takes the place of the last one removed (the
//! dictionary's free list is last in, first out). Replacing the value of a key keeps its place.

/// See the module documentation. Meant for a few dozen entries: lookups are linear.
#[derive(Debug, Clone, PartialEq)]
pub struct NetDictionary<K, V> {
    entries: Vec<Option<(K, V)>>,
    free: Vec<usize>,
}

impl<K, V> Default for NetDictionary<K, V> {
    fn default() -> Self {
        Self { entries: Vec::new(), free: Vec::new() }
    }
}

impl<K: PartialEq, V> NetDictionary<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    fn position(&self, key: &K) -> Option<usize> {
        self.entries.iter().position(|entry| entry.as_ref().is_some_and(|(k, _)| k == key))
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.position(key).and_then(|i| self.entries[i].as_ref()).map(|(_, v)| v)
    }

    /// Adds or replaces (the indexer's `dictionary[key] = value`).
    pub fn insert(&mut self, key: K, value: V) {
        if let Some(i) = self.position(&key) {
            self.entries[i] = Some((key, value));
        } else if let Some(i) = self.free.pop() {
            self.entries[i] = Some((key, value));
        } else {
            self.entries.push(Some((key, value)));
        }
    }

    pub fn remove(&mut self, key: &K) -> Option<V> {
        let i = self.position(key)?;
        self.free.push(i);
        self.entries[i].take().map(|(_, v)| v)
    }

    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.entries.iter().flatten().map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.entries.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_like_dotnet() {
        let mut d = NetDictionary::new();
        for (k, v) in [(1, 'a'), (2, 'b'), (3, 'c'), (4, 'd')] {
            d.insert(k, v);
        }
        d.insert(2, 'B');
        assert_eq!(d.values().collect::<String>(), "aBcd", "a replaced value keeps its place");
        d.remove(&1);
        d.remove(&3);
        d.insert(5, 'e');
        d.insert(6, 'f');
        d.insert(7, 'g');
        assert_eq!(d.values().collect::<String>(), "fBedg", "the last freed entry is reused first");
        assert_eq!((d.len(), d.get(&5), d.get(&3)), (5, Some(&'e'), None));
    }
}
