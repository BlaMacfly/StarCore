//! What a command writes.

use starcore_locale::Language;

/// One line of a command's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Written as an error (NexusForever's `SendError`).
    pub error: bool,
    pub text: String,
}

/// What a command asks the game to do to the player who typed it: the command system knows nothing of the world, the
/// game session does it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// `item add`: `Inventory.ItemCreate` into the inventory, with the cheat reason.
    ItemAdd { item_id: u32, quantity: u32, charges: u32 },
    /// `character xp`: `XpManager.GrantXp`, with the cheat reason.
    CharacterXp { amount: u32 },
    /// `character level`: `XpManager.SetLevel`.
    CharacterLevel { level: u32 },
    /// `currency character add`: `CurrencyManager.CurrencyAddAmount`, as loot.
    CurrencyAdd { currency: u32, amount: u32 },
    /// `quest list`: the quests under way.
    QuestList,
    /// `quest add`: `QuestManager.QuestAdd`, without the checks of a quest taken in the game.
    QuestAdd { quest_id: u32 },
    /// `quest achieve`: every objective of a quest under way done.
    QuestAchieve { quest_id: u32 },
    /// `quest achieveobjective`: one objective of a quest under way done, by its place in the quest.
    QuestAchieveObjective { quest_id: u32, index: u32 },
    /// `quest objective`: `QuestManager.ObjectiveUpdate`, the objectives of a type and data moved on by `progress`.
    QuestObjective { kind: u32, data: u32, progress: u32 },
    /// `quest kill`: the kill objectives of a creature moved on, as if it had been killed `quantity` times.
    QuestKill { creature_id: u32, quantity: u32 },
}

/// The output of one command line, in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub language: Language,
    pub lines: Vec<Line>,
    /// For the game session, in order, before the lines are shown.
    pub actions: Vec<Action>,
    /// The command's names as typed, without its parameters (empty if no command was reached): for logs, which must
    /// not show parameters such as passwords.
    pub path: String,
}

impl Output {
    pub fn new(language: Language) -> Self {
        Self { language, lines: Vec::new(), actions: Vec::new(), path: String::new() }
    }

    pub fn info(&mut self, text: String) {
        self.lines.push(Line { error: false, text });
    }

    pub fn error(&mut self, text: String) {
        self.lines.push(Line { error: true, text });
    }

    /// Whether the command failed: it wrote an error.
    pub fn failed(&self) -> bool {
        self.lines.iter().any(|line| line.error)
    }

    /// Every line, each ended by `end` (TrinityCore's SOAP output ends its lines with `"\r\n"`).
    pub fn text(&self, end: &str) -> String {
        self.lines.iter().flat_map(|line| [line.text.as_str(), end]).collect()
    }
}
