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
cmd-quest = Commandes de gestion des quêtes d'un personnage.
cmd-quest-list = Liste les quêtes en cours.
cmd-quest-add = Donne une quête au personnage.
cmd-quest-add-id = Identifiant de la quête à donner.
cmd-quest-achieve = Accomplit une quête en cours en remplissant tous ses objectifs.
cmd-quest-achieve-id = Identifiant de la quête à accomplir.
cmd-quest-achieveobjective = Remplit un seul objectif d'une quête en cours.
cmd-quest-achieveobjective-id = Identifiant de la quête.
cmd-quest-achieveobjective-index = Rang de l'objectif dans la quête.
cmd-quest-objective = Fait avancer tous les objectifs de quête d'un type.
cmd-quest-objective-type = Type des objectifs à faire avancer, en nombre.
cmd-quest-objective-data = Valeur que les objectifs doivent avoir.
cmd-quest-objective-progress = De combien faire avancer les objectifs.
cmd-quest-kill = Fait avancer les objectifs de quête qui demandent de tuer une créature.
cmd-quest-kill-id = Identifiant de la créature.
cmd-quest-kill-quantity = Nombre de créatures tuées.
cmd-realm = Commandes de gestion du royaume.
cmd-realm-shutdown = Commandes d'arrêt du royaume.
cmd-realm-shutdown-start = Programme l'arrêt du royaume.
cmd-realm-shutdown-start-time = Délai avant l'arrêt (format : jj:hh:mm:ss)
cmd-realm-shutdown-cancel = Annule l'arrêt programmé du royaume.
cmd-send = Commandes d'envoi de courrier à un personnage, en jeu ou non.
cmd-send-mail = Envoie une lettre à un personnage.
cmd-send-items = Envoie une lettre avec des objets à un personnage.
cmd-send-items-items = Objets à créer : des identifiants, chacun avec une quantité après deux-points s'il en faut plusieurs (1234 5678:20).
cmd-send-money = Envoie une lettre avec des crédits à un personnage.
cmd-send-money-credits = Montant des crédits, en cuivre (10000 pour une pièce d'or).
cmd-send-name = Nom du personnage.
cmd-send-subject = Objet de la lettre, entre guillemets doubles s'il contient des espaces.
cmd-send-message = Texte de la lettre, entre guillemets doubles s'il contient des espaces.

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
quest-list-header = Quêtes en cours de { $name }
quest-list-separator = =============================
quest-invalid = Identifiant de quête inconnu : { $id }.
quest-not-taken = La quête { $id } ne peut pas être prise maintenant.
quest-not-active = La quête { $id } n'est pas en cours.
quest-objective-invalid = La quête { $id } n'a pas d'objectif { $index }.
quest-killed = Créature { $creature } tuée { $quantity } fois.
realm-shutdown-pending = Un arrêt du royaume est déjà programmé.
realm-shutdown-none = Aucun arrêt du royaume n'est programmé.
realm-shutdown-started = Le royaume s'arrêtera dans { $time }.
realm-shutdown-cancelled = L'arrêt du royaume est annulé.
send-done = Lettre envoyée à { $name }.
send-no-character = Aucun personnage ne porte ce nom.
send-item-unknown = Identifiant d'objet inconnu : { $id }.
send-too-many-items = Une lettre ne peut pas contenir autant d'objets.
send-text-too-long = L'objet ou le texte de la lettre est trop long.
send-unavailable = Le courrier n'est pas disponible : le serveur du monde ne tourne pas.
