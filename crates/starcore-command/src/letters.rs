//! The letters the `send` commands post: the world server, which holds the mail, takes the orders and answers them.

use tokio::sync::{mpsc, oneshot};

/// A letter to post to a character, in the game or not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LetterOrder {
    /// The character's name, in any case.
    pub recipient: String,
    pub subject: String,
    pub message: String,
    pub credits: u64,
    /// `Item2` id and count of the items to create.
    pub items: Vec<(u32, u32)>,
}

/// Why a letter was not posted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetterRefusal {
    NoCharacter,
    UnknownItem(u32),
    /// More stacks than a letter carries.
    TooManyItems,
    TextTooLong,
    /// The database did not take it.
    Failed,
}

/// An order and where its answer goes: the recipient's name as it is written, when the letter is posted.
#[derive(Debug)]
pub struct Posting {
    pub order: LetterOrder,
    pub answer: oneshot::Sender<Result<String, LetterRefusal>>,
}

/// Where the commands leave their letters.
pub type LetterCounter = mpsc::Sender<Posting>;

/// The two ends of the counter: for [`crate::Commands::with_letters`] and for the world server.
pub fn letter_counter() -> (LetterCounter, mpsc::Receiver<Posting>) {
    mpsc::channel(16)
}
