# Server commands: results, help and messages. English is the reference language; the command results and most
# messages keep NexusForever's wording.

## Command results

command-unknown = Unable to invoke command, it's either an invalid command or you don't have permission to access it!
command-invalid-parameters = Invalid parameters supplied to command, see help for more information!
command-invalid-context = Invalid context for this command!
command-invalid-target = Invalid target for this command!
command-failed = Something went wrong :(

## Help

help-unknown = No help exists for this command, it's either an invalid command or you don't have permission to access it!
help-separator = -----------------------------------------------
help-showing = Showing help for: { $path }
help-category = Category: { $names } - { $text }
help-command = Command: { $names } - { $text }
help-entry = { $names } - { $text }
help-parameter = Parameter: { $name } - { $text }
help-parameter-optional = Parameter: { $name } - [optional] { $text }

## Command and parameter descriptions

cmd-help = Display help information for supplied category or command.
cmd-account = A collection of commands to modify game accounts.
cmd-account-create = Create a new account.
cmd-account-create-email = Email address for the new account
cmd-account-create-password = Password for the new account
cmd-account-create-role = Role: Player, GameMaster or Administrator
cmd-account-delete = Delete an account.
cmd-account-delete-email = Email address of the account to delete
cmd-character = A collection of commands to manage a character.
cmd-character-xp = Add XP to character.
cmd-character-xp-amount = Amount of XP to grant character.
cmd-character-level = Add level to character
cmd-character-level-level = Level to set character.
cmd-currency = A collection of commands to modify account and character currency.
cmd-currency-character = A collection of commands to modify character currency.
cmd-currency-character-add = Add currency to character.
cmd-currency-character-add-id = Currency id to grant.
cmd-currency-character-add-amount = Amount of currency to grant.
cmd-currency-character-list = List all currency types.
cmd-item = A collection of commands to manage items for a character.
cmd-item-add = Add an item to inventory, optionally specifying quantity and charges.
cmd-item-add-id = Item id to create.
cmd-item-add-quantity = Quantity of item to create.
cmd-item-add-charges = Amount of charges to add to the item.
cmd-quest = A collection of commands to manage quests for a character.
cmd-quest-list = List all active quests.
cmd-quest-add = Add a new quest to character.
cmd-quest-add-id = Quest entry id to add to character.
cmd-quest-achieve = Achieve an existing quest by completing all objectives for character.
cmd-quest-achieve-id = Quest entry id to achieve for character.
cmd-quest-achieveobjective = Achieve a single objective for an existing quest for character.
cmd-quest-achieveobjective-id = Quest entry id to achieve for character.
cmd-quest-achieveobjective-index = Quest objective index to achieve for character.
cmd-quest-objective = Update all quest objectives with type for character.
cmd-quest-objective-type = Quest objective type for objectives to update, as a number.
cmd-quest-objective-data = Data value to match quest objectives against.
cmd-quest-objective-progress = Progress to increment matching quest objectives.
cmd-quest-kill = Update all quest objectives that require a kill with the given creature id.
cmd-quest-kill-id = Creature id to match quest objectives against.
cmd-quest-kill-quantity = Quantity to update quest objectives by.
cmd-realm = A collection of commands to manage the realm.
cmd-realm-shutdown = A collection of commands to manage realm shutdown.
cmd-realm-shutdown-start = Start a new realm shutdown.
cmd-realm-shutdown-start-time = Time till shutdown. (Format: dd:hh:mm:ss)
cmd-realm-shutdown-cancel = Cancel pending realm shutdown.
cmd-send = A collection of commands to send mail to a character, in the game or not.
cmd-send-mail = Send a letter to a character.
cmd-send-items = Send a letter with items to a character.
cmd-send-items-items = Items to create: ids, each with a count after a colon if not one (1234 5678:20).
cmd-send-money = Send a letter with credits to a character.
cmd-send-money-credits = Amount of credits, in copper (10000 for one gold).
cmd-send-name = Name of the character.
cmd-send-subject = Subject of the letter, between double quotes if it has spaces.
cmd-send-message = Text of the letter, between double quotes if it has spaces.

## Command messages

account-exists = Account with that username already exists. Please try another.
account-created = Account { $email } created successfully
account-deleted = Account { $email } successfully removed!
account-not-found = Cannot find account with Email: { $email }
character-max-level = You must be less than max level.
character-level-invalid = Level must be greater than your current level and less than max level.
currency-entry = ID { $id }: { $name }
currency-unknown = Invalid currencyId. Please try again.
item-unknown = Invalid item id!
quest-list-header = Active quests for { $name }
quest-list-separator = =============================
quest-invalid = Quest id { $id } is invalid!
quest-not-taken = Quest { $id } cannot be taken now.
quest-not-active = Quest { $id } is not under way.
quest-objective-invalid = Quest { $id } has no objective { $index }.
quest-killed = Success! You've killed { $quantity } of Creature ID: { $creature }
realm-shutdown-pending = Realm already has a pending shutdown!
realm-shutdown-none = Realm doesn't have a pending shutdown!
realm-shutdown-started = The realm will shut down in { $time }.
realm-shutdown-cancelled = The realm shutdown is cancelled.
send-done = Letter sent to { $name }.
send-no-character = No character has this name.
send-item-unknown = Unknown item id: { $id }.
send-too-many-items = A letter cannot carry that many items.
send-text-too-long = The subject or the text of the letter is too long.
send-unavailable = The mail is not available: the world server is not running.
