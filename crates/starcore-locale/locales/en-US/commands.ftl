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
cmd-realm = A collection of commands to manage the realm.
cmd-realm-shutdown = A collection of commands to manage realm shutdown.
cmd-realm-shutdown-start = Start a new realm shutdown.
cmd-realm-shutdown-start-time = Time till shutdown. (Format: dd:hh:mm:ss)
cmd-realm-shutdown-cancel = Cancel pending realm shutdown.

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
realm-shutdown-pending = Realm already has a pending shutdown!
realm-shutdown-none = Realm doesn't have a pending shutdown!
realm-shutdown-started = The realm will shut down in { $time }.
realm-shutdown-cancelled = The realm shutdown is cancelled.
