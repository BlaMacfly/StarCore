//! The command tree and its walk, like NexusForever's `CommandManager`, `CommandCategory` and `CommandHandler`.
//!
//! A category or command runs only for a context holding its permission (`Permission.None`, 0, needs none). An unknown
//! command and a forbidden one get the same answer, so that commands cannot be discovered by trying them. A category
//! given no sub-command shows its help.
//!
//! Deliberate differences, for readability: the help lists each command once with all its names (NexusForever lists
//! root commands once per name and shows the children in hash order), and a parameter that cannot be read is
//! answered with the invalid parameters message (NexusForever prints the .NET exception).

use crate::output::Output;
use crate::params::{self, Params};
use starcore_database::rbac::permission;
use starcore_locale::tr;
use std::collections::BTreeSet;
use std::time::Duration;

/// A category or a command.
#[derive(Debug)]
pub(crate) struct Node {
    /// The names it answers to, case ignored.
    pub(crate) names: &'static [&'static str],
    pub(crate) permission: u32,
    /// Message id of its description.
    pub(crate) help: &'static str,
    /// It acts on a player in the game (NexusForever's `CommandTarget(typeof(IPlayer))`, on a category or a command):
    /// typed elsewhere, it gets the invalid target answer.
    pub(crate) player_target: bool,
    pub(crate) kind: Kind,
}

#[derive(Debug)]
pub(crate) enum Kind {
    Category(&'static [Node]),
    Command(CommandId, &'static [Param]),
    /// The `help` command: shows the help of the category or command named by the rest of the line.
    Help,
}

/// What a command does; [`crate::Commands`] runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandId {
    AccountCreate,
    AccountDelete,
    RealmShutdownStart,
    RealmShutdownCancel,
    ItemAdd,
    CharacterXp,
    CharacterLevel,
    CurrencyCharacterAdd,
    CurrencyCharacterList,
    QuestList,
    QuestAdd,
    QuestAchieve,
    QuestAchieveObjective,
    QuestObjective,
    QuestKill,
    SendMail,
    SendItems,
    SendMoney,
}

#[derive(Debug)]
pub(crate) struct Param {
    pub(crate) name: &'static str,
    /// Message id of its description.
    pub(crate) help: &'static str,
    pub(crate) kind: ParamKind,
    pub(crate) optional: bool,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ParamKind {
    /// `StringParameterConverter`.
    Text,
    /// `StringLowerParameterConverter`.
    LowerText,
    /// `EnumParameterConverter<Role>`.
    Role,
    /// `TimeSpanParameterConverter`.
    Duration,
    /// `uint`: a decimal number.
    Unsigned,
    /// Every word left, at least one: an item id, or an item id and a count (`1234:5`).
    Items,
}

/// A parameter's value; `Missing` for an optional parameter left out.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Text(String),
    Role(u32),
    Duration(Duration),
    Unsigned(u32),
    Items(Vec<(u32, u32)>),
    Missing,
}

/// NexusForever's `CommandResult`, without `Ok`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    NoPermission,
    NoCommand,
    InvalidParameters,
    InvalidTarget,
}

impl Failure {
    pub(crate) fn message(self) -> &'static str {
        match self {
            // the same text for both, against command scraping
            Failure::NoPermission | Failure::NoCommand => "command-unknown",
            Failure::InvalidParameters => "command-invalid-parameters",
            Failure::InvalidTarget => "command-invalid-target",
        }
    }
}

/// A command found and its parameters read.
#[derive(Debug, PartialEq)]
pub(crate) struct Invocation {
    pub(crate) command: CommandId,
    pub(crate) values: Vec<Value>,
}

const fn param(name: &'static str, help: &'static str, kind: ParamKind, optional: bool) -> Param {
    Param { name, help, kind, optional }
}

