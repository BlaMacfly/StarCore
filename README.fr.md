<p align="center">
  <img src="assets/StarCore.png" alt="StarCore" width="360">
</p>

<p align="center">
  <b>Un cœur d'émulateur de serveur WildStar, écrit en Rust.</b><br>
  <a href="README.md">English version</a> · <a href="https://discord.gg/MYWSXw3Kef">Rejoindre le serveur Discord</a>
</p>

---

StarCore est une réécriture en Rust du cœur de [NexusForever](https://github.com/NexusForever/NexusForever),
l'émulateur de serveur WildStar écrit en C#. Il vise le client **WildStar 1.7.8.16042** et conserve **tel quel le schéma
MariaDB** de NexusForever : une installation existante (comptes, personnages) continue de fonctionner, et les deux
serveurs peuvent se relayer sur les mêmes données.

> **État : début du développement.** Les serveurs de connexion (STS et Auth), l'écran des personnages du serveur de
> monde (connexion au royaume, liste, création et suppression des personnages, liste des royaumes) et les premiers pas
> dans le monde fonctionnent : un personnage entre dans le monde, se déplace, voit les autres joueurs et les créatures
> de la base monde de NexusForever, leur parle (dire, crier, emote), chuchote aux autres joueurs, discute dans les
> canaux (les siens, commerce, nexus, celui de sa zone), trouve des joueurs avec `/who`, garde ses amis, rivaux,
> joueurs ignorés et amis de compte, se groupe avec d'autres joueurs (invitations, chef, rôles, appel « prêt »,
> marqueurs, canal de groupe, victoires partagées), fonde et rejoint des guildes, cercles, warparties et équipes
> d'arène (invitations, rangs, canaux, holomarque), envoie et reçoit du courrier avec des objets et des crédits, tape
> des commandes dans la discussion, déplace, porte, divise et détruit ses objets (les objets portés ajoutent leurs
> statistiques et se voient sur le personnage), combat les créatures, qui attaquent, poursuivent et ripostent, gagne
> de l'expérience et des niveaux en les tuant, ramasse leur butin (crédits et équipement), vend aux marchands et leur
> achète, prend des quêtes auprès de ceux qui les donnent ou par les appels du communicateur, les accomplit et les
> rend contre leurs récompenses, meurt et se relève, se déconnecte et se retrouve là où il était. Ils sont vérifiés
> octet par octet contre NexusForever et testés de bout en bout avec un client sans interface, sur un vrai MariaDB
> portant le schéma de NexusForever ; le monde lui-même n'a pas encore été essayé avec le vrai client du jeu.

## Objectifs

- **Un seul exécutable**, un seul fichier de configuration, pas de courtier de messages : STS, Auth et Monde sont des
  modules d'un unique processus `starcore` (chacun peut être désactivé, par exemple pour tourner à côté des services de
  NexusForever).
- **Compatible avec les données de NexusForever** : mêmes bases, même format de compte, mêmes données de jeu extraites
  (`.tbl`, `.bin`, `.nfmap`).
- **Protocole exact au bit près** : chaque primitive et chaque paquet sont vérifiés contre des sorties enregistrées
  depuis les assemblages compilés de NexusForever (voir [`tools/reference-vectors`](tools/reference-vectors)).
- **Messages du serveur traduits** : anglais d'abord, puis français, allemand et chinois, selon la langue du client.

Le plan, phase par phase, est dans [`docs/roadmap.md`](docs/roadmap.md) ; l'étude de NexusForever sur laquelle il
s'appuie est dans [`docs/architecture-analysis.md`](docs/architecture-analysis.md) (documents en anglais, langue
principale du projet).

## Organisation

