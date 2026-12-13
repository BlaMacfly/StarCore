//! What a command writes.

use starcore_locale::Language;

/// One line of a command's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Written as an error (NexusForever's `SendError`).
    pub error: bool,
    pub text: String,
}

/// The output of one command line, in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub language: Language,
    pub lines: Vec<Line>,
    /// The command's names as typed, without its parameters (empty if no command was reached): for logs, which must
    /// not show parameters such as passwords.
    pub path: String,
}

impl Output {
    pub fn new(language: Language) -> Self {
        Self { language, lines: Vec::new(), path: String::new() }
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
