# Releases und automatische Updates

*English summary at the end.*

Installierte DevBench-Kopien aktualisieren sich selbst über GitHub Releases. Beim Start fragt die App still die Datei `latest.json` des neuesten Releases ab. Gibt es eine neuere Version, erscheint an **Einstellungen** in der Seitenleiste ein Badge „Update“, und die Karte **Version** in den Einstellungen zeigt Version und Änderungen mit **Jetzt aktualisieren**. Ein Klick lädt das Update (mit Fortschritt), prüft seine Signatur, installiert es und startet DevBench neu. Dort gibt es auch **Nach Updates suchen**.

Dahinter steckt das [Tauri-Updater-Plugin](https://v2.tauri.app/plugin/updater/). Jedes Update ist mit einem privaten Schlüssel signiert; die App enthält den passenden öffentlichen Schlüssel (`plugins.updater.pubkey` in [`src-tauri/tauri.conf.json`](../src-tauri/tauri.conf.json)) und lehnt alles ab, was nicht damit signiert ist.

## Einmalig einrichten

1. **Signaturschlüssel** (schon erledigt, liegt unter `~/.tauri/devbench.key`, der öffentliche Teil steht in `tauri.conf.json`). Neu erzeugen nur, wenn er verloren ist:

   ```sh
   npm run tauri signer generate -- --ci -w ~/.tauri/devbench.key
   ```

   Den privaten Schlüssel `~/.tauri/devbench.key` **nie** committen und sicher aufbewahren (z. B. im Passwort-Manager). Geht er verloren, können installierte Kopien keine Updates mehr annehmen und müssen einmal von Hand neu installiert werden. Nach einem neuen Schlüssel den Inhalt von `devbench.key.pub` in `tauri.conf.json` eintragen.

2. **Secret im GitHub-Repository:** *Settings* → *Secrets and variables* → *Actions* → *New repository secret*, Name `TAURI_SIGNING_PRIVATE_KEY`, Wert: der Inhalt von `~/.tauri/devbench.key`. Oder mit der GitHub CLI:

   ```sh
   gh secret set TAURI_SIGNING_PRIVATE_KEY -R MosesCommitsFraud/DevBench < ~/.tauri/devbench.key
   ```

   Hat der Schlüssel ein Passwort, zusätzlich `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Ein beim Kopieren aus PowerShell eingeschleppter BOM oder Zeilenumbruch wird im Workflow entfernt.

Ein lokales `npm run tauri build` signiert die Update-Dateien ebenfalls und braucht dafür den Schlüssel in der Umgebung: `$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content ~/.tauri/devbench.key -Raw`.

## Eine neue Version veröffentlichen

master ist geschützt: Auch die Version kommt per Pull Request.

1. Auf einem Branch die Version setzen: `npm run set-version 0.2.0`. Das ändert `package.json`, `tauri.conf.json`, `Cargo.toml` und `Cargo.lock`.
2. Committen, pushen und einen PR mit dem Titel `Version 0.2.0` öffnen. Ist die CI grün, mergen.
3. Nach dem Merge merkt der Workflow ([`.github/workflows/release.yml`](../.github/workflows/release.yml)), dass es für die Version in `tauri.conf.json` noch keinen Tag gibt. Er legt den Tag `v0.2.0` auf den Merge-Commit, sammelt die Commits seit dem letzten Release als Änderungsliste und baut für Windows, Linux und macOS (Apple Silicon und Intel). Ergebnis ist ein **Entwurf** (Draft) mit allen Installern, den signierten Update-Dateien und `latest.json`. Das dauert etwa 15–25 Minuten.
4. Unter *Releases* den Entwurf prüfen und **Publish release** klicken. Erst dann sehen installierte Apps das Update: `releases/latest/download/…` zeigt nur auf veröffentlichte Releases.

Schlägt ein Build fehl: *Actions* → **Release** → **Run workflow** baut die aktuelle Version noch einmal. Einen Tag `v0.2.0` von Hand zu pushen geht ebenfalls.

## Die native App (DevBench Preview)

Die GPUI-App aus `apps/desktop` läuft bis Phase 8 neben der Tauri-App und heißt so lange **DevBench Preview**: eigener Installationsordner (`%LOCALAPPDATA%\DevBench Preview`), eigener Startmenü-Eintrag, eigener Deinstallations-Eintrag. Sie kommt mit demselben Release und demselben Signaturschlüssel, aber mit einer eigenen Update-Datei `latest-app.json`, damit die Tauri-App ihr `latest.json` behält.

- Der Workflow baut sie nach der Tauri-App für Windows (NSIS pro Benutzer, ohne Admin-Rechte) und Linux (AppImage) mit [cargo-packager](https://github.com/crabnebula-dev/cargo-packager), signiert mit `TAURI_SIGNING_PRIVATE_KEY` und hängt Installer, Signaturen und `latest-app.json` an den Entwurf. devbenchd liegt im selben Paket.
- Die App sucht beim Start (nach 10 Sekunden) und danach alle sechs Stunden nach `releases/latest/download/latest-app.json`. Gibt es eine neuere Version, steht unten in der Seitenleiste „Version x.y.z is available“ mit **Install**: Die App lädt das Update mit Fortschritt, prüft die Signatur gegen `apps/desktop/resources/update-key.pub` (der öffentliche Teil desselben Schlüssels, ein Test prüft, dass er zu `tauri.conf.json` passt), installiert es und startet neu.
- Lokal bauen: `cargo build --release -p devbench-app -p devbenchd`, dann `cargo packager -p devbench-app --release --formats nsis` (unter Linux `appimage`). Signiert wird nur, wenn `CARGO_PACKAGER_SIGN_PRIVATE_KEY` gesetzt ist.
- Ein Update lokal ausprobieren (nur Debug-Builds): `DEVBENCH_UPDATE_URL` zeigt auf eine eigene `latest-app.json`, `DEVBENCH_UPDATE_KEY` auf einen eigenen öffentlichen Schlüssel, und `DEVBENCH_PRETEND_VERSION` lässt die App älter aussehen.

## Was Nutzer bekommen

| System | Erstinstallation | Update |
|--------|------------------|--------|
| Windows | `DevBench_x.y.z_x64-setup.exe` (NSIS) oder `.msi` | automatisch in der App (stiller Installer) |
| macOS | `.dmg` | automatisch in der App |
| Linux | `.AppImage`, `.deb`, `.rpm` | automatisch nur beim **AppImage**; `.deb`/`.rpm` neu herunterladen |
| Windows, DevBench Preview | `DevBench-Preview_x.y.z_x64-setup.exe` (NSIS, pro Benutzer) | automatisch in der App |
| Linux, DevBench Preview | `DevBench-Preview_x.y.z_amd64.AppImage` | automatisch in der App |

### Code-Signierung des Betriebssystems

Die Update-Signatur oben ist etwas anderes als die Code-Signierung durch Microsoft bzw. Apple. Ohne Code-Signing-Zertifikat:

- **Windows** zeigt beim ersten Installieren eine SmartScreen-Warnung („Unbekannter Herausgeber“) → *Weitere Informationen* → *Trotzdem ausführen*. Updates laufen danach ohne Warnung.
- **macOS** blockiert die App zunächst → im Finder Rechtsklick → *Öffnen*, oder *Systemeinstellungen* → *Datenschutz & Sicherheit* → *Trotzdem öffnen*.

---

## English summary

Installed copies update themselves from GitHub Releases via the Tauri updater plugin. On start the app checks quietly; an available update shows a badge on Settings and a Version card with release notes, "Update now" (with progress) and "Check for updates". Updates are verified against the public key in `tauri.conf.json`.

The native app (`apps/desktop`) ships as "DevBench Preview" until phase 8, in the same release and signed with the same key, built with cargo-packager (NSIS per user, AppImage). It reads its own `latest-app.json`, offers a new version at the bottom of the sidebar and installs it with progress after checking the signature.

**One-time setup:** the signing key lives in `~/.tauri/devbench.key` (never commit it; losing it means installed copies cannot update). Add its content as the repository secret `TAURI_SIGNING_PRIVATE_KEY` (`gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/devbench.key`).

**Each release:** master is protected, so the version comes in a pull request too. Run `npm run set-version 0.2.0` on a branch (package.json, tauri.conf.json, Cargo.toml, Cargo.lock), open a PR titled `Version 0.2.0` and merge it once CI is green. The release workflow then sees the untagged version, tags the merge commit, collects the commit list as release notes and builds Windows, Linux and macOS into a draft release with `latest.json`. Publish the draft to roll it out. "Run workflow" rebuilds the current version; pushing a `vX.Y.Z` tag by hand still works. Linux auto-update works for the AppImage only.
