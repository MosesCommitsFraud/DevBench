# Releases und automatische Updates

*English summary at the end.*

Installierte DevBench-Kopien aktualisieren sich selbst über GitHub Releases. Die App fragt 10 Sekunden nach dem Start und danach alle sechs Stunden still die Datei `latest.json` des neuesten Releases ab. Gibt es eine neuere Version, steht unten in der Seitenleiste „Version x.y.z is available“ mit **Install**: Die App lädt das Update mit Fortschritt, prüft seine Signatur, installiert es und startet neu.

Jedes Update ist mit einem privaten Schlüssel signiert. Die App enthält den passenden öffentlichen Schlüssel ([`apps/desktop/resources/update-key.pub`](../apps/desktop/resources/update-key.pub)) und lehnt alles ab, was nicht damit signiert ist. Es ist derselbe Schlüssel, mit dem die frühere Tauri-App ihre Updates signiert bekam; ein Test prüft, dass beide öffentlichen Schlüssel gleich sind.

## Einmalig einrichten

1. **Signaturschlüssel** (schon erledigt, liegt unter `~/.tauri/devbench.key`, der öffentliche Teil steht in `update-key.pub` und `tauri.conf.json`). Geht er verloren, können installierte Kopien keine Updates mehr annehmen und müssen einmal von Hand neu installiert werden. Den privaten Schlüssel **nie** committen und sicher aufbewahren (z. B. im Passwort-Manager).