| Chemin | Contenu |
|---|---|
| `crates/starcore-crypto` | SRP6 (côtés serveur et client), RC4, PacketCrypt |
| `crates/starcore-protocol` | flux de bits, trames, opcodes, messages |
| `crates/starcore-macros` | macros de dérivation qui génèrent l'encodage bit à bit des messages |
| `crates/starcore-data` | lecture des tables de jeu (`.tbl`) et des tables de textes (`.bin`) du client, et des cartes de base de NexusForever (`.nfmap`) |
| `crates/starcore-database` | bases auth, personnages, monde, discussion, amis et groupes de NexusForever (sqlx), contrôle du schéma, stockages en mémoire |
| `crates/starcore-sts` | serveur STS (port 6600) : connexion SRP6, jetons de jeu |
| `crates/starcore-auth` | serveur Auth (port 23115) : contrôle du jeton, envoi vers un royaume |
| `crates/starcore-world` | serveur de monde (port 24000) : connexion au royaume, écran des personnages, création et suppression de personnages, liste des royaumes ; dans le monde : entrée, créatures de la base monde, visibilité, déplacements, discussion locale, commandes dans la discussion, canaux de discussion et chuchotements, amis, groupes, guildes, inventaire et équipement (statistiques des objets), sorts et combat, comportement des créatures, mort et résurrection, expérience et niveaux, butin, marchands et monnaies, déconnexion et sauvegarde |
| `crates/starcore-locale` | traductions des messages du serveur (Fluent) : `en-US`, `fr-FR` |
| `crates/starcore-command` | commandes du serveur (celles de NexusForever) : permissions RBAC, paramètres, aide, arrêt, objets |
| `crates/starcore-soap` | commandes à distance par SOAP, compatibles avec l'`executeCommand` de TrinityCore et d'AzerothCore |
| `crates/starcore-server` | l'exécutable `starcore` : configuration, journaux, serveurs, console, commandes de comptes |
| `crates/starcore-testkit` | client sans interface et MariaDB jetable pour les tests d'intégration |
| `starcore.example.toml` | modèle de configuration |
| `tools/reference-vectors` | programme C# qui enregistre les sorties exactes de NexusForever |
| `vectors/` | les vecteurs de référence enregistrés |
| `docs/` | analyse, feuille de route, notes sur le protocole et les tests |

## Compilation

Nécessite une chaîne Rust stable récente (édition 2024).

```powershell
cargo build --release
cargo test
```

Le test d'intégration de la base tourne sur un MariaDB jetable (dossier de données neuf, port éphémère). Indiquez-lui un
dossier de binaires MariaDB (`mariadbd`, `mariadb-install-db`, `mariadb`) ; un chemin relatif part de la racine du
dépôt :

```powershell
$env:STARCORE_TEST_MARIADB_BIN = "C:\chemin\vers\mariadb\bin"
cargo test -p starcore-testkit --test mariadb -- --include-ignored
```

Les tests qui lisent les tables de jeu d'un vrai client ont besoin des données extraites (le dossier qui contient
`tbl/`) :

```powershell
$env:STARCORE_TEST_DATA = "C:\chemin\vers\Data"
cargo test -p starcore-data -p starcore-world --test client_data -- --include-ignored
```

## Utilisation

Copiez `starcore.example.toml` en `starcore.toml`, renseignez les connexions aux bases auth, personnages, monde,
discussion, amis et groupes de NexusForever (créées et migrées par NexusForever ; StarCore vérifie leur version de
migration mais ne modifie jamais leur schéma ; sans section `[database.world]`, `[database.chat]`,
`[database.friendship]` ou `[database.group]`, ces bases sont cherchées sur le serveur de la base personnages) et
`data_directory`, le dossier des données de jeu extraites. Puis :

```powershell
starcore account create joueur@exemple.fr MonMotDePasse  # --role game-master|administrator
starcore account list
starcore check                                          # bases, versions du schéma, tables de jeu
starcore run                                            # STS (6600), Auth (23115), Monde (24000) ; Ctrl+C arrête
                                                        # (et SOAP, 7878, s'il est activé)
```

Le client se dirige vers StarCore comme vers NexusForever (`/auth=` et `/sts=` sur sa ligne de commande). Le royaume où
il est envoyé est la première ligne de la table `server` dont le serveur de monde répond : celui de StarCore, à
l'adresse et au port de la ligne (`realm_id` dans `[world]`). StarCore et les serveurs de NexusForever ne peuvent pas
écouter sur les mêmes ports en même temps : arrêtez ces derniers, ou désactivez les serveurs de StarCore dont vous ne
voulez pas (`enabled = false`).

