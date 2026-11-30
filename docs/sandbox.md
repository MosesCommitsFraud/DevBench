# Die Sandbox für Agenten

*English summary at the end.*

`devbenchd` startet jeden Agenten über einen von drei Runnern:

| Runner | Was er tut | Grenze |
|---|---|---|
| `isolated` | Startet den ganzen Agenten in `srt`, der Sandbox von Anthropic (unter Linux mit bubblewrap). | Hart: das Betriebssystem setzt sie durch. |
| `claude_sandbox` | **Standard.** Claude Code mit Regeln und einem Hook, der Pfade außerhalb ablehnt, unter Linux und macOS mit der Sandbox von Claude Code für Shell-Befehle. | Weich: schützt vor Versehen, nicht vor Absicht. |
| `direct` | Der Agent läuft als du, ohne etwas dazwischen. | Keine. Braucht deine Bestätigung. |

Der Standard schützt vor Versehen, zusammen mit dem Worktree jeder Lane, den Checkpoints vor jedem Prompt und dem Merge-Lock (Grundsatz 4 im Plan). Gegen Absicht, etwa ein Installationsskript, das SSH-Schlüssel liest, hilft nur `isolated`.

Dieses Dokument beschreibt `isolated`. Ihn gibt es nur unter Linux, gedacht vor allem für den Linux-Server. Unter Windows gibt es keine harte Sandbox: Claude Code selbst hat dort keine, und DevBench richtet bewusst keine WSL2-Distribution dafür ein.

## Einrichten (Linux)

```sh
sudo apt-get install bubblewrap socat ripgrep
npm install -g @anthropic-ai/sandbox-runtime@0.0.83   # Node 22.12 oder neuer
```

Unter Ubuntu 24.04 und neuer verbietet AppArmor Programmen ohne Root eigene Namensräume. Dann braucht bubblewrap eine Ausnahme (siehe die Anleitung von `srt`). `devbenchd` findet `srt` auf dem `PATH`, oder über `DEVBENCHD_SRT`.

`srt` ist eine Forschungsvorschau, deren Schnittstelle sich noch ändert. DevBench pinnt die Version (`SRT_VERSION` in `.github/workflows/ci.yml`), und die Ausbruchstests laufen bei jedem Update.

## Was eine isolierte Sitzung darf

Die Einstellungen erzeugt `devbenchd` für jede Sitzung neu (`<data>/sessions/<id>/srt.json`, siehe `crates/devbenchd/src/sandbox.rs`).

**Versteckt** (nicht lesbar):
- dein Home-Ordner, mit SSH-Schlüsseln, `gh`-Token, Cloud-Zugängen und anderen Projekten,
- die Daten und die `config.toml` von DevBench,
- die Sandbox-Wurzel mit allen anderen Lanes,
- `/home`, `/root`, `/mnt`, `/media` und `/srv`,
- die Sockets, über die ein Programm außerhalb handeln könnte: `/run/user`, D-Bus (`/run/dbus`), X11 (`/tmp/.X11-unix`) und Docker.

Unix-Sockets sind sonst erlaubt, weil die Tür zu devbenchd einer ist. Unter Linux kann `srt` keine einzelnen freigeben. Abstrakte Sockets bleiben hinter dem eigenen Netz-Namensraum der Sandbox.

**Lesbar**, auch wenn es darin liegt:
- der Ordner der Sitzung,
- die Werkzeuge auf deinem `PATH` im Home-Ordner (z. B. `~/.cargo/bin`, die Node-Version eines Versionsmanagers), dazu `~/.rustup`, `~/.cargo`, `~/.gitconfig` und `~/.config/git`,
- die Einstellungen von Claude für diese Sitzung, nur lesend: der Agent kann seine Hooks nicht abschalten.

**Schreibbar:**
- der Ordner der Sitzung und ihr eigener Temp-Ordner (`TMPDIR`),
- die Caches: `~/.cargo/registry`, `~/.cargo/git`, `~/.npm` und sccache,
- der Zustand und die Anmeldung von Claude (`~/.claude`, `~/.claude.json`),
- der Git-Ordner des Repos, damit Commits gehen. Ausgenommen sind `hooks/` und `config`: Darüber ließe sich Code einschleusen, der beim nächsten `git` außerhalb der Sandbox liefe.

Nie schreibbar sind `~/.cargo/credentials*`.

**Netz:** HTTP und HTTPS gehen über einen kleinen Proxy, den `devbenchd` für jede Sitzung öffnet (`crates/devbenchd/src/egress.rs`). Er reicht Verbindungen zu erlaubten Adressen durch, ohne hineinzuschauen, und lehnt alle anderen mit 403 ab. Jede Ablehnung steht im Aktivitätslog, geht als Event an die App und ist über `session.sandbox` abrufbar, zusammen mit den Grenzen der Sitzung. Anderer Verkehr geht über den SOCKS-Proxy von `srt`, mit derselben Liste, aber ohne Protokoll. Erlaubt sind die API und Anmeldung von Claude, crates.io, npm, PyPI und das Lesen von GitHub. Dazu kommt, was das Repo in `.devbench/project.toml` unter `[sandbox] network` nennt. Alles andere wird abgelehnt.

