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

---

## English summary

devbenchd asks the agent programs on its host (Claude Code, Codex, OpenCode) for:
- whether each is installed and where,
- its version and the newest release (npm registry, cached for an hour),
- whether it is signed in and how (Claude Code also tells the e-mail),
- how it was installed, read from its path,
- what to run to install it or sign in.

`provider.update` runs the update command of the tool that installed a program. The output comes as `provider.log` events and the state as `provider.updated`. Running sessions keep their version.
