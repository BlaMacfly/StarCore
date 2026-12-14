# Commandes du serveur : résultats, aide et messages.

## Résultats des commandes

command-unknown = Impossible d'exécuter la commande : elle n'existe pas ou vous n'avez pas la permission de l'utiliser.
command-invalid-parameters = Paramètres invalides : consultez l'aide de la commande.
command-invalid-context = Cette commande ne peut pas être utilisée ici.
command-invalid-target = Cible invalide pour cette commande.
command-failed = Une erreur est survenue.

## Aide

help-unknown = Aucune aide pour cette commande : elle n'existe pas ou vous n'avez pas la permission de l'utiliser.
help-separator = -----------------------------------------------
help-showing = Aide pour : { $path }
help-category = Catégorie : { $names } - { $text }
help-command = Commande : { $names } - { $text }
help-entry = { $names } - { $text }
help-parameter = Paramètre : { $name } - { $text }
help-parameter-optional = Paramètre : { $name } - [facultatif] { $text }

## Descriptions des commandes et des paramètres

cmd-help = Affiche l'aide d'une catégorie ou d'une commande.
cmd-account = Commandes de gestion des comptes de jeu.
cmd-account-create = Crée un compte.
cmd-account-create-email = Adresse e-mail du nouveau compte
cmd-account-create-password = Mot de passe du nouveau compte
cmd-account-create-role = Rôle : Player, GameMaster ou Administrator
cmd-account-delete = Supprime un compte.
cmd-account-delete-email = Adresse e-mail du compte à supprimer
cmd-character = Commandes de gestion d'un personnage.
cmd-character-xp = Donne de l'expérience au personnage.
cmd-character-xp-amount = Quantité d'expérience à donner.
cmd-character-level = Fait monter le personnage jusqu'à un niveau.
cmd-character-level-level = Niveau à donner au personnage.
cmd-currency = Commandes de gestion des monnaies du compte et du personnage.
cmd-currency-character = Commandes de gestion des monnaies du personnage.
cmd-currency-character-add = Donne une monnaie au personnage.
cmd-currency-character-add-id = Identifiant de la monnaie à donner.
cmd-currency-character-add-amount = Quantité de monnaie à donner.
cmd-currency-character-list = Liste toutes les monnaies.
cmd-item = Commandes de gestion des objets d'un personnage.
cmd-item-add = Ajoute un objet à l'inventaire, avec une quantité et des charges si on le précise.
cmd-item-add-id = Identifiant de l'objet à créer.
cmd-item-add-quantity = Nombre d'objets à créer.
cmd-item-add-charges = Nombre de charges de l'objet.
cmd-realm = Commandes de gestion du royaume.
cmd-realm-shutdown = Commandes d'arrêt du royaume.
cmd-realm-shutdown-start = Programme l'arrêt du royaume.
cmd-realm-shutdown-start-time = Délai avant l'arrêt (format : jj:hh:mm:ss)
cmd-realm-shutdown-cancel = Annule l'arrêt programmé du royaume.

## Messages des commandes

account-exists = Un compte avec cette adresse existe déjà.
account-created = Compte { $email } créé.
account-deleted = Compte { $email } supprimé.
account-not-found = Aucun compte avec l'adresse { $email }.
character-max-level = Le personnage doit être en dessous du niveau maximum.
character-level-invalid = Le niveau doit être supérieur au niveau actuel du personnage, sans dépasser le niveau maximum.
currency-entry = ID { $id } : { $name }
currency-unknown = Identifiant de monnaie inconnu.
item-unknown = Identifiant d'objet inconnu.
realm-shutdown-pending = Un arrêt du royaume est déjà programmé.
realm-shutdown-none = Aucun arrêt du royaume n'est programmé.
realm-shutdown-started = Le royaume s'arrêtera dans { $time }.
realm-shutdown-cancelled = L'arrêt du royaume est annulé.