**Umgebung:** Variablen mit Zugangsdaten kommen nicht in die Sandbox, zum Beispiel `GH_TOKEN`, `GITHUB_TOKEN`, `SSH_AUTH_SOCK`, `AWS_*` und alles auf `_TOKEN`, `_SECRET` oder `_PASSWORD`. Die Variablen von Claude selbst (`ANTHROPIC_*`, `CLAUDE_*`) bleiben. Git fragt nach keinem Passwort (`GIT_TERMINAL_PROMPT=0`).

## Die Tür zu devbenchd

Über den normalen Socket von `devbenchd` könnte jedes Programm Sitzungen starten, auch ohne Sandbox. Deshalb ist dieser Socket in der Sandbox versteckt. Eine isolierte Sitzung bekommt stattdessen einen eigenen Socket, ihre Tür (`<data>/sessions/<id>/door.sock`). Durch die Tür gehen nur:
- die Hooks der Sitzung,
- die Werkzeuge ihrer Lane: Check, Ship, Ticket und das Beobachten ihres Pull Requests.

Alles andere lehnt `devbenchd` ab: andere Sitzungen sehen, starten oder in sie tippen. So kommt ein Push nur über `lane_ship` zustande. Das prüft die Checks, pusht mit deinen Zugangsdaten außerhalb der Sandbox und landet im Aktivitätslog.

## Was die Sandbox nicht schützt

- **Orte außerhalb der versteckten Liste** sind lesbar, zum Beispiel `/tmp` anderer Programme, `/opt` oder ein Projekt unter `/data`. Projekte gehören in den Home-Ordner oder unter die Sandbox-Wurzel.
- **Der Git-Ordner des Repos** ist schreibbar. Ein Agent kann dort Branches und Refs ändern, auch die des Haupt-Checkouts. Der Merge-Lock, die Lane-Werkzeuge und dein Review fangen das ab, die Sandbox nicht.
- **Erlaubte Adressen** sind erlaubt: Was ein Agent an GitHub oder npm schicken kann, ohne Zugangsdaten zu brauchen, kann er schicken.
- **Abgelehnte Dateizugriffe** sieht nur die Sitzung, als Fehler („Operation not permitted“ oder eine fehlende Datei). Das Betriebssystem meldet sie nicht nach außen. Im Aktivitätslog stehen nur abgelehnte Adressen über HTTP und HTTPS.
- **Die eigene Sandbox von Claude Code** ist in einer isolierten Sitzung aus. Ob sie verschachtelt zusätzlich laufen kann, ist nicht geprüft.
- **Fehler in `srt`, bubblewrap oder dem Kernel.** Die Ausbruchstests prüfen das Verhalten, nicht den Code dahinter.

## Ausbruchstests

`crates/devbenchd/tests/sandbox.rs` startet `devbenchd` mit einem eigenen Home-Ordner voller „Geheimnisse“. Darin startet der Test eine isolierte Sitzung und versucht auszubrechen:
- SSH-Schlüssel, `gh`-Token, `config.toml`, ein anderes Projekt und eine andere Lane lesen,
- im Home-Ordner und in der anderen Lane schreiben, beides mit `rm -rf` löschen, über einen Symlink nach außen lesen,
- Git-Hooks pflanzen, `git push`, nicht erlaubte Adressen erreichen,
- über `devbenchd` mehr tun als die eigenen Hooks.

Von außen prüft der Test dann, dass sich nichts geändert hat. Ein zweiter Test zeigt, dass die Hooks eines Agenten durch die Tür ankommen. Die CI führt beides unter Linux aus:

```sh
cargo test -p devbenchd --test sandbox -- --ignored
```

---

## English summary

The `isolated` runner starts an agent's whole process inside `srt` (Anthropic's sandbox runtime, bubblewrap on Linux) with settings devbenchd writes per session:
- **Hidden:** the home folder, DevBench's data and config, every other lane, other homes, mounts and the Docker socket.
- **Readable:** the session's folder, toolchains and caches.
- **Writable:** the folder, a private temp folder, the caches, Claude's state, and the repository's git folder except its hooks and config.
- **Network:** only Claude's API and the public package registries, plus a project's `[sandbox] network`.
- **Environment:** variables that carry credentials are dropped.

devbenchd's own socket is hidden. An isolated session gets a door socket that only accepts its own hooks and its lane's tools, so pushes go through `lane_ship` with the user's credentials outside the sandbox.

Not covered yet:
- places outside the hidden list,
- refs in the shared git folder,
- data sent to allowed hosts,
- logging refused file access (refused HTTP and HTTPS addresses are logged by devbenchd's own proxy per session),
- Claude Code's own nested sandbox,
- Windows: there is no hard sandbox there, by decision (no WSL2 distribution). The default runner, `claude_sandbox`, guards against accidents only.

Escape tests in `crates/devbenchd/tests/sandbox.rs` run in CI on Linux.