/// The root commands (NexusForever's `*CommandCategory` classes), in the order of the help.
pub(crate) static ROOT: &[Node] = &[
    Node {
        names: &["acc", "account"],
        permission: permission::ACCOUNT,
        help: "cmd-account",
        player_target: false,
        kind: Kind::Category(&[
            Node {
                names: &["create"],
                permission: permission::ACCOUNT_CREATE,
                help: "cmd-account-create",
                player_target: false,
                kind: Kind::Command(
                    CommandId::AccountCreate,
                    &[
                        param("email", "cmd-account-create-email", ParamKind::LowerText, false),
                        param("password", "cmd-account-create-password", ParamKind::Text, false),
                        param("role", "cmd-account-create-role", ParamKind::Role, true),
                    ],
                ),
            },
            Node {
                names: &["delete"],
                permission: permission::ACCOUNT_DELETE,
                help: "cmd-account-delete",
                player_target: false,
                kind: Kind::Command(
                    CommandId::AccountDelete,
                    &[param("email", "cmd-account-delete-email", ParamKind::Text, false)],
                ),
            },
        ]),
    },
    Node {
        names: &["character"],
        permission: permission::CHARACTER,
        help: "cmd-character",
        player_target: true,
        kind: Kind::Category(&[
            Node {
                names: &["xp"],
                permission: permission::CHARACTER_XP,
                help: "cmd-character-xp",
                player_target: false,
                kind: Kind::Command(
                    CommandId::CharacterXp,
                    &[param("amount", "cmd-character-xp-amount", ParamKind::Unsigned, false)],
                ),
            },
            Node {
                names: &["level"],
                permission: permission::CHARACTER_LEVEL,
                help: "cmd-character-level",
                player_target: false,
                kind: Kind::Command(
                    CommandId::CharacterLevel,
                    &[param("level", "cmd-character-level-level", ParamKind::Unsigned, false)],
                ),
            },
        ]),
    },
    Node {
        names: &["currency"],
        permission: permission::CURRENCY,
        help: "cmd-currency",
        player_target: false,
        kind: Kind::Category(&[Node {
            names: &["character"],
            permission: permission::CURRENCY_CHARACTER,
            help: "cmd-currency-character",
            player_target: false,
            kind: Kind::Category(&[
                Node {
                    names: &["add"],
                    permission: permission::CURRENCY_CHARACTER_ADD,
                    help: "cmd-currency-character-add",
                    player_target: true,
                    kind: Kind::Command(
                        CommandId::CurrencyCharacterAdd,
                        &[
                            param("currencyId", "cmd-currency-character-add-id", ParamKind::Unsigned, false),
                            param("amount", "cmd-currency-character-add-amount", ParamKind::Unsigned, false),
                        ],
                    ),
                },
                Node {
                    names: &["list"],
                    permission: permission::CURRENCY_CHARACTER_LIST,
                    help: "cmd-currency-character-list",
                    player_target: false,
                    kind: Kind::Command(CommandId::CurrencyCharacterList, &[]),
                },
            ]),
        }]),
    },
    Node {
        names: &["help", "h", "?"],
        permission: permission::HELP,
        help: "cmd-help",
        player_target: false,
        kind: Kind::Help,
    },
    Node {
        names: &["item"],
        permission: permission::ITEM,
        help: "cmd-item",
        player_target: true,
        kind: Kind::Category(&[Node {
            names: &["add"],
            permission: permission::ITEM_ADD,
            help: "cmd-item-add",
            player_target: false,
            kind: Kind::Command(
                CommandId::ItemAdd,
                &[
                    param("itemId", "cmd-item-add-id", ParamKind::Unsigned, false),
                    param("quantity", "cmd-item-add-quantity", ParamKind::Unsigned, true),
                    param("charges", "cmd-item-add-charges", ParamKind::Unsigned, true),
                ],
            ),
        }]),
    },
    Node {
        names: &["quest"],
        permission: permission::QUEST,
        help: "cmd-quest",
        player_target: true,
        kind: Kind::Category(&[
            Node {
                names: &["list"],
                permission: permission::QUEST_LIST,
                help: "cmd-quest-list",
                player_target: false,
                kind: Kind::Command(CommandId::QuestList, &[]),
            },
            Node {
                names: &["add"],
                permission: permission::QUEST_ADD,
                help: "cmd-quest-add",
                player_target: false,
                kind: Kind::Command(
                    CommandId::QuestAdd,
                    &[param("questId", "cmd-quest-add-id", ParamKind::Unsigned, false)],
                ),
            },
            Node {
                names: &["achieve"],
                permission: permission::QUEST_ACHIEVE,
                help: "cmd-quest-achieve",
                player_target: false,
                kind: Kind::Command(
                    CommandId::QuestAchieve,
                    &[param("questId", "cmd-quest-achieve-id", ParamKind::Unsigned, false)],
                ),
            },
            Node {
                names: &["achieveobjective"],
                permission: permission::QUEST_ACHIEVE_OBJECTIVE,
                help: "cmd-quest-achieveobjective",
                player_target: false,
                kind: Kind::Command(
                    CommandId::QuestAchieveObjective,
                    &[
                        param("questId", "cmd-quest-achieveobjective-id", ParamKind::Unsigned, false),
                        param("index", "cmd-quest-achieveobjective-index", ParamKind::Unsigned, false),
                    ],
                ),
            },
            Node {
                names: &["objective"],
                permission: permission::QUEST_OBJECTIVE,
                help: "cmd-quest-objective",
                player_target: false,
                kind: Kind::Command(
                    CommandId::QuestObjective,
                    &[
                        param("type", "cmd-quest-objective-type", ParamKind::Unsigned, false),
                        param("data", "cmd-quest-objective-data", ParamKind::Unsigned, false),
                        param("progress", "cmd-quest-objective-progress", ParamKind::Unsigned, true),
                    ],
                ),
            },
            Node {
                names: &["kill"],
                permission: permission::QUEST_KILL,
                help: "cmd-quest-kill",
                player_target: false,
                kind: Kind::Command(
                    CommandId::QuestKill,
                    &[
                        param("creatureId", "cmd-quest-kill-id", ParamKind::Unsigned, false),
                        param("quantity", "cmd-quest-kill-quantity", ParamKind::Unsigned, true),
                    ],
                ),
            },
        ]),
    },
    Node {
        names: &["realm"],
        permission: permission::REALM,
        help: "cmd-realm",
        player_target: false,
        kind: Kind::Category(&[Node {
            names: &["shutdown"],
            permission: permission::REALM_SHUTDOWN,
            help: "cmd-realm-shutdown",
            player_target: false,
            kind: Kind::Category(&[
                Node {
                    names: &["start"],
                    permission: permission::REALM_SHUTDOWN_START,
                    help: "cmd-realm-shutdown-start",
                    player_target: false,
                    kind: Kind::Command(
                        CommandId::RealmShutdownStart,
                        &[param("span", "cmd-realm-shutdown-start-time", ParamKind::Duration, false)],
                    ),
                },
                Node {
                    names: &["cancel"],
                    permission: permission::REALM_SHUTDOWN_CANCEL,
                    help: "cmd-realm-shutdown-cancel",
                    player_target: false,
                    kind: Kind::Command(CommandId::RealmShutdownCancel, &[]),
                },
            ]),
        }]),
    },
    // StarCore's own: what `item add` and `currency character add` give, by mail.
    Node {
        names: &["send"],
        permission: permission::ITEM,
        help: "cmd-send",
        player_target: false,
        kind: Kind::Category(&[
            Node {
                names: &["mail"],
                permission: permission::ITEM_ADD,
                help: "cmd-send-mail",
                player_target: false,
                kind: Kind::Command(CommandId::SendMail, &[LETTER_NAME, LETTER_SUBJECT, LETTER_MESSAGE]),
            },
            Node {
                names: &["items"],
                permission: permission::ITEM_ADD,
                help: "cmd-send-items",
                player_target: false,
                kind: Kind::Command(
                    CommandId::SendItems,
                    &[
                        LETTER_NAME,
                        LETTER_SUBJECT,
                        LETTER_MESSAGE,
                        param("items", "cmd-send-items-items", ParamKind::Items, false),
                    ],
                ),
            },
            Node {
                names: &["money"],
                permission: permission::CURRENCY_CHARACTER_ADD,
                help: "cmd-send-money",
                player_target: false,
                kind: Kind::Command(
                    CommandId::SendMoney,
                    &[
                        LETTER_NAME,
                        LETTER_SUBJECT,
                        LETTER_MESSAGE,
                        param("credits", "cmd-send-money-credits", ParamKind::Unsigned, false),
                    ],
                ),
            },
        ]),
    },
];

