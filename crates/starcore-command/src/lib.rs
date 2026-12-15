//! Server commands, ported from NexusForever's command system (`NexusForever.WorldServer/Command`).
//!
//! A command line such as `account create someone@example.com secret GameMaster` walks a tree of categories and
//! commands, each guarded by an RBAC permission (see [`tree`]), reads its parameters like NexusForever's converters
//! and runs. Everything it writes is translated ([`starcore_locale`]) into the language of whoever typed it.
//!
//! The same commands serve every way in: the server console (with the `Console` role's permissions), SOAP
//! (`starcore-soap`, with the permissions of the authenticated account) and the game's chat. Commands acting on the
//! player who typed them (`item add`) return an [`Action`] that the game session carries out. The `send` commands post
//! letters to any character, from anywhere ([`letter_counter`]).
//!
//! Deliberate differences: NexusForever answers "account already exists" and "account not found" as plain messages;
//! StarCore writes them as errors, so that a SOAP client gets a fault, as TrinityCore's commands do. An empty email or
//! password is refused as an invalid parameter. The `send` commands are StarCore's own, after AzerothCore's
//! (NexusForever cannot send mail by command); they need the permissions of `item add` and `currency character add`,
//! which give as much.

mod letters;
mod output;
mod params;
mod shutdown;
mod tree;

pub use letters::{LetterCounter, LetterOrder, LetterRefusal, Posting, letter_counter};
pub use output::{Action, Line, Output};
pub use shutdown::Shutdown;

use params::{Params, format_duration};
use starcore_database::AuthStore;
use starcore_locale::{Language, tr};
use std::collections::BTreeSet;
use std::sync::Arc;
use tree::{CommandId, Invocation, Value, Walk};

/// Who runs a command: what they may do and their language.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    pub permissions: &'a BTreeSet<u32>,
    pub language: Language,
    /// Whether a player in the game typed it: commands acting on a player need one.
    pub player: bool,
}

/// Runs command lines.
#[derive(Debug, Clone)]
pub struct Commands<A> {
    auth: A,
    /// Role given by `account create` without a role (NexusForever's `RealmConfig.DefaultRole`).
    default_role: u32,
    shutdown: Shutdown,
    /// The currencies `currency character list` lists: id and name (`CurrencyType`).
    currencies: Arc<[(u32, String)]>,
    /// The mail of the world server, if it runs.
    letters: Option<LetterCounter>,
}

impl<A: AuthStore> Commands<A> {
    pub fn new(auth: A, default_role: u32, shutdown: Shutdown) -> Self {
        Self { auth, default_role, shutdown, currencies: Arc::new([]), letters: None }
    }

    /// The currencies of the game, for `currency character list`: id and name, by id.
    pub fn with_currencies(mut self, currencies: Vec<(u32, String)>) -> Self {
        self.currencies = currencies.into();
        self
    }

    /// Where the `send` commands leave their letters. Without it, they answer that there is no mail.
    pub fn with_letters(mut self, letters: LetterCounter) -> Self {
        self.letters = Some(letters);
        self
    }

    pub fn shutdown(&self) -> &Shutdown {
        &self.shutdown
    }

    /// Runs one command line and returns what it wrote.
    pub async fn execute(&self, context: Context<'_>, line: &str) -> Output {
        let mut output = Output::new(context.language);
        let mut params = Params::new(line.trim());
        let walked =
            Walk { permissions: context.permissions, player: context.player, output: &mut output }.run(&mut params);
        match walked {
            Ok(Some(invocation)) => self.run(invocation, &mut output).await,
            Ok(None) => {}
            Err(failure) => {
                if output.path.is_empty() {
                    output.path = params.trail();
                }
                let message = tr!(context.language, failure.message());
                output.error(message);
            }
        }
        output
    }

    async fn run(&self, invocation: Invocation, output: &mut Output) {
        if let Err(error) = self.run_inner(invocation, output).await {
            tracing::error!(%error, command = %output.path, "command failed");
            output.error(tr!(output.language, "command-failed"));
        }
    }