2. **Secret im GitHub-Repository:** *Settings* → *Secrets and variables* → *Actions* → *New repository secret*, Name `TAURI_SIGNING_PRIVATE_KEY`, Wert: der Inhalt von `~/.tauri/devbench.key`. Oder mit der GitHub CLI:

   ```sh
   gh secret set TAURI_SIGNING_PRIVATE_KEY -R MosesCommitsFraud/DevBench < ~/.tauri/devbench.key
   ```

   Hat der Schlüssel ein Passwort, zusätzlich `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Ein beim Kopieren aus PowerShell eingeschleppter BOM oder Zeilenumbruch wird im Workflow entfernt.

## Eine neue Version veröffentlichen

master ist geschützt: Auch die Version kommt per Pull Request.

1. Auf einem Branch die Version setzen: `npm run set-version 0.5.0`. Das ändert `Cargo.toml` und `Cargo.lock` (und, solange es sie gibt, `package.json` und `tauri.conf.json`).
2. Committen, pushen und einen PR mit dem Titel `Version 0.5.0` öffnen. Ist die CI grün, mergen.
3. Nach dem Merge merkt der Workflow ([`.github/workflows/release.yml`](../.github/workflows/release.yml)), dass es für die Version in `Cargo.toml` noch keinen Tag gibt. Er legt den Tag `v0.5.0` auf den Merge-Commit, sammelt die Commits seit dem letzten Release als Änderungsliste und öffnet einen **Entwurf** (Draft). Dann baut er die App mit [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) für Windows, Linux und macOS (Apple Silicon und Intel), signiert die Update-Dateien und hängt Installer, Signaturen und `latest.json` an.
4. Unter *Releases* den Entwurf prüfen und **Publish release** klicken. Erst dann sehen installierte Apps das Update: `releases/latest/download/…` zeigt nur auf veröffentlichte Releases.

Schlägt ein Build fehl: *Actions* → **Release** → **Run workflow** baut die aktuelle Version noch einmal. Einen Tag `v0.5.0` von Hand zu pushen geht ebenfalls.

## Der Wechsel von der Tauri-App

Bis Version 0.4 war DevBench eine Tauri-App, die native App lief daneben als **DevBench Preview**. Ab dem ersten Release mit diesem Workflow gibt es nur noch die native App, und sie heißt **DevBench**:

- **`latest.json`** ist die Datei, die auch installierte Tauri-Kopien lesen. Sie zeigt jetzt auf die native App. Damit wechseln sie mit ihrem nächsten Update von selbst:
  - **Windows:** Die Tauri-App führt den neuen Installer still aus (`/P`, danach `/R`). Er installiert in denselben Ordner (`%LOCALAPPDATA%\DevBench`), übernimmt Startmenü- und Deinstallations-Eintrag und startet die native App. Die alte `devbench.exe` bleibt liegen, so funktioniert `devbench.exe mcp` in bestehenden Agent-Einstellungen weiter.
  - **macOS:** Das Update ersetzt `DevBench.app` an seinem Platz. Die macOS-Einträge stehen in `latest.json` doppelt, als `macos-…` für die native App und als `darwin-…` für den Updater der Tauri-App. Der Neustart danach liest das Programm aus der `Info.plist` des neuen Bundles und startet so die native App.
  - **Linux (AppImage):** Das Update ersetzt die AppImage-Datei. `.deb` und `.rpm` gibt es nicht mehr; wer sie installiert hat, lädt einmal das AppImage.
  - Eine per `.msi` installierte Tauri-Kopie bekommt den Installer für den Benutzer-Ordner. Die alte Installation unter *Programme* entfernt man danach von Hand.
- **Server, VMs und Einstellungen** bleiben, wie sie sind: Beide Apps lesen dieselbe `config.toml` im Config-Ordner von DevBench. Nur die Theme-Wahl der Tauri-App (Hell/Dunkel) wird nicht übernommen.
- **`latest-app.json`** gibt es weiter, mit demselben Inhalt, für Kopien von DevBench Preview. Sie installieren sich als DevBench in `%LOCALAPPDATA%\DevBench`; der Ordner `DevBench Preview` und sein Eintrag bleiben und lassen sich deinstallieren.
- `devbench-app mcp` startet den MCP-Server ebenfalls, für Agenten, die mit dem Pfad der App (unter Linux dem AppImage) eingerichtet sind.

## Lokal bauen und ein Update ausprobieren

- `cargo build --release -p devbench-app -p devbenchd`, dann `cargo packager -p devbench-app --release --formats nsis` (unter Linux `appimage`, unter macOS `app,dmg`). Signiert wird nur, wenn `CARGO_PACKAGER_SIGN_PRIVATE_KEY` gesetzt ist.
- Ein Update lokal ausprobieren (nur Debug-Builds): `DEVBENCH_UPDATE_URL` zeigt auf eine eigene `latest.json`, `DEVBENCH_UPDATE_KEY` auf einen eigenen öffentlichen Schlüssel, und `DEVBENCH_PRETEND_VERSION` lässt die App älter aussehen.

## Was Nutzer bekommen

| System | Erstinstallation | Update |
|--------|------------------|--------|
| Windows | `DevBench_x.y.z_x64-setup.exe` (NSIS, pro Benutzer, ohne Admin-Rechte) | automatisch in der App |
| macOS | `DevBench_x.y.z_aarch64.dmg` oder `…_x86_64.dmg` | automatisch in der App |
| Linux | `DevBench_x.y.z_amd64.AppImage` | automatisch in der App |

### Code-Signierung des Betriebssystems

Die Update-Signatur oben ist etwas anderes als die Code-Signierung durch Microsoft bzw. Apple. Ohne Code-Signing-Zertifikat:

- **Windows** zeigt beim ersten Installieren eine SmartScreen-Warnung („Unbekannter Herausgeber“) → *Weitere Informationen* → *Trotzdem ausführen*. Updates laufen danach ohne Warnung.
- **macOS** blockiert die App zunächst → im Finder Rechtsklick → *Öffnen*, oder *Systemeinstellungen* → *Datenschutz & Sicherheit* → *Trotzdem öffnen*.

---

## English summary

Installed copies update themselves from GitHub Releases: the app checks `latest.json` 10 seconds after start and every six hours, shows an available version at the bottom of the sidebar and installs it with progress after checking its signature against `apps/desktop/resources/update-key.pub` (the same key the former Tauri app's updates were signed with).

**One-time setup:** the signing key lives in `~/.tauri/devbench.key` (never commit it; losing it means installed copies cannot update). Add its content as the repository secret `TAURI_SIGNING_PRIVATE_KEY`.

**Each release:** run `npm run set-version 0.5.0` on a branch, open a PR titled `Version 0.5.0` and merge it once CI is green. The release workflow tags the merge commit, opens a draft with the commit list and builds the app with cargo-packager for Windows (NSIS per user), Linux (AppImage) and macOS (Apple Silicon and Intel, app bundle and disk image), with signed update bundles and `latest.json`. Publish the draft to roll it out.

**Switching from the Tauri app:** `latest.json` is the file installed Tauri copies read, and it now points at the native app, so they move over with their next update. On Windows the new installer goes into the same folder (`%LOCALAPPDATA%\DevBench`), takes over the Start menu and uninstall entries, and leaves the old `devbench.exe`, so `devbench.exe mcp` in existing agent setups keeps working. On macOS the update replaces `DevBench.app` (macOS entries appear as both `macos-…` and `darwin-…`); on Linux it replaces the AppImage (no more `.deb`/`.rpm`). Servers, VMs and settings stay, since both apps read the same `config.toml`. `latest-app.json` stays for copies of DevBench Preview, with the same content. `devbench-app mcp` starts the MCP server too.
