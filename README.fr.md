<p align="center">
  <img src="assets/StarCore.png" alt="StarCore" width="360">
</p>

<p align="center">
  <b>Un cœur d'émulateur de serveur WildStar, écrit en Rust.</b><br>
  <a href="README.md">English version</a>
</p>

---

StarCore est une réécriture en Rust du cœur de [NexusForever](https://github.com/NexusForever/NexusForever),
l'émulateur de serveur WildStar écrit en C#. Il vise le client **WildStar 1.7.8.16042** et conserve **tel quel le schéma
MariaDB** de NexusForever : une installation existante (comptes, personnages) continue de fonctionner, et les deux
serveurs peuvent se relayer sur les mêmes données.

> **État : début du développement.** Les serveurs de connexion (STS et Auth) fonctionnent : ils sont vérifiés octet par
> octet contre NexusForever et testés de bout en bout avec un client sans interface, sur un vrai MariaDB portant le
> schéma de NexusForever. Ils n'ont pas encore été essayés avec le vrai client du jeu. StarCore ne fait pas encore
> tourner le monde du jeu : utilisez pour cela le WorldServer de NexusForever.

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
| `crates/starcore-database` | base auth de NexusForever (sqlx), contrôle du schéma, stockage en mémoire pour les tests |
| `crates/starcore-sts` | serveur STS (port 6600) : connexion SRP6, jetons de jeu |
| `crates/starcore-auth` | serveur Auth (port 23115) : contrôle du jeton, envoi vers un royaume |
| `crates/starcore-server` | l'exécutable `starcore` : configuration, journaux, serveurs, commandes de comptes |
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

## Utilisation

Copiez `starcore.example.toml` en `starcore.toml` et renseignez la connexion à la base auth de NexusForever (créée et
migrée par NexusForever ; StarCore vérifie sa version de migration mais ne modifie jamais son schéma). Puis :

```powershell
starcore account create joueur@exemple.fr MonMotDePasse  # --role game-master|administrator
starcore account list
starcore check                                          # connexion à la base et version du schéma
starcore run                                            # STS (6600) et Auth (23115) ; Ctrl+C arrête
```

Le client se dirige vers StarCore comme vers NexusForever (`/auth=` et `/sts=` sur sa ligne de commande). Le royaume où
il est envoyé est la première ligne de la table `server` dont le serveur de monde répond : pour l'instant le
WorldServer de NexusForever. StarCore et les serveurs STS et Auth de NexusForever ne peuvent pas écouter sur les mêmes
ports en même temps : arrêtez ces derniers, ou désactivez l'un des serveurs de StarCore (`enabled = false`).

## Données du jeu

StarCore a besoin de données extraites d'un client WildStar que vous possédez (tables de jeu, cartes), produites par le
MapGenerator de NexusForever. **Ces données ne sont jamais distribuées avec StarCore** et ne doivent jamais être
ajoutées à ce dépôt.

## Licence et remerciements

StarCore est un portage de NexusForever : c'en est donc une œuvre dérivée, distribuée sous la même licence, la
**GNU Affero General Public License v3.0** ([`LICENSE`](LICENSE), SPDX `AGPL-3.0-only`). En résumé : vous pouvez
l'utiliser, le modifier et le partager, mais toute version modifiée que vous distribuez, **ou que vous mettez à la
disposition de joueurs par le réseau**, doit être accompagnée de son code source, sous la même licence.

L'essentiel de ce que StarCore sait du protocole et du jeu WildStar vient du projet NexusForever et de ses
contributeurs ; qu'ils en soient remerciés.

WildStar est une marque de NCSOFT Corporation. StarCore est un projet de fans, sans lien avec NCSOFT ni Carbine Studios
et non approuvé par eux.