    async fn run_inner(&self, invocation: Invocation, output: &mut Output) -> Result<(), String> {
        let language = output.language;
        let mut values = invocation.values.into_iter();
        let mut text = || match values.next() {
            Some(Value::Text(text)) => text,
            _ => String::new(),
        };
        match invocation.command {
            CommandId::AccountCreate => {
                let (email, password) = (text(), text());
                let role = match values.next() {
                    Some(Value::Role(role)) => role,
                    _ => self.default_role,
                };
                if email.is_empty() || password.is_empty() {
                    output.error(tr!(language, "command-invalid-parameters"));
                    return Ok(());
                }
                let (salt, verifier) = starcore_crypto::srp6::generate_salt_and_verifier(&email, &password)
                    .map_err(|error| error.to_string())?;
                match self.auth.create_account(&email, &salt, &verifier, role).await.map_err(|e| e.to_string())? {
                    Some(id) => {
                        tracing::info!(id, %email, role, "account created by command");
                        output.info(tr!(language, "account-created", email = email));
                    }
                    None => output.error(tr!(language, "account-exists")),
                }
            }
            CommandId::AccountDelete => {
                let email = text();
                if self.auth.delete_account(&email).await.map_err(|e| e.to_string())? {
                    tracing::info!(%email, "account deleted by command");
                    output.info(tr!(language, "account-deleted", email = email));
                } else {
                    output.error(tr!(language, "account-not-found", email = email));
                }
            }
            CommandId::RealmShutdownStart => {
                let Some(Value::Duration(delay)) = values.next() else { return Err("no duration".into()) };
                if self.shutdown.schedule(delay) {
                    tracing::info!(delay = %format_duration(delay), "shutdown scheduled by command");
                    output.info(tr!(language, "realm-shutdown-started", time = format_duration(delay)));
                } else {
                    output.error(tr!(language, "realm-shutdown-pending"));
                }
            }
            CommandId::ItemAdd => {
                let mut unsigned = |default| match values.next() {
                    Some(Value::Unsigned(value)) => value,
                    _ => default,
                };
                let item_id = unsigned(0);
                // NexusForever's defaults: one item, one charge.
                let (quantity, charges) = (unsigned(1), unsigned(1));
                output.actions.push(Action::ItemAdd { item_id, quantity, charges });
            }
            CommandId::CharacterXp => {
                let Some(Value::Unsigned(amount)) = values.next() else { return Err("no amount".into()) };
                output.actions.push(Action::CharacterXp { amount });
            }
            CommandId::CharacterLevel => {
                let Some(Value::Unsigned(level)) = values.next() else { return Err("no level".into()) };
                output.actions.push(Action::CharacterLevel { level });
            }
            CommandId::CurrencyCharacterAdd => {
                let (Some(Value::Unsigned(currency)), Some(Value::Unsigned(amount))) = (values.next(), values.next())
                else {
                    return Err("no currency or amount".into());
                };
                output.actions.push(Action::CurrencyAdd { currency, amount });
            }
            CommandId::QuestList => output.actions.push(Action::QuestList),
            CommandId::QuestAdd => {
                let Some(Value::Unsigned(quest_id)) = values.next() else { return Err("no quest".into()) };
                output.actions.push(Action::QuestAdd { quest_id });
            }
            CommandId::QuestAchieve => {
                let Some(Value::Unsigned(quest_id)) = values.next() else { return Err("no quest".into()) };
                output.actions.push(Action::QuestAchieve { quest_id });
            }
            CommandId::QuestAchieveObjective => {
                let (Some(Value::Unsigned(quest_id)), Some(Value::Unsigned(index))) = (values.next(), values.next())
                else {
                    return Err("no quest or index".into());
                };
                output.actions.push(Action::QuestAchieveObjective { quest_id, index });
            }
            CommandId::QuestObjective => {
                let (Some(Value::Unsigned(kind)), Some(Value::Unsigned(data))) = (values.next(), values.next()) else {
                    return Err("no type or data".into());
                };
                // NexusForever's default: one.
                let progress = match values.next() {
                    Some(Value::Unsigned(progress)) => progress,
                    _ => 1,
                };
                output.actions.push(Action::QuestObjective { kind, data, progress });
            }
            CommandId::QuestKill => {
                let Some(Value::Unsigned(creature_id)) = values.next() else { return Err("no creature".into()) };
                let quantity = match values.next() {
                    Some(Value::Unsigned(quantity)) => quantity,
                    _ => 1,
                };
                output.actions.push(Action::QuestKill { creature_id, quantity });
            }
            CommandId::CurrencyCharacterList => {
                for (id, name) in self.currencies.iter() {
                    output.info(tr!(language, "currency-entry", id = id.to_string(), name = name.as_str()));
                }
            }
            CommandId::SendMail | CommandId::SendItems | CommandId::SendMoney => {
                let mut order =
                    LetterOrder { recipient: text(), subject: text(), message: text(), ..Default::default() };
                match values.next() {
                    Some(Value::Items(items)) => order.items = items,
                    Some(Value::Unsigned(credits)) => order.credits = credits.into(),
                    _ => {}
                }
                self.send_letter(order, output).await;
            }
            CommandId::RealmShutdownCancel => {
                if self.shutdown.cancel() {
                    tracing::info!("scheduled shutdown cancelled by command");
                    output.info(tr!(language, "realm-shutdown-cancelled"));
                } else {
                    output.error(tr!(language, "realm-shutdown-none"));
                }
            }
        }
        Ok(())
    }

