# Provider: die Agent-Programme auf dem Rechner

*English summary at the end.*

`devbenchd` fragt die Agent-Programme auf seinem Rechner, wie es um sie steht: Claude Code, Codex und OpenCode. Die App zeigt das auf der Provider-Seite. DevBench installiert keines davon und meldet sich nirgends an. Das bleibt deine Einrichtung, und DevBench sieht keinen Schlüssel davon.

## Was `providers.list` sagt

Pro Programm:
- **Installiert und wo:** das Programm auf dem PATH.
- **Version:** von `--version`.
- **Angemeldet, wie und als wer:**
  - Claude Code: `claude auth status --text`, mit Anmeldeart und E-Mail. Die App zeigt die E-Mail erst auf Klick.
  - Codex: `codex login status`, mit Anmeldeart (ChatGPT oder API-Schlüssel).
  - OpenCode: `opencode auth list`, mit den gespeicherten Anmeldungen.
- **Neueste Version:** aus der npm-Registry, eine Stunde gemerkt. `fresh` fragt neu.
- **Installationsart:** aus dem Pfad gelesen. Erkannt werden npm, pnpm, Bun, Yarn, Volta, Homebrew, WinGet, Chocolatey und der eigene Installer des Programms.
- **Einrichtung:** Was fehlt, steht als Befehl zum Kopieren da, etwa `npm install -g @openai/codex` oder `codex login`.

Alles zusammen dauert etwa eine Sekunde.

## Aktualisieren

`provider.update` führt den Update-Befehl des Werkzeugs aus, mit dem das Programm installiert wurde:
- npm bleibt npm, Bun bleibt Bun.
- Der eigene Installer aktualisiert sich selbst, etwa mit `claude update`.

Ohne Angabe eines Programms werden alle mit neuerer Version aktualisiert.

Die Ausgabe kommt Zeile für Zeile als Ereignis `provider.log`. Den Stand meldet `provider.updated`: wartet, läuft, fertig, unverändert oder fehlgeschlagen.

- **Ein Update pro Werkzeug:** Zwei Programme, die mit demselben Werkzeug installiert wurden, werden nacheinander aktualisiert.
- **Laufende Sitzungen bleiben, wie sie sind:** Die neue Version gilt ab der nächsten Sitzung. Unter Windows kann eine laufende Sitzung npm am Ersetzen des Programms hindern. Dann schlägt das Update mit Meldung fehl. Beende die Sitzung und versuche es noch einmal.
- **WinGet, Chocolatey und Unbekanntes:** DevBench nennt nur den Befehl zum Ausführen von Hand. Deren Update läuft ohne Fehler durch, ändert aber nichts, wenn man es von hier startet.
- **OpenCode 2:** Ein Update bleibt bei der installierten Hauptversion. Der Wechsel von 1 auf 2 wandelt die Daten von OpenCode um, das entscheidest du.

## Agent, Modell und Effort einer Sitzung

Eine neue Sitzung kann ein Agent-Programm mit Modell und Effort starten (`NewSessionKind::Agent`). Ohne Angabe nimmt das Programm seine eigene Voreinstellung.
- **Claude Code** läuft als Claude-Sitzung, mit Hooks, Status und Fortsetzen, gestartet mit `--model` und `--effort` (low, medium, high, xhigh, max). Modell und Effort bleiben bei der Sitzung und gelten auch beim Fortsetzen.
- **Codex** und **OpenCode** laufen als Programme im Terminal: Codex mit `-m`, Effort als `model_reasoning_effort` und dem Auftrag; OpenCode mit `-m provider/model` und `--prompt`. Der Wächter der Claude-Sandbox arbeitet über die Hooks von Claude Code und gilt für sie nicht: Sie laufen isoliert (Linux) oder ohne Sandbox nach Bestätigung.
- Unter Windows startet DevBench das Programm selbst, nicht das Skript, das npm auf den PATH legt (`codex.cmd`), damit ein Auftrag nie als Shell-Text gelesen wird.

### Ein- und ausschalten, Lieblingsmodelle, ausgeblendete Modelle

`provider.settings` und `provider.settings.set` halten pro Programm fest, was du gewählt hast. Gespeichert wird das in `devbenchd`, auf diesem Rechner:
- **An oder aus:** Ein abgeschaltetes Programm wird beim Anlegen nicht angeboten, und eine Sitzung damit wird verweigert.
- **Favoriten:** Sie stehen zuerst in deiner Reihenfolge. Bei Claude Code kann ein Favorit auch ein voller Modellname sein, den die Liste nicht kennt.
- **Ausgeblendet:** Diese Modelle werden nicht angeboten, und eine Sitzung damit wird verweigert.

`provider.models` liefert die Modelle eines Programms mit diesen Markierungen und den Effort-Stufen, die jedes nimmt. Die Liste wird 10 Minuten gemerkt:
- **Claude Code:** seine Aliase für die neuesten Modelle (fable, opus, sonnet, haiku). Claude Code hat keine Liste zum Abfragen.
- **Codex:** `model/list` über `codex app-server`.
- **OpenCode:** `opencode models`.

---

## English summary

devbenchd asks the agent programs on its host (Claude Code, Codex, OpenCode) for:
- whether each is installed and where,
- its version and the newest release (npm registry, cached for an hour),
- whether it is signed in and how (Claude Code also tells the e-mail),
- how it was installed, read from its path,
- what to run to install it or sign in.

`provider.update` runs the update command of the tool that installed a program. The output comes as `provider.log` events and the state as `provider.updated`. Running sessions keep their version.

A new session can start an agent program with a model and effort (`NewSessionKind::Agent`):
- Claude Code runs as a Claude session with `--model` and `--effort`, kept for resuming.
- Codex and OpenCode run as terminal programs, isolated or direct after confirmation.

Per program, `provider.settings` keeps the user's choices on this machine: on or off, favourite models first, hidden models. A program that is off, or a hidden model, is refused. `provider.models` lists a program's models with these marks.