const LETTER_NAME: Param = param("name", "cmd-send-name", ParamKind::Text, false);
const LETTER_SUBJECT: Param = param("subject", "cmd-send-subject", ParamKind::Text, false);
const LETTER_MESSAGE: Param = param("message", "cmd-send-message", ParamKind::Text, false);

fn allowed(permissions: &BTreeSet<u32>, node: &Node) -> bool {
    node.permission == permission::NONE || permissions.contains(&node.permission)
}

fn word<'a>(params: &mut Params<'a>) -> Result<&'a str, Failure> {
    params.take().ok_or(Failure::InvalidParameters)
}

fn find(nodes: &'static [Node], name: &str) -> Option<&'static Node> {
    nodes.iter().find(|node| node.names.iter().any(|n| n.eq_ignore_ascii_case(name)))
}

/// Walks a command line: runs the help and the categories' help into `output`, and returns the command to run.
#[derive(Debug)]
pub(crate) struct Walk<'a> {
    pub(crate) permissions: &'a BTreeSet<u32>,
    /// Whether a player in the game typed the line.
    pub(crate) player: bool,
    pub(crate) output: &'a mut Output,
}

impl Walk<'_> {
    fn allowed(&self, node: &Node) -> bool {
        allowed(self.permissions, node)
    }

    /// `CommandManager.HandleCommandInternal`. `params` keeps the trail of the words read.
    pub(crate) fn run(&mut self, params: &mut Params<'_>) -> Result<Option<Invocation>, Failure> {
        let Some(name) = params.take() else { return Err(Failure::InvalidParameters) };
        let node = find(ROOT, name).ok_or(Failure::NoCommand)?;
        self.invoke(node, params)
    }

    fn invoke(&mut self, node: &'static Node, params: &mut Params<'_>) -> Result<Option<Invocation>, Failure> {
        if !self.allowed(node) {
            return Err(Failure::NoPermission);
        }
        match &node.kind {
            Kind::Help => {
                if self.help(params).is_err() {
                    // `CommandManager.HandleHelp`: its own text, the same for unknown and forbidden commands
                    let message = tr!(self.output.language, "help-unknown");
                    self.output.error(message);
                }
                Ok(None)
            }
            Kind::Category(children) => {
                let Some(name) = params.take() else {
                    self.output.info(tr!(self.output.language, "help-showing", path = params.trail()));
                    self.describe(node, true);
                    return Ok(None);
                };
                if node.player_target && !self.player {
                    return Err(Failure::InvalidTarget);
                }
                let child = find(children, name).ok_or(Failure::NoCommand)?;
                self.invoke(child, params)
            }
            Kind::Command(command, list) => {
                self.output.path = params.trail();
                if node.player_target && !self.player {
                    return Err(Failure::InvalidTarget);
                }
                let mut values = Vec::with_capacity(list.len());
                for param in list.iter() {
                    if params.is_empty() {
                        if !param.optional {
                            return Err(Failure::InvalidParameters);
                        }
                        values.push(Value::Missing);
                        continue;
                    }
                    let value = match param.kind {
                        ParamKind::Text => Value::Text(params.text().ok_or(Failure::InvalidParameters)?),
                        ParamKind::LowerText => {
                            Value::Text(params.text().ok_or(Failure::InvalidParameters)?.to_lowercase())
                        }
                        ParamKind::Role => Value::Role(params::role(word(params)?).ok_or(Failure::InvalidParameters)?),
                        ParamKind::Duration => {
                            Value::Duration(params::duration(word(params)?).ok_or(Failure::InvalidParameters)?)
                        }
                        ParamKind::Unsigned => {
                            Value::Unsigned(word(params)?.parse().map_err(|_| Failure::InvalidParameters)?)
                        }
                        ParamKind::Items => {
                            let mut items = Vec::new();
                            while !params.is_empty() {
                                items.push(params::item(word(params)?).ok_or(Failure::InvalidParameters)?);
                            }
                            Value::Items(items)
                        }
                    };
                    values.push(value);
                }
                Ok(Some(Invocation { command: *command, values }))
            }
        }
    }

    /// `CommandManager.HandleHelpInternal`, then `InvokeHelp` down the tree. A help that cannot be shown is an `Err`.
    fn help(&mut self, params: &mut Params<'_>) -> Result<(), Failure> {
        let language = self.output.language;
        let Some(name) = params.take() else {
            self.output.info(tr!(language, "help-separator"));
            self.output.info(tr!(language, "help-showing", path = params.trail()));
            let permissions = self.permissions;
            for node in ROOT.iter().filter(|node| allowed(permissions, node)) {
                self.output.info(self.entry(node, "help-category"));
            }
            return Ok(());
        };
        let mut node = find(ROOT, name).ok_or(Failure::NoCommand)?;
        loop {
            if !self.allowed(node) {
                return Err(Failure::NoPermission);
            }
            let child = match (&node.kind, params.front()) {
                (Kind::Category(children), Some(name)) => find(children, name),
                _ => None,
            };
            match child {
                Some(child) => {
                    params.take();
                    node = child;
                }
                None => {
                    self.output.info(tr!(language, "help-separator"));
                    self.output.info(tr!(language, "help-showing", path = params.trail()));
                    self.describe(node, true);
                    return Ok(());
                }
            }
        }
    }

    /// `"names - description"` in one of the `help-*` formats.
    fn entry(&self, node: &Node, format: &str) -> String {
        let language = self.output.language;
        let text = tr!(language, node.help);
        let names = node.names.join(", ");
        let mut args = starcore_locale::Args::new();
        args.set("names", names);
        args.set("text", text);
        starcore_locale::text(language, format, Some(&args))
    }

    /// `GetHelp`: a node's description, a command's parameters, and with `detailed` a category's allowed children.
    fn describe(&mut self, node: &Node, detailed: bool) {
        self.output.info(self.entry(node, "help-entry"));
        match &node.kind {
            Kind::Command(_, list) => self.parameters(list),
            Kind::Category(children) if detailed => {
                let permissions = self.permissions;
                for child in children.iter().filter(|child| allowed(permissions, child)) {
                    match &child.kind {
                        Kind::Category(_) => self.output.info(self.entry(child, "help-category")),
                        Kind::Command(_, list) => {
                            self.output.info(self.entry(child, "help-command"));
                            self.parameters(list);
                        }
                        Kind::Help => self.output.info(self.entry(child, "help-command")),
                    }
                }
            }
            _ => {}
        }
    }

    fn parameters(&mut self, list: &[Param]) {
        let language = self.output.language;
        for param in list {
            let format = if param.optional { "help-parameter-optional" } else { "help-parameter" };
            let text = tr!(language, param.help);
            let mut args = starcore_locale::Args::new();
            args.set("name", param.name);
            args.set("text", text);
            self.output.info(starcore_locale::text(language, format, Some(&args)));
        }
    }
}