Les nouveaux personnages apparaissent là où l'indique la table `character_create` de la base personnages (remplie par
les migrations de NexusForever). Les mondes sont peuplés d'après la base monde, remplie par les fichiers de
[NexusForever.WorldDatabase](https://github.com/NexusForever/NexusForever.WorldDatabase) ; StarCore ne fait que la
lire. Comme NexusForever, StarCore numérote les nouveaux personnages et objets à la suite
des plus grands identifiants trouvés au démarrage : il doit donc être le seul serveur à créer des personnages dans
cette base. Les canaux de discussion personnalisés (`/join nom [mot de passe]`) sont conservés dans la base de
discussion de NexusForever, que StarCore lit au démarrage et met à jour quand les joueurs s'en servent, comme le
serveur de discussion de NexusForever ; les amis, rivaux, joueurs ignorés et amis de compte de même dans sa base
d'amis ; les groupes dans sa base de groupes, où un joueur qui quitte le jeu retrouve son groupe à son retour ; les
guildes dans sa base personnages. Contrairement à NexusForever, les chuchotements d'un joueur ignoré échouent et ses
messages n'arrivent pas à celui qui l'ignore, les membres d'un groupe qui voient mourir une créature partagent
l'expérience, le crédit de quête et le butin de ceux qui l'ont combattue, fonder une guilde coûte son prix, et le chef
d'une guilde peut la confier à un autre membre. Le courrier est aussi dans la base personnages, écrit aussitôt avec les
objets et les crédits qu'il contient ; au bout de trente jours, une lettre qui contient encore quelque chose retourne à
son expéditeur.

### Commandes : console et SOAP

`starcore run` lit les commandes tapées dans sa fenêtre (`help` les liste ; le rôle `Console` de NexusForever décide de
ce qui est permis) : `account create quelqun@exemple.fr MotDePasse GameMaster`, `account delete …`,
`realm shutdown start 00:05:00`, `realm shutdown cancel`. La langue des réponses se règle dans `[console]`
(`fr-FR`). En jeu, une ligne de discussion qui commence par `!` lance une commande avec les permissions du compte du
joueur (`!help`) ; la réponse arrive dans le canal système, dans la langue de `[world]`. En jeu, comme sur
NexusForever, `!item add <itemId> [quantité] [charges]` met des objets dans l'inventaire du joueur,
`!character xp <quantité>` donne de l'expérience, `!character level <niveau>` fait monter le joueur à un niveau,
`!currency character add <idMonnaie> <quantité>` donne des monnaies (`currency character list` les liste ; les crédits
ont l'identifiant 1), et `!quest list`, `!quest add <idQuête>`, `!quest achieve <idQuête>`,
`!quest achieveobjective <idQuête> <index>`, `!quest objective <type> <donnée> [progression]` et
`!quest kill <idCréature> [quantité]` gèrent les quêtes du joueur.

Le courrier s'envoie à n'importe quel personnage, en jeu ou non, depuis le jeu comme depuis la console ou SOAP :
`send mail <nom> "<objet>" "<texte>"`, `send items <nom> "<objet>" "<texte>" <idObjet>[:<quantité>] …` et
`send money <nom> "<objet>" "<texte>" <crédits>` (en cuivre). Un nom qui contient une espace se met entre guillemets.

Avec `[soap] enabled = true`, les mêmes commandes s'ouvrent aux autres programmes comme TrinityCore et AzerothCore
ouvrent les leurs : SOAP 1.1 sur HTTP, port 7878, une seule opération `executeCommand(command) → result`,
identifiants HTTP Basic d'un compte qui a le rôle `Administrator` (son adresse e-mail et son mot de passe). Les outils
écrits pour ces serveurs (pages d'inscription, robots Discord, panneaux d'administration) fonctionnent tels quels,
qu'ils utilisent l'espace de noms `urn:TC` ou `urn:AC`. Une commande qui échoue reçoit une erreur SOAP (`Fault`) qui
contient sa sortie ; `Accept-Language: fr` donne la sortie en français. Depuis PowerShell :

```powershell
$body = '<?xml version="1.0"?><SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/" xmlns:ns1="urn:TC"><SOAP-ENV:Body><ns1:executeCommand><command>help</command></ns1:executeCommand></SOAP-ENV:Body></SOAP-ENV:Envelope>'
$identifiants = Get-Credential   # adresse e-mail et mot de passe d'un compte Administrator
Invoke-WebRequest -Uri http://127.0.0.1:7878/ -Method Post -Body $body -ContentType 'text/xml' -Credential $identifiants -Headers @{ 'Accept-Language' = 'fr' }
```

Le HTTP simple laisse voir le mot de passe sur le réseau : gardez SOAP sur `127.0.0.1`, ou derrière un proxy TLS ;
`allowed_ips` limite les clients autorisés.

## Données du jeu

StarCore a besoin de données extraites d'un client WildStar que vous possédez (tables de jeu, cartes), produites par le
MapGenerator de NexusForever : le serveur de monde lit les tables de jeu de `<data_directory>/tbl` et les cartes de base
de `<data_directory>/map` (pour la zone où un personnage est sauvegardé). **Ces données ne sont jamais distribuées avec
StarCore** et ne doivent jamais être ajoutées à ce dépôt.

## Licence et remerciements

StarCore est un portage de NexusForever : c'en est donc une œuvre dérivée, distribuée sous la même licence, la
**GNU Affero General Public License v3.0** ([`LICENSE`](LICENSE), SPDX `AGPL-3.0-only`). En résumé : vous pouvez
l'utiliser, le modifier et le partager, mais toute version modifiée que vous distribuez, **ou que vous mettez à la
disposition de joueurs par le réseau**, doit être accompagnée de son code source, sous la même licence.

L'essentiel de ce que StarCore sait du protocole et du jeu WildStar vient du projet NexusForever et de ses
contributeurs ; qu'ils en soient remerciés.

WildStar est une marque de NCSOFT Corporation. StarCore est un projet de fans, sans lien avec NCSOFT ni Carbine Studios
et non approuvé par eux.
