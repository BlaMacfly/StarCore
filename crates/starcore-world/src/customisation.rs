//! Character customisation (NexusForever's `CustomisationManager`): which label and value choices are valid for a
//! race, sex and faction, and which item looks (`character_appearance`) they produce.
//!
//! The tables: `CharacterCustomizationLabel` (a label and its faction, 0 for both), `CharacterCustomizationSelection`
//! (the valid label/value pairs) and `CharacterCustomization` (looks: for a race and sex, or a sex alone, a label and
//! value, optionally a second label and value, give a display id in an item slot).

use starcore_data::{DataError, GameTable};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// `CharacterCustomisationEntryFlags`.
const FLAG_DISABLED: u32 = 0x01;
const FLAG_ENABLED: u32 = 0x02;
/// The race's own entry, which the client does not send (it follows from the race and faction).
const FLAG_RACE: u32 = 0x04;

/// A `CharacterCustomization` row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CustomisationEntry {
    pub race: u32,
    pub sex: u32,
    pub item_slot: u32,
    pub item_display_id: u32,
    pub flags: u32,
    pub labels: [u32; 2],
    pub values: [u32; 2],
}

impl CustomisationEntry {
    /// The entry as NexusForever registers it, or `None` when it is skipped (disabled, or not enabled: the client
    /// checks both flags). Entries with only a second label and value are registered with them as the first.
    fn registered(mut self) -> Option<Self> {
        if self.flags & FLAG_DISABLED != 0 || self.flags & FLAG_ENABLED == 0 {
            return None;
        }
        if self.labels[0] == 0 {
            self.labels = [self.labels[1], 0];
            self.values = [self.values[1], 0];
        }
        Some(self)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Customisation {
    /// `CharacterCustomizationLabel.faction2Id` by label.
    label_factions: HashMap<u32, u32>,
    /// Valid (label, value) pairs.
    selections: HashSet<(u32, u32)>,
    /// (race, faction) pairs that have a race entry.
    race_factions: HashSet<(u32, u32)>,
    /// For each (race, sex), the entries by their first (label, value), in table order.
    collections: HashMap<(u32, u32), Looks>,
}

/// Entries by their first (label, value), in table order.
type Looks = HashMap<(u32, u32), Vec<CustomisationEntry>>;

impl Customisation {
    pub fn load(tbl_dir: &Path) -> Result<Self, DataError> {
        let open = |name: &str| GameTable::open(&tbl_dir.join(format!("{name}.tbl")));

        let table = open("CharacterCustomizationLabel")?;
        let faction = table.column("faction2Id")?;
        let labels: Vec<(u32, u32)> = table.rows().map(|row| (row.id(), row.get(faction))).collect();

        let table = open("CharacterCustomizationSelection")?;
        let (label, value) = (table.column("characterCustomizationLabelId")?, table.column("value")?);
        let selections: Vec<(u32, u32, u32)> =
            table.rows().map(|row| (row.id(), row.get(label), row.get(value))).collect();

        let table = open("CharacterCustomization")?;
        let columns = (
            table.column("raceId")?,
            table.column("gender")?,
            table.column("itemSlotId")?,
            table.column("itemDisplayId")?,
            table.column("flags")?,
            table.column("characterCustomizationLabelId00")?,
            table.column("characterCustomizationLabelId01")?,
            table.column("value00")?,
            table.column("value01")?,
        );
        let entries: Vec<CustomisationEntry> = table
            .rows()
            .map(|row| CustomisationEntry {
                race: row.get(columns.0),
                sex: row.get(columns.1),
                item_slot: row.get(columns.2),
                item_display_id: row.get(columns.3),
                flags: row.get(columns.4),
                labels: [row.get(columns.5), row.get(columns.6)],
                values: [row.get(columns.7), row.get(columns.8)],
            })
            .collect();
        Ok(Self::new(&labels, &selections, &entries))
    }

    /// Builds the lookups from the rows: labels (id, faction), selections (id, label, value), entries in table order.
    pub fn new(labels: &[(u32, u32)], selections: &[(u32, u32, u32)], entries: &[CustomisationEntry]) -> Self {
        let label_factions: HashMap<u32, u32> = labels.iter().copied().collect();
        // NexusForever quirk kept: "client also skips entry 1".
        let selections =
            selections.iter().filter(|(id, ..)| *id != 1).map(|&(_, label, value)| (label, value)).collect();

        let registered: Vec<CustomisationEntry> = entries.iter().filter_map(|e| e.registered()).collect();
        // Race entries are keyed by the faction of their label (NexusForever fails to start on an unknown label;
        // StarCore leaves such an entry out).
        let race_factions = entries
            .iter()
            .filter(|e| e.flags & FLAG_RACE != 0)
            .filter_map(|e| e.registered())
            .filter_map(|e| label_factions.get(&e.labels[0]).map(|&faction| (e.race, faction)))
            .collect();

        // Each (race, sex) gets its entries plus the entries of its sex alone that it does not redefine.
        let mut by_race_sex: Vec<((u32, u32), Vec<CustomisationEntry>)> = Vec::new();
        for entry in registered.iter().filter(|e| e.race != 0) {
            match by_race_sex.iter_mut().find(|(key, _)| *key == (entry.race, entry.sex)) {
                Some((_, list)) => list.push(*entry),
                None => by_race_sex.push(((entry.race, entry.sex), vec![*entry])),
            }
        }
        let mut collections = HashMap::new();
        for ((race, sex), own) in by_race_sex {
            let fallback = registered
                .iter()
                .filter(|e| e.race == 0 && e.sex == sex)
                .filter(|e| !own.iter().any(|o| o.labels == e.labels && o.values == e.values));
            let mut primary = Looks::new();
            for entry in own.iter().chain(fallback) {
                primary.entry((entry.labels[0], entry.values[0])).or_default().push(*entry);
            }
            collections.insert((race, sex), primary);
        }
        Self { label_factions, selections, race_factions, collections }
    }

    /// NexusForever's `CustomisationManager.Validate`.
    pub fn validate(&self, race: u32, sex: u32, faction: u32, customisations: &[(u32, u32)]) -> bool {
        if !self.race_factions.contains(&(race, faction)) || !self.collections.contains_key(&(race, sex)) {
            return false;
        }
        customisations.iter().all(|&(label, value)| {
            self.selections.contains(&(label, value))
                && self.label_factions.get(&label).is_none_or(|&f| f == 0 || f == faction)
        })
    }

    /// The looks the choices produce, as (item slot, display id), like NexusForever's `GetItemVisuals`: for each
    /// choice, the entries whose second label and value are also chosen, then the entry with only this label and
    /// value, one per slot. `None` for a race and sex without customisation (NexusForever throws).
    pub fn item_visuals(&self, race: u32, sex: u32, customisations: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        let collection = self.collections.get(&(race, sex))?;
        let mut visuals = Vec::new();
        for &(label, value) in customisations {
            let Some(entries) = collection.get(&(label, value)) else {
                continue;
            };
            let secondary =
                entries.iter().filter(|e| e.labels[1] != 0 && customisations.contains(&(e.labels[1], e.values[1])));
            let primary = entries.iter().find(|e| e.labels[1] == 0 && e.values[1] == 0);
            let mut slots = HashSet::new();
            for entry in secondary.chain(primary) {
                if slots.insert(entry.item_slot) {
                    visuals.push((entry.item_slot, entry.item_display_id));
                }
            }
        }
        Some(visuals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUMAN: u32 = 1;
    const MALE: u32 = 0;
    const EXILE: u32 = 167;
    const DOMINION: u32 = 166;

    fn entry(
        race: u32,
        sex: u32,
        slot: u32,
        display: u32,
        flags: u32,
        labels: [u32; 2],
        values: [u32; 2],
    ) -> CustomisationEntry {
        CustomisationEntry { race, sex, item_slot: slot, item_display_id: display, flags, labels, values }
    }

    fn data() -> Customisation {
        // Label 1 (skin) for everyone, label 2 (exile tattoo) for exiles only, label 30 the race label.
        let labels = [(1, 0), (2, EXILE), (30, EXILE)];
        let selections = [(1, 23, 2), (2, 1, 1), (3, 1, 2), (4, 2, 1), (5, 30, 1)];
        let entries = [
            entry(HUMAN, MALE, 0, 0, FLAG_ENABLED | FLAG_RACE, [30, 0], [1, 0]),
            entry(HUMAN, MALE, 20, 100, FLAG_ENABLED, [1, 0], [1, 0]),
            entry(HUMAN, MALE, 21, 101, FLAG_ENABLED, [1, 0], [1, 0]),
            // Second label: only with label 2 = 1.
            entry(HUMAN, MALE, 20, 150, FLAG_ENABLED, [1, 2], [1, 1]),
            // Disabled, and enabled-flag missing: skipped.
            entry(HUMAN, MALE, 22, 102, FLAG_ENABLED | FLAG_DISABLED, [1, 0], [2, 0]),
            entry(HUMAN, MALE, 23, 103, 0, [1, 0], [2, 0]),
            // Only a second label: registered as the first.
            entry(HUMAN, MALE, 24, 104, FLAG_ENABLED, [0, 2], [0, 1]),
            // Sex fallback: used for (1, 2) only, the race redefines nothing there.
            entry(0, MALE, 25, 105, FLAG_ENABLED, [1, 0], [2, 0]),
            entry(0, MALE, 26, 106, FLAG_ENABLED, [1, 0], [1, 0]),
        ];
        Customisation::new(&labels, &selections, &entries)
    }

    #[test]
    fn validation_follows_nexusforever() {
        let data = data();
        assert!(data.validate(HUMAN, MALE, EXILE, &[(1, 1), (2, 1)]));
        assert!(!data.validate(HUMAN, MALE, DOMINION, &[(1, 1)]), "no race entry for this faction");
        assert!(!data.validate(HUMAN, 1, EXILE, &[(1, 1)]), "no customisation for this sex");
        assert!(!data.validate(HUMAN, MALE, EXILE, &[(1, 9)]), "unknown selection");
        assert!(!data.validate(HUMAN, MALE, EXILE, &[(23, 2)]), "selection 1 is skipped");
        let mut dominion = data.clone();
        dominion.race_factions.insert((HUMAN, DOMINION));
        assert!(!dominion.validate(HUMAN, MALE, DOMINION, &[(2, 1)]), "label of the other faction");
    }

    #[test]
    fn looks_follow_nexusforever() {
        let data = data();
        // (1, 1): the second-label entry takes slot 20, so the plain entry (also slot 20) is left out; only the first
        // plain entry counts, so slot 21 never shows. The sex entry for (1, 1) is redefined by the race: unused.
        assert_eq!(data.item_visuals(HUMAN, MALE, &[(1, 1), (2, 1)]).unwrap(), [(20, 150), (24, 104)]);
        assert_eq!(data.item_visuals(HUMAN, MALE, &[(1, 1)]).unwrap(), [(20, 100)]);
        assert_eq!(data.item_visuals(HUMAN, MALE, &[(1, 2)]).unwrap(), [(25, 105)]);
        assert_eq!(data.item_visuals(HUMAN, 1, &[(1, 1)]), None);
    }
}