    async fn send_letter(&self, order: LetterOrder, output: &mut Output) {
        let language = output.language;
        let (credits, items) = (order.credits, order.items.len());
        let (answer, answered) = tokio::sync::oneshot::channel();
        let sent = match &self.letters {
            Some(letters) => letters.send(Posting { order, answer }).await.is_ok(),
            None => false,
        };
        // Both ends closed: the world server is not running, or is stopping.
        let Some(answer) = (if sent { answered.await.ok() } else { None }) else {
            output.error(tr!(language, "send-unavailable"));
            return;
        };
        match answer {
            Ok(name) => {
                tracing::info!(recipient = %name, credits, items, "letter sent by command");
                output.info(tr!(language, "send-done", name = name));
            }
            Err(LetterRefusal::NoCharacter) => output.error(tr!(language, "send-no-character")),
            Err(LetterRefusal::UnknownItem(id)) => {
                output.error(tr!(language, "send-item-unknown", id = id.to_string()));
            }
            Err(LetterRefusal::TooManyItems) => output.error(tr!(language, "send-too-many-items")),
            Err(LetterRefusal::TextTooLong) => output.error(tr!(language, "send-text-too-long")),
            Err(LetterRefusal::Failed) => output.error(tr!(language, "command-failed")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_database::MemoryAuthStore;
    use starcore_database::rbac::permission;
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    fn commands() -> (Commands<MemoryAuthStore>, MemoryAuthStore) {
        let store = MemoryAuthStore::new();
        (Commands::new(store.clone(), 1, Shutdown::new(CancellationToken::new())), store)
    }

    fn all() -> BTreeSet<u32> {
        permission::ALL.into()
    }

    async fn lines(commands: &Commands<MemoryAuthStore>, permissions: &BTreeSet<u32>, line: &str) -> Vec<String> {
        let output = commands.execute(Context { permissions, language: Language::English, player: false }, line).await;
        output.lines.into_iter().map(|line| if line.error { format!("! {}", line.text) } else { line.text }).collect()
    }

    const UNKNOWN: &str =
        "! Unable to invoke command, it's either an invalid command or you don't have permission to access it!";
    const INVALID: &str = "! Invalid parameters supplied to command, see help for more information!";

    #[tokio::test]
    async fn accounts_are_created_and_deleted() {
        let (commands, store) = commands();
        let all = all();
        assert_eq!(
            lines(&commands, &all, "account create Someone@Example.com s3cret").await,
            ["Account someone@example.com created successfully"]
        );
        let account = store.account(1).unwrap();
        assert_eq!(account.email, "someone@example.com", "NexusForever lower-cases the email");
        let verifier =
            starcore_crypto::srp6::generate_verifier(&hex_decode(&account.salt), "someone@example.com", "s3cret");
        assert_eq!(hex_decode(&account.verifier), verifier);
        assert_eq!(store.account_data(1, 9).await.unwrap().roles, [1], "the default role");
        assert_eq!(
            lines(&commands, &all, "acc create SOMEONE@example.com other").await,
            ["! Account with that username already exists. Please try another."]
        );
        lines(&commands, &all, "ACCOUNT CREATE gm@example.com \"two words\" gamemaster").await;
        assert_eq!(store.account_data(2, 1).await.unwrap().roles, [2]);
        assert_eq!(lines(&commands, &all, "account create x@example.com pw Root").await, [INVALID]);
        assert_eq!(lines(&commands, &all, "account create x@example.com").await, [INVALID]);
        assert_eq!(lines(&commands, &all, "account create  x@example.com pw").await, [INVALID], "empty email");
        assert_eq!(
            lines(&commands, &all, "account delete gm@example.com").await,
            ["Account gm@example.com successfully removed!"]
        );
        assert_eq!(
            lines(&commands, &all, "account delete gm@example.com").await,
            ["! Cannot find account with Email: gm@example.com"]
        );
    }

    fn hex_decode(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[tokio::test]
    async fn permissions_guard_every_level() {
        let (commands, _) = commands();
        let none = BTreeSet::new();
        assert_eq!(lines(&commands, &none, "help").await, [UNKNOWN]);
        assert_eq!(lines(&commands, &none, "account create a@b.c pw").await, [UNKNOWN]);
        assert_eq!(lines(&commands, &none, "nonsense").await, [UNKNOWN], "the same answer");
        let category_only: BTreeSet<u32> = [permission::ACCOUNT].into();
        assert_eq!(lines(&commands, &category_only, "account create a@b.c pw").await, [UNKNOWN]);
        assert_eq!(
            lines(&commands, &category_only, "account").await,
            ["Showing help for: account", "acc, account - A collection of commands to modify game accounts."]
        );
        let create: BTreeSet<u32> = [permission::ACCOUNT, permission::ACCOUNT_CREATE].into();
        assert_eq!(lines(&commands, &create, "account create a@b.c pw").await, ["Account a@b.c created successfully"]);
        assert_eq!(lines(&commands, &create, "account delete a@b.c").await, [UNKNOWN]);
        assert_eq!(lines(&commands, &all(), "").await, [UNKNOWN]);
    }

    #[tokio::test]
    async fn help_lists_what_the_context_may_use() {
        let (commands, _) = commands();
        let all = all();
        assert_eq!(
            lines(&commands, &all, "help").await,
            [
                "-----------------------------------------------",
                "Showing help for: help",
                "Category: acc, account - A collection of commands to modify game accounts.",
                "Category: character - A collection of commands to manage a character.",
                "Category: currency - A collection of commands to modify account and character currency.",
                "Category: help, h, ? - Display help information for supplied category or command.",
                "Category: item - A collection of commands to manage items for a character.",
                "Category: quest - A collection of commands to manage quests for a character.",
                "Category: realm - A collection of commands to manage the realm.",
                "Category: send - A collection of commands to send mail to a character, in the game or not.",
            ]
        );
        assert_eq!(
            lines(&commands, &all, "? account create").await,
            [
                "-----------------------------------------------",
                "Showing help for: ? account create",
                "create - Create a new account.",
                "Parameter: email - Email address for the new account",
                "Parameter: password - Password for the new account",
                "Parameter: role - [optional] Role: Player, GameMaster or Administrator",
            ]
        );
        let realm: BTreeSet<u32> = [permission::HELP, permission::REALM, permission::REALM_SHUTDOWN].into();
        assert_eq!(
            lines(&commands, &realm, "realm shutdown").await,
            ["Showing help for: realm shutdown", "shutdown - A collection of commands to manage realm shutdown."],
            "children without permission are hidden"
        );
        assert_eq!(
            lines(&commands, &realm, "help account").await,
            [
                "! No help exists for this command, it's either an invalid command or you don't have permission to access it!"
            ]
        );
        let french = commands
            .execute(Context { permissions: &all, language: Language::French, player: false }, "realm shutdown")
            .await;
        assert_eq!(french.lines[0].text, "Aide pour : realm shutdown");
        assert_eq!(french.lines[2].text, "Commande : start - Programme l'arrêt du royaume.");
        assert_eq!(french.lines[3].text, "Paramètre : span - Délai avant l'arrêt (format : jj:hh:mm:ss)");
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_is_scheduled_and_cancelled() {
        let (commands, _) = commands();
        let all = all();
        let stop = commands.shutdown().stop_token().clone();
        assert_eq!(lines(&commands, &all, "realm shutdown cancel").await, ["! Realm doesn't have a pending shutdown!"]);
        assert_eq!(lines(&commands, &all, "realm shutdown start 5").await, ["The realm will shut down in 5.00:00:00."]);
        assert_eq!(
            lines(&commands, &all, "realm shutdown start 00:01").await,
            ["! Realm already has a pending shutdown!"]
        );
        assert_eq!(lines(&commands, &all, "realm shutdown cancel").await, ["The realm shutdown is cancelled."]);
        assert_eq!(lines(&commands, &all, "realm shutdown start 1:00:00:00:00").await, [INVALID]);
        let output = commands
            .execute(
                Context { permissions: &all, language: Language::English, player: false },
                "realm shutdown start 00:00:30",
            )
            .await;
        assert_eq!(output.path, "realm shutdown start");
        tokio::time::sleep(Duration::from_secs(29)).await;
        assert!(!stop.is_cancelled());
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(stop.is_cancelled(), "the server stops when the delay is over");
    }

    #[tokio::test]
    async fn items_are_added_to_the_player_who_typed_the_command() {
        let (commands, _) = commands();
        let all = all();
        let in_game = |line: &'static str| {
            let commands = commands.clone();
            let all = all.clone();
            async move {
                commands.execute(Context { permissions: &all, language: Language::English, player: true }, line).await
            }
        };
        let output = in_game("item add 1234").await;
        assert_eq!(
            output.actions,
            [Action::ItemAdd { item_id: 1234, quantity: 1, charges: 1 }],
            "NexusForever's defaults"
        );
        assert!(output.lines.is_empty());
        assert_eq!(output.path, "item add");
        let output = in_game("item add 1234 20 0").await;
        assert_eq!(output.actions, [Action::ItemAdd { item_id: 1234, quantity: 20, charges: 0 }]);
        for line in ["item add", "item add potion", "item add 1234 -1", "item add 99999999999"] {
            let output = in_game(line).await;
            assert!(output.actions.is_empty(), "{line}");
            assert_eq!(output.lines[0].text, INVALID[2..], "{line}");
        }
        // From the console or SOAP there is no player to give it to; the category's help still shows.
        assert_eq!(lines(&commands, &all, "item add 1234").await, ["! Invalid target for this command!"]);
        assert_eq!(
            lines(&commands, &all, "item").await,
            [
                "Showing help for: item",
                "item - A collection of commands to manage items for a character.",
                "Command: add - Add an item to inventory, optionally specifying quantity and charges.",
                "Parameter: itemId - Item id to create.",
                "Parameter: quantity - [optional] Quantity of item to create.",
                "Parameter: charges - [optional] Amount of charges to add to the item.",
            ]
        );
        let only_category: BTreeSet<u32> = [permission::ITEM].into();
        let output = commands
            .execute(Context { permissions: &only_category, language: Language::English, player: true }, "item add 1")
            .await;
        assert!(output.actions.is_empty());
        assert_eq!(output.lines[0].text, UNKNOWN[2..]);
    }

    #[tokio::test]
    async fn experience_and_levels_go_to_the_player_who_typed_the_command() {
        let (commands, _) = commands();
        let all = all();
        let in_game = |line: &'static str| {
            let commands = commands.clone();
            let all = all.clone();
            async move {
                commands.execute(Context { permissions: &all, language: Language::English, player: true }, line).await
            }
        };
        let output = in_game("character xp 1500").await;
        assert_eq!(
            (output.actions.as_slice(), output.path.as_str()),
            ([Action::CharacterXp { amount: 1500 }].as_slice(), "character xp")
        );
        assert_eq!(in_game("character level 20").await.actions, [Action::CharacterLevel { level: 20 }]);
        for line in ["character xp", "character level", "character level -2", "character xp many"] {
            let output = in_game(line).await;
            assert!(output.actions.is_empty(), "{line}");
            assert_eq!(output.lines[0].text, INVALID[2..], "{line}");
        }
        assert_eq!(lines(&commands, &all, "character xp 10").await, ["! Invalid target for this command!"]);
        assert_eq!(
            lines(&commands, &all, "character").await,
            [
                "Showing help for: character",
                "character - A collection of commands to manage a character.",
                "Command: xp - Add XP to character.",
                "Parameter: amount - Amount of XP to grant character.",
                "Command: level - Add level to character",
                "Parameter: level - Level to set character.",
            ]
        );
    }

    #[tokio::test]
    async fn letters_are_posted_from_anywhere() {
        let (commands, _) = commands();
        let all = all();
        assert_eq!(
            lines(&commands, &all, "send mail Nox Hello World").await,
            ["! The mail is not available: the world server is not running."]
        );
        let (letters, mut orders) = letter_counter();
        let commands = commands.with_letters(letters);
        // The world server knows Nox, item 12 and letters of two items.
        let world = tokio::spawn(async move {
            let mut posted = Vec::new();
            while let Some(Posting { order, answer }) = orders.recv().await {
                let result = match &order {
                    o if o.recipient != "nox" => Err(LetterRefusal::NoCharacter),
                    o if o.items.len() > 2 => Err(LetterRefusal::TooManyItems),
                    o => match o.items.iter().find(|(id, _)| *id != 12) {
                        Some(&(id, _)) => Err(LetterRefusal::UnknownItem(id)),
                        None => Ok("Nox".to_owned()),
                    },
                };
                if result.is_ok() {
                    posted.push(order);
                }
                answer.send(result).unwrap();
            }
            posted
        });
        for line in [
            "send mail nox \"Welcome back\" \"See you soon !\"",
            "send items nox Gift \"For you\" 12 12:40",
            "send money nox Prize Won 250000",
        ] {
            assert_eq!(lines(&commands, &all, line).await, ["Letter sent to Nox."], "{line}");
        }
        assert_eq!(lines(&commands, &all, "send mail nobody a b").await, ["! No character has this name."]);
        assert_eq!(lines(&commands, &all, "send items nox a b 7").await, ["! Unknown item id: 7."]);
        assert_eq!(
            lines(&commands, &all, "send items nox a b 12 12 12").await,
            ["! A letter cannot carry that many items."]
        );
        for line in [
            "send mail nox a",
            "send items nox a b",
            "send items nox a b sword",
            "send items nox a b 12:0",
            "send items nox a b 12:",
            "send money nox a b",
            "send money nox a b -5",
        ] {
            assert_eq!(lines(&commands, &all, line).await, [INVALID], "{line}");
        }
        // Who cannot create items, or currency, cannot send any.
        let money: BTreeSet<u32> = [permission::ITEM, permission::CURRENCY_CHARACTER_ADD].into();
        assert_eq!(lines(&commands, &money, "send items nox a b 12").await, [UNKNOWN]);
        assert_eq!(lines(&commands, &money, "send mail nox a b").await, [UNKNOWN]);
        assert_eq!(lines(&commands, &money, "send money nox Again Won 1").await, ["Letter sent to Nox."]);
        let items: BTreeSet<u32> = [permission::ITEM, permission::ITEM_ADD].into();
        assert_eq!(lines(&commands, &items, "send money nox a b 1").await, [UNKNOWN]);

        drop(commands);
        let order = |subject: &str, message: &str, credits, items: &[(u32, u32)]| LetterOrder {
            recipient: "nox".into(),
            subject: subject.into(),
            message: message.into(),
            credits,
            items: items.to_vec(),
        };
        assert_eq!(
            world.await.unwrap(),
            [
                order("Welcome back", "See you soon !", 0, &[]),
                order("Gift", "For you", 0, &[(12, 1), (12, 40)]),
                order("Prize", "Won", 250_000, &[]),
                order("Again", "Won", 1, &[]),
            ]
        );
    }

    #[tokio::test]
    async fn currencies_are_listed_and_added_to_the_player_who_typed_the_command() {
        let (commands, _) = commands();
        let commands = commands.with_currencies(vec![(1, "Credits".into()), (15, "War Coin".into())]);
        let all = all();
        let output = commands
            .execute(
                Context { permissions: &all, language: Language::English, player: true },
                "currency character add 1 250",
            )
            .await;
        assert_eq!(
            (output.actions.as_slice(), output.path.as_str()),
            ([Action::CurrencyAdd { currency: 1, amount: 250 }].as_slice(), "currency character add")
        );
        assert_eq!(
            lines(&commands, &all, "currency character add 1 250").await,
            ["! Invalid target for this command!"]
        );
        let output = commands
            .execute(
                Context { permissions: &all, language: Language::English, player: true },
                "currency character add 1",
            )
            .await;
        assert!(output.actions.is_empty());
        assert_eq!(output.lines[0].text, INVALID[2..]);
        assert_eq!(lines(&commands, &all, "currency character list").await, ["ID 1: Credits", "ID 15: War Coin"]);
        let french = commands
            .execute(
                Context { permissions: &all, language: Language::French, player: false },
                "currency character list",
            )
            .await;
        assert_eq!(french.lines[1].text, "ID 15 : War Coin");
    }

    #[tokio::test]
    async fn quest_commands_go_to_the_player_who_typed_them() {
        let (commands, _) = commands();
        let all = all();
        let in_game = |line: &'static str| {
            let commands = commands.clone();
            let all = all.clone();
            async move {
                commands.execute(Context { permissions: &all, language: Language::English, player: true }, line).await
            }
        };
        let cases = [
            ("quest list", Action::QuestList),
            ("quest add 5123", Action::QuestAdd { quest_id: 5123 }),
            ("quest achieve 5123", Action::QuestAchieve { quest_id: 5123 }),
            ("quest achieveobjective 5123 2", Action::QuestAchieveObjective { quest_id: 5123, index: 2 }),
            ("quest objective 2 1234", Action::QuestObjective { kind: 2, data: 1234, progress: 1 }),
            ("quest objective 17 99 3", Action::QuestObjective { kind: 17, data: 99, progress: 3 }),
            ("quest kill 1234", Action::QuestKill { creature_id: 1234, quantity: 1 }),
            ("quest kill 1234 5", Action::QuestKill { creature_id: 1234, quantity: 5 }),
        ];
        for (line, action) in cases {
            assert_eq!(in_game(line).await.actions, [action], "{line}");
        }
        for line in ["quest add", "quest achieveobjective 5123", "quest objective 2", "quest kill many"] {
            let output = in_game(line).await;
            assert!(output.actions.is_empty(), "{line}");
            assert_eq!(output.lines[0].text, INVALID[2..], "{line}");
        }
        assert_eq!(lines(&commands, &all, "quest list").await, ["! Invalid target for this command!"]);
        let only_list: BTreeSet<u32> = [permission::QUEST, permission::QUEST_LIST].into();
        assert_eq!(
            lines(&commands, &only_list, "quest").await,
            [
                "Showing help for: quest",
                "quest - A collection of commands to manage quests for a character.",
                "Command: list - List all active quests.",
            ]
        );
    }

    #[tokio::test]
    async fn output_paths_leave_parameters_out() {
        let (commands, _) = commands();
        let all = all();
        let created = commands
            .execute(
                Context { permissions: &all, language: Language::English, player: false },
                "account create a@b.c secret",
            )
            .await;
        assert_eq!((created.path.as_str(), created.failed()), ("account create", false));
        assert_eq!(created.text("\r\n"), "Account a@b.c created successfully\r\n");
        let refused = commands
            .execute(
                Context { permissions: &all, language: Language::English, player: false },
                "account create a@b.c secret",
            )
            .await;
        assert!(refused.failed());
    }
}
