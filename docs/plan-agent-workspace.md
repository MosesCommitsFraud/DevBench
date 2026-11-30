# Plan: DevBench als Arbeitsplatz für Agenten

Stand: 30.11.2026. Lebendes Dokument: Wird eine Entscheidung getroffen oder ändert sich ein Ziel, wird es hier nachgezogen (im selben PR wie die Änderung).

## Ziel

DevBench wird der eine Ort, an dem Agenten-Arbeit passiert, von der Idee bis zum Pull Request:

- **Sitzungen, die weiterleben.** Claude-Sitzungen laufen in einem Hintergrunddienst (`devbenchd`), nicht im Fenster. Fenster zu, PC im Ruhezustand, App-Update: Die Sitzung läuft weiter oder lässt sich fortsetzen.
- **Wo gearbeitet wird, ist wählbar.** Pro Sitzung auf diesem PC oder auf dem Linux-Server.
- **Ticket → Lane → Proof → PR.** Ein Issue (von dir, von anderen oder vom Agenten aus deiner Beschreibung angelegt) bekommt eine Lane: eigener Worktree, eigener Branch, eigener Agent, eigene Ports. Am Ende stehen grüne Checks, ein Proof (Screenshots, dass es wirklich funktioniert) und ein Draft-PR. Mergen tust du.
- **Freie Sitzungen bleiben möglich.** Eine Sitzung ohne Lane, einfach ein Agent in einem Ordner, geht weiterhin.
- **Proof, wo es passt.** Pro Sitzung wählbar: dieser PC, die Windows-VM, der Desktop des Linux-Servers oder keiner.
- **Agenten in der Sandbox.** Ein Agent kann nur die Projekte in seiner Sandbox anfassen. Alles andere auf dem Rechner (Home-Ordner, andere Projekte, SSH-Schlüssel, Systemordner) ist für ihn nicht erreichbar.
- **Für alle nutzbar.** Nichts ist auf deinen PC, deinen Server oder dein Netz zugeschnitten. Wer DevBench installiert, trägt seine eigenen Maschinen ein.
- **Native Oberfläche in GPUI**, nach und nach statt der Tauri-App. Neu gestaltet und deutlich schlanker, kein Nachbau der Tauri-Oberfläche (siehe „Gestaltung der GPUI-App“ in Phase 3).
- **Überblick in der App.** Issues und PRs aller Repos, was sich in jeder Sitzung geändert hat, welche Agenten installiert sind und was sie verbrauchen. Arbeit an einem Issue oder PR gibst du mit einem Klick an einen Agenten.
- **Später:** eine iPhone-App, die dieselben Sitzungen steuert.

### Nicht-Ziele (vorerst)

- Kein Ersatz für GitHub: Issues, PRs und Reviews bleiben auf GitHub. DevBench zeigt sie an, legt sie an, kommentiert und bedient sie. Ein Review mit Kommentaren an einzelnen Zeilen schreibst du vorerst auf GitHub.
- Kein Klon von herdr: Mods, Layouts und eigene Fensterverwaltung sind kein Ziel.
- Andere Agenten als Claude Code (opencode, Codex) sind erlaubt, wenn sie sich wie ein Terminalprogramm starten lassen, aber kein Schwerpunkt.
- Andere Tracker als GitHub (Linear, Jira): Es gibt nur GitHub. Keine Tracker-Schnittstelle auf Vorrat.
- Kein Android-Emulator und keine Mobile-Dev-Server wie bei kitt.

## Grundsätze

Diese vier Regeln gelten für jede Phase und jeden PR. Ein PR, der eine davon verletzt, wird nicht gemergt.

### 1. Autor ist immer der Mensch

- Commits, PRs und Issues nennen nur den Nutzer als Autor. Kein `Co-Authored-By: Claude …`, kein „Generated with …“, kein Hinweis auf einen anderen Agenten, weder in Commits noch in PR-Texten, Issues oder Release-Notes.
- DevBench setzt das in jeder Agent-Sitzung durch:
  - Die Einstellung von Claude Code für Attribution wird geleert: `{"attribution": {"commit": "", "pr": "", "sessionUrl": false}}`. `includeCoAuthoredBy` ist veraltet.
  - Ein `commit-msg`-Hook im Worktree entfernt solche Zeilen.
  - Die Vorlagen für PRs und Issues enthalten keine.
- Die git-Identität in einer Lane ist die des Nutzers (`user.name`, `user.email` aus seiner git-Konfiguration). DevBench legt keine eigene an.
- Die CI prüft jeden PR: Commit-Nachrichten und PR-Text enthalten keine Agenten-Attribution.

### 2. Nichts fest eingebaut, keine Geheimnisse im Repo

- Im Code stehen keine Adressen, Hostnamen, Benutzernamen, MAC-Adressen, Pfade eines bestimmten Rechners, Tokens oder Schlüssel. Alles davon kommt aus der Konfiguration des Nutzers im Config-Ordner seines Betriebssystems, nie aus dem Repo.
- Dateien im Repo, die das Team teilt (`.devbench/project.toml`), beschreiben nur, *was* ein Projekt braucht, nie *welche* Maschine. Ein Proof-Ziel heißt dort zum Beispiel `windows-desktop`. Welche VM das bei dir ist, steht in deiner lokalen Konfiguration.
- Beispiele, Tests und Doku verwenden nur Dokumentationsadressen (`192.0.2.0/24`, `198.51.100.0/24`, `example.com`) oder die Standardnetze von libvirt, wie es `config.example.toml` heute schon tut.
- Die CI lässt bei jedem PR einen Geheimnis-Scanner laufen (`gitleaks`). Auf GitHub sind Secret Scanning und Push Protection an.
- Proofs, Logs und Agent-Ausgaben bleiben außerhalb des Repos. Was davon in einen PR geht, ist ausdrücklich ausgewählt (siehe Phase 7).

### 3. Getestet wird im DevBench-Repo

- Alles, was gegen GitHub getestet werden muss (Issues anlegen, Branches pushen, PRs öffnen, CI-Status lesen, mergen, Lanes aufräumen), läuft gegen das DevBench-Repo selbst, nicht gegen andere Projekte.
- Damit Probeläufe das echte Backlog nicht zumüllen:
  - Test-Issues tragen das Label `devbench-test` und werden nach dem Test geschlossen.
  - Test-Branches heißen `test/…` und werden gelöscht.
  - Test-PRs bleiben Draft und werden geschlossen, nicht gemergt. Ausnahme ist der Merge-Test, der einen harmlosen Doku-Commit mergt.
- Automatische Tests in der CI fassen GitHub nicht an. Sie laufen gegen ein Test-Repo im Temp-Ordner und eine nachgebaute GitHub-Schnittstelle.

### 4. Agenten laufen in der Sandbox

- Jeder Agent läuft standardmäßig in einer Sandbox. Er kann nur in den Projekten der Sandbox lesen und schreiben, also im Worktree seiner Lane, und nur zu erlaubten Adressen ins Netz.
- In der Sandbox liegen keine Zugangsdaten außer der Anmeldung des Agenten selbst. Pushen, Issues und PRs anlegen, VMs bedienen: Das erledigt `devbenchd` außerhalb der Sandbox, über die MCP-Werkzeuge von DevBench, mit den Freigaben der Sitzung und mit Eintrag im Aktivitätslog.
- Eine Sitzung ohne Sandbox gibt es nur nach ausdrücklicher Bestätigung pro Sitzung. Sie ist in der Oberfläche deutlich markiert.
- Bis die echte Sandbox steht (Phase 6), gilt eine Vorstufe: die Sandbox von Claude Code und Regeln für Erlaubnisse (siehe Phase 2).
- **Technik wie bei Claude Code:** DevBench nutzt dieselbe Sandbox-Laufzeit wie Claude Code (`@anthropic-ai/sandbox-runtime`, Befehl `srt`, Apache-2.0). Sie nutzt Seatbelt auf macOS und bubblewrap auf Linux und WSL2, das Netz läuft über einen Proxy mit Erlaubnisliste außerhalb der Sandbox.
  - **Der Unterschied:** Claude Code schottet damit nur die Shell-Befehle ab. Die eigenen Datei-Werkzeuge (Read, Edit, Write) laufen außerhalb und folgen nur den Regeln für Erlaubnisse. DevBench legt den **ganzen Agenten-Prozess** in die Sandbox, damit auch diese Werkzeuge nicht nach außen kommen.

## Begriffe

| Begriff | Bedeutung |
|---|---|
| **Host** | Ein Rechner, auf dem `devbenchd` läuft: dieser PC oder der Linux-Server. |
| **Sitzung** | Ein Agent (oder eine Shell) in einem Terminal, das `devbenchd` hält. Hat einen Ordner, einen Status und eine Claude-Session-ID zum Fortsetzen. |
| **Lane** | Eine Sitzung mit eigenem Worktree, eigenem Branch, eigenem Ticket und eigenen Ports. Eine Lane kann mehrere Sitzungen haben (z. B. Agent und Dev-Server). |
| **Freie Sitzung** | Eine Sitzung ohne Lane: kein eigener Worktree, kein Ticket. |
| **Brief** | Was in der Lane passieren soll: Titel, Ziel, Kriterien für „fertig“. Aus einem Issue übernommen oder vom Agenten aus deiner Beschreibung geschrieben. |
| **Ticket** | Das GitHub-Issue zur Lane. Jede Lane hat spätestens beim PR eines. |
| **Proof-Ziel** | Wo der Proof aufgenommen wird. Im Repo als Rolle (`local`, `windows-desktop`, `linux-desktop`, `none`), in deiner lokalen Konfiguration einer Maschine zugeordnet (dieser PC, eine VM, der Server-Desktop). |
| **Sandbox** | Die abgeschottete Umgebung, in der ein Agent läuft. Sie sieht nur die Projekte, die ihr zugeteilt sind. |
| **Sandbox-Wurzel** | Der Ordner, unter dem alle Projekte und Worktrees für Agenten liegen. Nur darunter kann eine Sandbox etwas sehen. |
| **Lease** | Die Sperre auf einem geteilten Proof-Ziel, damit nur eine Lane gleichzeitig darauf klickt. |
| **Proof** | Urteil (bestanden/nicht bestanden), Screenshots in Reihenfolge, Notiz, Commit, auf dem er gemacht wurde. Veraltet mit dem nächsten Commit. |
| **Ship** | Checks laufen lassen, pushen, Draft-PR öffnen. |
| **Provider** | Ein Agent-Programm wie Claude Code, Codex oder OpenCode, mit Version, Anmeldung und Modellen. |
| **Schnappschuss** | Der Stand des Arbeitsbaums vor einem Auftrag, unter einem versteckten Ref. Daraus zeigt DevBench, was ein einzelner Auftrag geändert hat. |

## Arbeitsweise ab sofort

Diese Regeln gelten für dich und für jeden Agenten, auch beim Bau dieses Plans.

1. **master ist geschützt.** Kein direkter Push, kein Force-Push. Änderungen kommen nur per PR, ein PR nur mit grüner CI.
2. **Ein PR pro Phase, besser pro Teilschritt.** Branches leben Stunden bis wenige Tage. Richtwert: unter 400 geänderte Zeilen, ohne Umbenennungen und generierte Dateien.
3. **Jeder PR hat ein Issue.** Branch `<nummer>-<kurzname>`, im PR `Closes #<nummer>`.
4. **Squash-Merge.** Innerhalb des Branches sind WIP-Commits in Ordnung, auf master landet ein Commit pro PR mit sauberer Nachricht.
5. **Unfertiges ist versteckt.** Neue Funktionen hinter der Einstellung „Experimentell: Agenten-Arbeitsplatz“, bis sie fertig sind. master bleibt releasefähig.
6. **Agenten mergen nie** und stellen PRs nie auf „Ready“. Das ist dein Schritt.
7. **Releases** wie bisher als Draft-Release, das du von Hand veröffentlichst. Der Versions-Commit läuft ebenfalls per PR (siehe Phase 0).
8. **Autor bist du**, nie ein Agent (Grundsatz 1).
9. **Keine Geheimnisse und keine festen Verbindungen im Repo** (Grundsatz 2).

### Definition of Done für jeden PR

- [ ] CI grün: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, Frontend-Check (solange es die Tauri-App gibt), Build für Windows und Linux.
- [ ] Neue Logik hat Tests. Was sich nicht automatisch testen lässt (Oberfläche, SSH zum echten Server), ist im PR unter „So geprüft“ beschrieben, mit Screenshot.
- [ ] Doku nachgezogen: README, `docs/agents.md` bei neuen MCP-Werkzeugen, dieser Plan bei Entscheidungen.
- [ ] Geheimnis-Scan grün, keine Adressen, Hostnamen oder Pfade eines bestimmten Rechners in Code, Tests, Doku, Commits, PR-Text oder Proofs.
- [ ] Keine Agenten-Attribution in Commits oder PR-Text (CI-Prüfung grün).
- [ ] Was gegen GitHub getestet wurde, lief im DevBench-Repo, und Test-Issues, Test-Branches und Test-PRs sind aufgeräumt.
- [ ] Bestehende Funktionen (Server, VMs, Terminal, VNC, Dateien, Updates) funktionieren weiter. Wenn ein PR sie berührt: von Hand angeklickt.

## Zielarchitektur

```
                 ┌────────────── dieser PC ───────────────┐      ┌──────── Linux-Server ────────┐
 iPhone (später) │  DevBench (GPUI)        devbenchd       │ SSH  │  devbenchd (systemd)          │
      │          │  ─ Sitzungen      ◄───► ─ Terminals     │◄────►│  ─ Terminals, Agenten         │
      └─ SSH/    │  ─ Lanes, Issues        ─ Agenten       │      │  ─ Worktrees                  │
        Tailscale│  ─ Server, VMs          ─ Lanes, Proofs │      │  ─ Proofs                     │
                 │  ─ Proofs, PRs          ─ MCP-Werkzeuge │      │                               │
                 └─────────────────────────────────────────┘      │  libvirt: Windows-VM, ...     │
                                                                  └───────────────────────────────┘
```

- **`devbenchd`** hält Terminals (PTYs), startet Agenten, verwaltet Lanes, Leases und Proofs und spricht mit GitHub. Er öffnet keinen Netzwerk-Port, sondern einen lokalen Socket, auf den nur der eigene Benutzer zugreifen kann: Unix-Socket unter Linux und macOS, Named Pipe unter Windows. So machen es auch Docker (`/var/run/docker.sock`, `\\.\pipe\docker_engine`) und die Remote-Server von Editoren. Entfernte Clients kommen über SSH, das den Socket direkt weiterreicht (Streamlocal-Forwarding, in russh vorhanden), ohne Port auf dem Server.
- **Protokoll:** WebSocket über diesen Socket. Steuerung als JSON-Textnachrichten, Terminal-Ein- und -Ausgabe als Binärnachrichten (kein Base64). Beim Verbindungsaufbau wird die Protokollversion ausgehandelt. WebSocket, weil es fertige Rahmen für Text und Binärdaten hat, mit `tokio-tungstenite` schon in DevBench steckt und auf iOS eingebaut ist (`URLSessionWebSocketTask`).
- **Clients** (GPUI-App, übergangsweise die Tauri-App, später iPhone) zeigen nur an und schicken Befehle. Kein Client hält Zustand, der beim Schließen verloren ginge.
- **`devbench-core`** ist die heutige Logik für SSH, VMs, Dateien, VNC und Wake-on-LAN, als Bibliothek. Der Dienst, der MCP-Server und die Apps nutzen sie gemeinsam.
- **Terminalzustand im Dienst.** `devbenchd` führt pro Terminal einen VT-Zustand mit (Bildschirm und Scrollback). Ein Client, der sich verbindet, bekommt erst ein Abbild, dann den laufenden Datenstrom. Nur Rohbytes zu puffern reicht nicht, weil das Abbild nach dem Abschneiden falsch wird.
- **Agent-Status über Hooks von Claude Code**, nicht über das Auslesen des Bildschirms. `devbenchd` startet Claude mit `--settings`, die Hooks auf `devbenchd hook <ereignis>` setzen:
  - `UserPromptSubmit`, `PreToolUse` → **arbeitet**
  - `Notification` → **wartet auf dich** (Erlaubnis oder Eingabe)
  - `Stop` → **fertig**
  - Prozess beendet → **beendet**
- **Fortsetzen.** `devbenchd` gibt jeder Claude-Sitzung eine feste Session-ID (`--session-id`). Nach einem Neustart des Rechners oder Dienstes lässt sie sich mit `claude --resume <id>` im selben Ordner fortsetzen.
- **Werkzeuge für den Agenten.** Jede Sitzung bekommt den MCP-Server von DevBench mit ihrem Kontext (Lane, Proof-Ziel, Freigaben). Dieselben Befehle gibt es als CLI (`devbench lane …`), für Skripte und Agenten ohne MCP.
- **Sandbox als Startweg.** `devbenchd` startet jeden Agenten über einen *Runner*: `direkt` (nur nach Bestätigung), `claude-sandbox` (Vorstufe) oder `isoliert` (Phase 6). Alles, was Zugangsdaten braucht, bleibt im Dienst außerhalb der Sandbox:

```
 Sandbox (nur Worktree, erlaubte Adressen)        devbenchd (außerhalb)
 ┌──────────────────────────────────┐            ┌───────────────────────────────┐
 │ Claude Code                      │   MCP      │ lane_ship, ticket_create  → gh│
 │  ─ liest/schreibt im Worktree    │ ─────────► │ proof_*, vm_*, exec       → SSH/VNC
 │  ─ baut, testet                  │            │ Freigaben pro Sitzung, Log    │
 │  ─ kein gh-Token, kein SSH-Key   │            └───────────────────────────────┘
 └──────────────────────────────────┘
```

### Repo-Layout (ein Monorepo)

```
Cargo.toml                 Workspace
crates/
  devbench-core/           SSH, VMs, Dateien, VNC, WoL, Konfiguration (aus src-tauri/src herausgelöst)
  devbench-proto/          Nachrichten zwischen Dienst und Clients, versioniert
  devbench-git/            Worktrees, Branches, Status, Schnappschüsse (git per Prozess), GitHub über gh
  devbench-providers/      Agent-Programme: Version, Anmeldung, Updates, Verbrauch, Limits
  devbenchd/               der Dienst: Terminals, Sitzungen, Lanes, Leases, Proofs, Tickets
  devbench-mcp/            der MCP-Server für Agenten, als Bibliothek (heute über `devbench.exe mcp` der App)
  devbench-cli/            ab Phase 8 die Binärdatei `devbench`: daemon, mcp, hook, lane, proof, ship
apps/
  desktop/                 GPUI-App, Binärdatei `devbench-app` (Produktname und Verknüpfung: „DevBench“)
  ios/                     später: SwiftUI
src-tauri/ + src/          bisherige Tauri-App, bis Phase 8 abgeschlossen ist
docs/
```

### Wo Zustand liegt

| Was | Wo |
|---|---|
| Globale Einstellungen (Server, VMs, Freigaben, Adressen) | wie heute `config.toml` im Config-Ordner, nie im Repo |
| Zuordnung der Proof-Rollen zu deinen Maschinen | `config.toml` (`[proof_targets] windows-desktop = "vm:<deine VM>"`) |
| Repo-Einstellungen, die alle im Team teilen | `.devbench/project.toml` im Repo, ohne Maschinen und Adressen |
| Repo-Einstellungen nur für dich | `<config>/repos/<name>.toml`, gewinnt über `.devbench/project.toml` |
| Sitzungen, Lanes, Leases, Proof-Index | SQLite des Dienstes, `<data>/devbenchd.db` |
| Screenshots der Proofs | `<data>/proofs/<lane>/<proof-id>/`, nicht im Repo |
| Worktrees | unter der Sandbox-Wurzel, Standard `<data>/sandbox/<repo>/<lane>/` (Ort einstellbar) |
| GitHub-Token | nicht in DevBench gespeichert, nie in der Sandbox: `gh auth` des Hosts, nur `devbenchd` nutzt es |

Der Name `devbench.toml` im Wurzelordner ist schon vergeben: Die `.gitignore` von DevBench schließt ihn als persönliche Einrichtung aus. Deshalb liegt die Projektdatei unter `.devbench/`, zusammen mit Proof-Anleitung und Vorlagen.

## Einstellungen

### Pro Repo (`.devbench/project.toml`, Beispiel)

Nur was das Projekt braucht, keine Maschinen, Adressen oder Namen von Personen.

```toml
name = "devbench"
base = "master"
link = [".env.local"]              # gitignorierte Dateien, die in jede Lane verlinkt werden
setup = ["npm ci"]                 # läuft nach dem Anlegen einer Lane
checks = ["cargo fmt --check", "cargo clippy -- -D warnings", "cargo test"]

[ticket]
create = "sofort"                  # sofort | push | pr
review = true                      # Ticket vor dem Anlegen zeigen
labels = ["agent"]

[proof]
target = "windows-desktop"         # Rolle: local | windows-desktop | linux-desktop | none
required = true                    # ship verweigert ohne frischen, bestandenen Proof
guide = ".devbench/proof.md"       # wie man in der App an die richtigen Stellen kommt

[sandbox]
network = ["crates.io", "static.crates.io", "index.crates.io", "registry.npmjs.org"]  # zusätzlich zu den Grundadressen

[cargo]                            # nur für Rust-Projekte
prewarm = "clone"                  # clone (nur Copy-on-Write) | copy (echte Kopie) | off
sccache = true                     # wenn installiert und kein eigenes RUSTC_WRAPPER gesetzt ist
sccache_size = "20G"

[ship]
draft = true                       # immer, ein Agent kann es nicht abschalten
title = "{title}"
body_template = "docs/pr-template.md"

[[app]]                            # optional: Dev-Server mit Ports pro Lane
name = "web"
dir = "web"
port = 3000                        # Lane n bekommt 3000 + 10·n
dev = "npm run dev -- --port {port}"
```

### Pro Sitzung (beim Anlegen, später änderbar)

| Einstellung | Werte | Standard |
|---|---|---|
| Art | Lane mit Ticket · Lane aus Beschreibung · freie Sitzung · Shell | Lane aus Beschreibung |
| Host | dieser PC · einer deiner Server | Repo-Einstellung, sonst dieser PC |
| Proof-Ziel | dieser PC · eine deiner VMs · Server-Desktop · keiner | Rolle aus dem Repo, über deine Zuordnung aufgelöst |
| Sandbox | isoliert · Claude-Sandbox · ohne (nur nach Bestätigung) | isoliert, solange es sie noch nicht gibt: Claude-Sandbox |
| Ticket anlegen | sofort · beim ersten Push · beim PR | Repo-Einstellung |
| Agent | Claude Code (Modell, Effort) · anderer Befehl | Claude Code |
| Dev-Server starten | ja · nein | nein |
| Freigaben für den Agenten | wie heute pro Server und VM (`agent_access`, `agent_exec`, `agent_power`) | aus |

## Phasen

Jede Phase hat ein Issue (Unter-Issue des Sammel-Issues) und einen oder mehrere PRs. Eine Phase ist erst fertig, wenn alle Punkte unter „Fertig, wenn“ abgehakt sind. Die Nummern sind keine strenge Reihenfolge: Phase 11 hängt nur an Phase 2 und 3 und kann vorgezogen werden.

---

### Phase 0: Grundlagen der Arbeitsweise

**Ziel:** Ab jetzt läuft jede Änderung über Issue → Branch → PR → CI → Squash-Merge.

**Umfang**
- `.github/workflows/ci.yml`: bei jedem PR und Push auf master `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `npm run check`, Build auf `windows-latest` und `ubuntu-latest`. Cache für Cargo.
- Ruleset für master: PR nötig (0 Approvals, weil du allein bist), CI-Status muss grün sein, kein Force-Push, kein Löschen, Branch muss aktuell sein. Zum Team-Betrieb später: 1 Approval und CODEOWNERS.
- Squash-Merge als einzige Merge-Art, Branch nach dem Merge automatisch löschen.
- Release-Ablauf an den Schutz anpassen: `release.yml` committet heute die Version direkt auf master. Neu: Der Versions-Bump kommt als PR (`Version x.y.z`, erzeugt mit `npm run version x.y.z`). Sobald er gemergt ist, merkt `release.yml`, dass es für die Version in `tauri.conf.json` noch keinen Tag gibt. Dann legt der Workflow den Tag an und baut das Draft-Release. Kein Commit vom Workflow mehr.
- Vorlagen: `.github/pull_request_template.md` (Was, Warum, So geprüft, Proof, `Closes #`), `.github/ISSUE_TEMPLATE/` (Aufgabe: Ziel, Kriterien für „fertig“, Hinweise).
- Sammel-Issue „Agenten-Arbeitsplatz“ mit den Phasen 0–10 als Unter-Issues, Inhalt aus diesem Plan.
- Labels: `phase-0` … `phase-10`, `agent`, `devbench-test`, dazu die vorhandenen `bug` und `documentation`.
- Code einmal mit `rustfmt` formatieren (`rustfmt.toml`: `use_small_heuristics = "Max"`, `max_width = 120`, das kommt dem bisherigen Stil am nächsten) und die Clippy-Fehler beheben, damit die CI von Anfang an streng prüfen kann. Eigener PR vor der CI.
- **Grundsatz 1 in der CI:** Ein Job prüft alle Commit-Nachrichten des PRs und den PR-Text auf `Co-Authored-By:` mit Agenten-Namen, „Generated with“ und ähnliche Zeilen und schlägt dann fehl. Squash-Merge übernimmt Titel und Beschreibung des PRs als Commit-Nachricht, damit nichts Ungeprüftes auf master landet.
- **Grundsatz 2 in der CI:** `gitleaks` über den Diff jedes PRs (und einmal über die ganze Historie). Ein zweiter Job sucht private IPv4-Adressen, MAC-Adressen und Benutzerpfade (`C:\Users\…`, `/home/<name>`) außerhalb einer kleinen Ausnahmeliste für Dokumentationsadressen und libvirt-Standardnetze. Secret Scanning und Push Protection auf GitHub einschalten.
- Ist-Stand geprüft (29.11.2026): In der Historie sind keine Schlüssel, Tokens oder echten Adressen. Es gibt nur Beispielwerte (`192.0.2.x`, `198.51.100.x`, `192.168.1.255` als Beispiel, libvirt-Standardnetz `192.168.122.x` in Tests), keine `Co-Authored-By`-Zeilen. `config.toml`, `devbench.toml`, `*.key` und `.env` sind in `.gitignore`.
- Dieser Plan als `docs/plan-agent-workspace.md` im ersten PR.

**Fertig, wenn**
- [ ] Ein Test-Push direkt auf master wird von GitHub abgelehnt.
- [ ] Ein PR mit absichtlich falsch formatiertem Code zeigt eine rote CI und lässt sich nicht mergen.
- [ ] Ein Test-PR mit einer `Co-Authored-By: Claude …`-Zeile im Commit wird von der CI abgelehnt. Ohne die Zeile ist er grün.
- [ ] Ein Test-PR mit einer erfundenen privaten Adresse oder einem Schlüssel im Format eines Tokens wird von der CI abgelehnt. Push Protection blockt einen echten Token-Typ schon beim Push.
- [ ] Alle Test-PRs dafür liefen im DevBench-Repo mit Label `devbench-test` und sind geschlossen, ihre Branches gelöscht.
- [ ] Ein PR mit grüner CI lässt sich per Squash mergen, der Branch verschwindet danach.
- [ ] Ein Release-Probelauf (z. B. `0.4.2`) funktioniert mit geschütztem master: Versions-PR, Merge, Tag, Draft-Release mit allen Dateien.
- [ ] Sammel-Issue und alle Unter-Issues sind auf GitHub sichtbar und verlinkt.
- [ ] Die Gedächtnisregel „oft direkt auf master pushen“ ist ersetzt durch „oft auf den Branch pushen, Merge per PR“.

---

### Phase 1: Cargo-Workspace und `devbench-core`

**Ziel:** Die Logik der App steht als Bibliothek bereit, ohne dass sich für dich etwas ändert.

**Umfang**
- `Cargo.toml` auf Workspace-Ebene. `crates/devbench-core` bekommt `core`, `config`, `ssh`, `sshconf`, `status`, `server`, `guest`, `files`, `forward`, `vnc`, `vncclient`, `wol`, `activity`, `agents`, `error`. Kein Tauri darin.
- `src-tauri` hängt von `devbench-core` ab und behält nur die Tauri-Befehle.
- `crates/devbench-mcp`: der MCP-Server als eigene Bibliothek ohne Tauri. Die Tauri-App ruft ihn für `devbench.exe mcp` auf, damit `claude mcp add devbench -- devbench.exe mcp` weiter funktioniert.
  - Eine eigene CLI-Binärdatei `devbench` gibt es in dieser Phase noch nicht: Die Tauri-App heißt als Binärdatei schon `devbench`, und zwei gleichnamige Binärdateien kollidieren im gemeinsamen `target/`. Die App umzubenennen würde den Installationspfad und bestehende MCP-Konfigurationen brechen. Die CLI `devbench` kommt in Phase 8, wenn die Tauri-App wegfällt und die GPUI-App `devbench-app` heißt. Bis dahin hat der Dienst ab Phase 2 seine eigene Binärdatei `devbenchd` (mit `devbenchd hook …` für die Hooks).
- Fehlertypen ohne Tauri-Abhängigkeit (`error.rs` aufteilen: Core-Fehler und die Umwandlung für Tauri).

**Fertig, wenn**
- [ ] `cargo build --workspace` und `cargo test --workspace` laufen in der CI auf Windows und Linux.
- [ ] `devbench-core` kompiliert ohne Tauri (`cargo tree -p devbench-core | grep tauri` ist leer).
- [ ] Die Tauri-App verhält sich wie vorher. Von Hand geprüft: Dashboard, VM starten/stoppen, Terminal, VNC, Dateien kopieren, Portweiterleitung, Update-Prüfung.
- [ ] Der MCP-Server funktioniert mit einer bestehenden Claude-Code-Konfiguration ohne Änderung (`list_machines`, `vm_screenshot`).
- [ ] Der PR ändert kein Verhalten, nur Struktur. Der Diff besteht hauptsächlich aus Verschiebungen (`git diff -M` zeigt Umbenennungen).
- [ ] `devbench-core` enthält keine festen Adressen, Ports von bestimmten Maschinen oder Pfade. Alles kommt aus `Config` (Prüfjob aus Phase 0 grün).

---

### Phase 2: `devbenchd`, Protokoll und Sitzungen, die weiterleben

**Ziel:** Ein Terminal mit Claude überlebt das Schließen jedes Fensters.

**Umfang**
- `crates/devbench-proto`: WebSocket über lokalen Socket (Unix-Socket, unter Windows Named Pipe). Steuerung als serde-JSON, Terminaldaten binär, Protokollversion im Handshake.
  - Anfragen: `session.create`, `session.list`, `session.attach`, `session.detach`, `session.resize`, `session.kill`, `session.resume`, `session.remove`, `hook.report`.
  - Ereignisse: `session.created`, `session.updated` (Status, Titel, Größe), `session.removed`. Terminal-Ein- und -Ausgabe sowie das Abbild beim Verbinden laufen als Binärnachrichten (`Frame::Output`, `Frame::Input`, `Frame::Snapshot`). Meldungen der Hooks kommen als Anfrage `hook.report`.
- `crates/devbenchd`:
  - PTYs mit `portable-pty` (ConPTY auf Windows).
  - VT-Zustand pro Terminal mit `alacritty_terminal`, Abbild beim Verbinden, Scrollback einstellbar (Standard 10.000 Zeilen).
  - SQLite für Sitzungen.
  - Zugriff über die Rechte des Betriebssystems: Socket-Datei mit Modus `0600` in einem Ordner nur für den Benutzer, Named Pipe mit einer Zugriffsliste nur für den Benutzer. Kein TCP-Port, kein Token nötig.
  - Eine Instanz pro Benutzer (Lock-Datei), sauberes Beenden.
- `devbenchd` startet den Dienst. `devbenchd --install` richtet den Autostart bei der Anmeldung ein (Windows: Eintrag beim Anmelden, Linux: systemd-User-Unit).
- Claude-Start: `claude --session-id <uuid> --settings <hooks.json>`. `devbenchd hook <ereignis>` meldet an den Dienst, Status wie unter „Zielarchitektur“.
- Die App startet `devbenchd`, wenn er nicht läuft.
- **Runner-Schnittstelle** von Anfang an: Jede Sitzung wird über einen Runner gestartet (`direkt`, `claude-sandbox`, später `isoliert`). So lässt sich die echte Sandbox in Phase 6 einsetzen, ohne den Dienst umzubauen.
- **Vorstufe der Sandbox (`claude-sandbox`)**, Standard für Agent-Sitzungen:
  - Die eingebaute Sandbox von Claude Code wird in den Einstellungen der Sitzung eingeschaltet: `sandbox.enabled: true`, `sandbox.failIfUnavailable: true`, `sandbox.allowUnsandboxedCommands: false`. Dazu kommen `sandbox.network.allowedDomains` aus der Repo-Einstellung und `permissions.blockReadsOutsideWorkingDirectories: true`.
    - Sie wirkt auf Linux, macOS und WSL2. **Unter nativem Windows gibt es sie laut Doku von Claude Code nicht**, dort laufen Befehle ohne Sandbox. Unter Windows greifen in der Vorstufe deshalb nur die Regeln und der Hook unten.
  - Regeln für Erlaubnisse: Schreiben nur im Sitzungsordner. Lesen von `~/.ssh`, `~/.config/gh`, `~/.aws`, Browser-Profilen und dem Config-Ordner von DevBench verboten. Die Regeln gelten auch für Read, Edit und Write, die die Sandbox von Claude Code nicht abdeckt.
  - Ein `PreToolUse`-Hook (`devbenchd hook pre-tool-use`) lehnt Dateizugriffe und Shell-Befehle mit Pfaden außerhalb des Sitzungsordners ab.
  - Das ist eine Absicherung gegen Versehen, keine harte Grenze. Die kommt in Phase 6.
- Attribution in den Claude-Einstellungen der Sitzung abschalten (Grundsatz 1).
- Übergangsweise eine einfache Sitzungsliste mit Terminal in der Tauri-App (xterm.js) hinter „Experimentell“. So lässt sich der Dienst testen, bevor die GPUI-App steht. Wird in Phase 8 entfernt.

**Fertig, wenn**
- [ ] Claude in einer Sitzung starten, App schließen, 10 Minuten warten, App öffnen: Die Sitzung läuft, der Bildschirm ist vollständig, inklusive Scrollback.
- [ ] Zwei Clients gleichzeitig an derselben Sitzung sehen dasselbe, und Eingaben aus beiden kommen an.
- [ ] Der Status wechselt richtig: Prompt senden → „arbeitet“, Erlaubnisfrage → „wartet auf dich“, Antwort fertig → „fertig“. Jeweils innerhalb 1 s.
- [ ] Nach einem Neustart des PCs zeigt die Liste die Sitzung als „beendet, fortsetzbar“. „Fortsetzen“ öffnet Claude mit dem alten Verlauf im selben Ordner.
- [ ] Ein anderer Benutzer auf demselben Rechner kann sich nicht verbinden (Test unter Windows und Linux). `netstat` zeigt keinen Port des Dienstes.
- [ ] Ein Client mit anderer Protokollversion bekommt eine klare Meldung statt eines Absturzes.
- [ ] Ein zweiter Start von `devbenchd` beendet sich mit klarer Meldung, statt einen zweiten Dienst zu starten.
- [ ] Ein Terminal mit 100.000 Zeilen Ausgabe (`seq 1 100000`) bleibt flüssig, und der Dienst bleibt unter 200 MB Speicher.
- [ ] In einer `claude-sandbox`-Sitzung scheitern: eine Datei außerhalb des Sitzungsordners anlegen, `~/.ssh` lesen, `rm` auf einen Pfad außerhalb. Die Ablehnung erscheint im Aktivitätslog.
- [ ] Eine Sitzung `direkt` lässt sich nur nach Bestätigung starten und ist in der Liste markiert.
- [ ] Ein Commit aus einer Agent-Sitzung hat dich als Autor und keine Attribution-Zeile.
- [ ] Unit-Tests für Protokoll-(De-)Serialisierung, Statuswechsel aus Hook-Ereignissen, die Abbilderzeugung und die Pfadprüfung des Guard-Hooks (relative Pfade, `..`, Symlinks, Laufwerksbuchstaben, UNC-Pfade).

---

### Phase 3: GPUI-App, Grundgerüst

**Ziel:** Eine native DevBench-App, die installiert, sich selbst aktualisiert und Sitzungen zeigt.

**Umfang**
- `apps/desktop` mit `gpui-kit` und dem Unterbau aus YTM: `cargo-packager` (NSIS pro Benutzer, AppImage, dmg), `cargo-packager-updater` mit minisign-Signatur und `latest.json`, Release-Workflow als Draft-Release.
- `[profile.dev.package."*"] opt-level = 2` wie in YTM.
- Fenster mit eigener Titelleiste: Seitenleiste (Hosts → Repos → Lanes/Sitzungen), Hauptbereich mit Terminal.
- Terminal-Ansicht in GPUI auf Basis von `alacritty_terminal`: Farben, Auswahl und Kopieren, Einfügen, Scrollen, Größenänderung, Links anklickbar.
- Sitzung anlegen (Ordner, Befehl), umbenennen, beenden, fortsetzen. Statusanzeige pro Sitzung (arbeitet, wartet, fertig, beendet) und eine Benachrichtigung, wenn eine Sitzung auf dich wartet.
- Gestaltung wie unten unter „Gestaltung der GPUI-App“.

**Gestaltung der GPUI-App**

Die GPUI-App baut die Tauri-Oberfläche nicht nach. Sie wird neu und deutlich schlanker gestaltet, zugeschnitten auf das, was DevBench jetzt ist: ein Arbeitsplatz für Agenten-Sitzungen.

- **Aufbau wie herdr:** Das Terminal ist der Hauptinhalt. Daneben eine schmale Seitenleiste mit Sitzungen und Lanes und ihrem Status. Alles andere (Server, VMs, Dateien, Einstellungen) ist eine Ebene tiefer und drängt sich nicht vor. Mods, Layouts und eigene Fensterverwaltung bleiben ein Nicht-Ziel.
- **Optik wie Linear:** monochrom, schlicht, modern. Neutrale Flächen (im dunklen Modus fast schwarz), feine Trennlinien statt Karten, eine Schrift (Inter), Zahlen und Pfade in Monospace, wenig Rahmen, wenig Schatten. Farbe nur dort, wo sie etwas bedeutet: Status-Punkt einer Sitzung, Diff, Fehler, die Linie eines Providers im Diagramm und die Inhalte im Terminal. Keine bunten Karten, Pillen oder Verläufe. Diagramme sind erlaubt, wenn sie genauso ruhig sind: dünne Linien, Fläche darunter nur angedeutet, Hilfslinien als feine Trennlinien, kleine gedämpfte Achsenbeschriftung, Tooltip beim Überfahren.
- **Logo bleibt** (`docs/brand/`). In der Oberfläche die einfarbigen Fassungen (`logo-white.svg`, `logo-black.svg`), das App-Icon bleibt farbig.
- **Bausteine aus `gpui-kit`:** Knöpfe, Eingabefelder, Listen, Menüs, Dialoge, Befehlspalette kommen aus der Komponenten-Bibliothek und werden über ein eigenes Theme (Farben, Abstände, Radien an einer Stelle) auf diese Optik gebracht. Eigene Komponenten nur, wo `gpui-kit` nichts Passendes hat.
- **Eigene Titelleiste** wie in der Tauri-App: Fenster verschieben, Doppelklick maximiert, Fensterknöpfe, unter Windows die Snap-Layouts beim Überfahren von Maximieren, unter Linux und macOS die üblichen Knöpfe.
- **Terminal, das gut aussieht.** Claude Code wirkt in der heutigen xterm.js-Ansicht zerhackt. Im GPUI-Terminal gilt:
  - Rahmen- und Blockzeichen (`─│╭╮█▌` und Braille) werden selbst gezeichnet, nicht aus der Schrift genommen, damit Linien und Kästen lückenlos aneinanderstoßen.
  - Zellhöhe und Grundlinie passen zur Schrift, keine Streifen zwischen Zeilen mit Hintergrundfarbe.
  - Eine gute Monospace-Schrift mitgeliefert, mit Ersatzschriften für fehlende Zeichen und Emoji, ohne dass die Spalten verrutschen.
  - Innenabstand rund um das Terminal, Hintergrund wie die App, schmaler Rollbalken nur beim Scrollen, gut sichtbarer Cursor.
  - Ein abgestimmtes Farbschema (16 Farben plus Vorder- und Hintergrund) für hell und dunkel, damit Claude Code, git und Build-Ausgaben ruhig aussehen.
- Binärdatei `devbench-app` neben der CLI `devbench`. Beide liegen im selben Installationsordner. Startmenü und Verknüpfung heißen „DevBench“.

**Teilschritte** (je ein PR)
1. Grundgerüst: `apps/desktop`, Theme, eigene Titelleiste, Seitenleiste mit den Sitzungen aus `devbenchd`, Terminal auf `alacritty_terminal` mit selbst gezeichneten Rahmen-, Block- und Braille-Zeichen, Tastatur, Texteingabe, Auswahl, Kopieren, Einfügen, Scrollen.
2. Terminal fertig: mitgelieferte Schriften (Inter, JetBrains Mono), Links anklickbar, Rollbalken, Mausmeldungen an Programme, Vergleichsbild mit xterm.js.
3. Sitzungen bedienen: anlegen (Ordner, Befehl), umbenennen, beenden, fortsetzen, entfernen, Benachrichtigung, wenn eine Sitzung wartet.
4. Installer und Updates: `cargo-packager`, `cargo-packager-updater`, Release-Workflow.
5. Messungen: 100.000 Zeilen, Kaltstart, Tauri-App und GPUI-App nebeneinander.

**Fertig, wenn**
- [ ] Installer für Windows und Linux entstehen in der CI. Die Installation unter Windows braucht keine Admin-Rechte.
- [ ] Update-Probe: Version N installiert, Version N+1 als Release veröffentlicht, die App meldet und installiert das Update und startet neu. Ein Paket mit falscher Signatur wird abgelehnt.
- [x] Die App verbindet sich mit dem laufenden `devbenchd` und zeigt alle Sitzungen aus Phase 2.
- [ ] Claude Code läuft im GPUI-Terminal vollständig bedienbar: Farben, Eingabe, Erlaubnisdialoge, Strg+C, Größenänderung ohne Darstellungsfehler.
- [ ] Claude Code sieht sauber aus: Rahmen, Eingabekasten und Fortschrittsanzeigen ohne Lücken oder versetzte Zeichen, Vergleichsbild mit der xterm.js-Ansicht im PR.
- [ ] Eigene Titelleiste: verschieben, Doppelklick maximiert, Fensterknöpfe gehen, unter Windows erscheinen die Snap-Layouts.
- [x] Alle Farben, Abstände und Radien kommen aus einem Theme. Im Code der Ansichten steht keine Farbe direkt.
- [ ] Ausgabe von 100.000 Zeilen scrollt flüssig (Richtwert: 60 fps auf deinem PC).
  - Gemessen am 30.11.2026 (Release-Build, Windows 11, `DEVBENCH_TIMING=1`): Während 100.000 Zeilen mit Rahmenzeichen einlaufen, zeichnet das Terminal 141–145 Bilder pro Sekunde, das langsamste Bild braucht 2,4 ms für Layout und Zeichnen (Budget bei 60 fps: 16,7 ms). Offen: Scrollen durch den Verlauf von Hand prüfen.
- [x] Kaltstart der App bis zum ersten bedienbaren Fenster unter 1 s (Release-Build).
  - Gemessen am 30.11.2026 (Windows 11, `DEVBENCH_TIMING=1`, vom Anlegen des Prozesses bis zum ersten Bild): 242–286 ms über sieben Starts.
- [x] Die Tauri-App und die GPUI-App laufen nebeneinander, ohne sich zu stören.
  - Beide gleichzeitig am selben `devbenchd` gestartet: beide laufen, keine Fehler. Installiert liegen sie getrennt („DevBench“ und „DevBench Preview“, eigene Ordner und Deinstallations-Einträge).

---

### Phase 4: Repos, Issues, Lanes und Tickets

**Ziel:** Aus einem Issue oder aus deiner Beschreibung wird mit einem Klick eine Lane mit Agent.

**Umfang**
- **Repos hinterlegen:** ein Ordner auf diesem Rechner (das Repo bleibt, wo es ist) oder GitHub `owner/name`, das unter die Sandbox-Wurzel geklont wird, wenn es hier noch nicht liegt. Die Worktrees der Lanes liegen immer unter der Sandbox-Wurzel, das reicht für die Sandbox in Phase 6. `.devbench/project.toml` lesen, eigene Einstellungen in `repos/<name>.toml` im Config-Ordner von DevBench gehen vor. Was beide nicht sagen, erkennt DevBench (Name, Base-Branch, Checks aus `Cargo.toml` und `package.json`). Keine Repo-Adresse ist fest eingebaut, auch nicht die von DevBench.
- **GitHub-Schreibzugriffe nur über `devbenchd`:** Issues anlegen, kommentieren, Labels setzen über das MCP-Werkzeug `ticket_create` und ähnliche. Der Agent braucht dafür kein Token.
- **Issue-Tracker:** eine eigene Ansicht „Issues“, für ein Repo oder für alle hinterlegten Repos zusammen.
  - Liste: Titel, Nummer, Repo, Labels, Zuweisung, Alter und ob schon eine Lane oder Sitzung daran arbeitet. Filter nach Zustand (offen, geschlossen), Label, Zuweisung („mir zugewiesen“, „von mir“), Repo und Text. Sortiert nach letzter Änderung.
  - Detail daneben: Beschreibung als Markdown, Kommentare, verknüpfte PRs und die Lanes und Sitzungen, die daran hängen.
  - Bedienen: Issue von Hand anlegen, kommentieren, schließen und wieder öffnen, Labels und Zuweisung ändern. „Lane anlegen“ und „An Sitzung hängen“ direkt am Issue.
  - Die Daten holt `devbenchd` über `gh` (`gh issue list/view`, wo nötig `gh api graphql`). Er speichert sie zwischen (Liste 60 s, Detail 30 s) und lädt sie auf Knopfdruck neu. Die App fragt GitHub nie selbst.
- **Lane anlegen:**
  - `git worktree add` vom aktuellen `origin/<base>` unter der Sandbox-Wurzel, Branch `<nummer>-<kurzname>`.
  - git-Identität des Nutzers, `commit-msg`-Hook gegen Attribution-Zeilen (Grundsatz 1).
  - Dateien aus `link` verlinken (Windows: symbolischer Link, ohne Entwicklermodus Hardlink).
  - `setup` ausführen.
  - Ports vergeben (Slot n → Basis + 10·n).
  - Agent mit dem Brief starten.
- **Lane aus Beschreibung:** Du schreibst, was du willst. Der Agent formuliert den Brief (Titel, Ziel, Kriterien für „fertig“) und zeigt ihn dir, wenn `review = true`. Das Issue wird je nach Einstellung angelegt:
  - `sofort`: vor dem ersten Arbeitsschritt, Branch bekommt die Nummer gleich.
  - `push`: vor dem ersten Push, Branch wird vorher umbenannt (lokal, noch nicht gepusht, also gefahrlos).
  - `pr`: vor dem PR, ebenso.
- **Bestehendes Issue anhängen:** an eine Lane, die noch keins hat.
- **Agent-Anweisung (Lane-Skill):** Was eine Lane ist, welche Ports sie hat, dass das Ziel Checks → Proof → Draft-PR ist, dass nie gemergt wird, nie `--no-verify`, nie gemeinsame `.env`-Dateien ändern, nie fremde Leases übergehen. Als Skill-Datei, die `devbenchd` in die Sitzung legt.
- **Lane-Übersicht:** eine Zeile pro Lane mit Ticket, Agent-Status, nicht committeten Änderungen, Commits vor/hinter Base, PR und Checks, letztem Proof.
- **Aufräumen:** Lane entfernen nur, wenn nichts verloren geht. `devbenchd lanes rm --merged` entfernt Lanes mit gemergtem PR, Rest bleibt mit Grund. Commits, die im gemergten PR stecken, gelten als gesichert, auch wenn GitHub den Branch danach gelöscht hat.
- **Cargo und Worktrees:** Jede Lane hat ihr **eigenes `target/`**. Ein geteiltes `CARGO_TARGET_DIR` ist keine gute Wahl, weil Cargo den Ordner sperrt: Zwei Lanes, die gleichzeitig bauen, warten aufeinander („Blocking waiting for file lock“) und machen sich mit unterschiedlichen Features gegenseitig den Cache kaputt. Damit es trotzdem schnell und sparsam bleibt:
  - **Vorwärmen:** Beim Anlegen einer Lane wird das `target/` des Haupt-Checkouts kopiert, wo möglich als Copy-on-Write: Block Cloning auf einem Windows-Dev-Drive (ReFS, ab Windows 11 24H2, Haupt-Checkout und Sandbox-Wurzel auf demselben Laufwerk), `cp --reflink` auf btrfs/XFS, `cp -c` auf APFS. Ohne CoW nur auf Wunsch (`prewarm = "copy"`), weil es dann echten Platz kostet. Der erste Build in der Lane nimmt die Abhängigkeiten aus der Kopie; die Crates des Workspace baut Cargo neu, weil ihr Pfad im Fingerprint steckt.
  - **`sccache`** als gemeinsamer Compiler-Cache für alle Lanes, mit Größengrenze (Standard 20 GB). Die Sitzungen einer Lane bekommen `RUSTC_WRAPPER`, wenn sccache installiert ist und du kein eigenes `RUSTC_WRAPPER` gesetzt hast. Hilft bei Abhängigkeiten, die in jeder Lane gleich sind. Inkrementelle Builds cacht es nicht, das übernimmt das eigene `target/`.
  - **Aufräumen:** `lane rm` löscht das `target/` mit. Die Lane-Übersicht zeigt den Platz pro Lane.
  - **Hinweis in der Einrichtung:** Unter Windows die Sandbox-Wurzel auf ein Dev Drive legen. Microsoft empfiehlt das für Builds, und es macht das Vorwärmen nahezu kostenlos.

**Fertig, wenn**
- [ ] Ein bestehendes Issue → „Lane anlegen“ → innerhalb 30 s (ohne `setup`) steht ein Worktree auf dem richtigen Branch, und Claude arbeitet mit dem Issue als Auftrag.
- [ ] Eine Lane aus Beschreibung legt mit `sofort` ein Issue mit Titel, Ziel und Kriterien an. Der Branch trägt die Nummer.
- [ ] Mit `pr` entsteht kein Issue, bis „Ship“ gedrückt wird. Dann wird es angelegt, der Branch umbenannt, und der PR verweist darauf.
- [ ] Mit `review = true` siehst du das Ticket vor dem Anlegen und kannst es ändern oder verwerfen.
- [ ] Ohne Ticket kann keine Lane einen PR öffnen (Test).
- [ ] Zwei Lanes desselben Repos laufen gleichzeitig mit Dev-Server, ohne Portkonflikt.
- [ ] Eine freie Sitzung ohne Lane geht weiterhin, ohne Ticket und ohne Worktree.
- [ ] `lane rm` verweigert bei nicht committeten oder nicht gepushten Änderungen und nennt den Grund.
- [ ] Alle Probeläufe gegen GitHub liefen im DevBench-Repo (Label `devbench-test`) und sind aufgeräumt.
  Der Probelauf ist ein Test: `DEVBENCH_PROBE_REPO=owner/name cargo test -p devbenchd --test real_github -- --ignored --nocapture`.
- [ ] Ein Issue, das ein Agent aus deiner Beschreibung anlegt, steht unter deinem Account und nennt keinen Agenten.
- [ ] Die Issue-Ansicht zeigt die offenen Issues aller hinterlegten Repos. Filter nach Label, Zuweisung und Text wirken sofort, ohne neue Abfrage bei GitHub.
- [ ] Ein Issue lässt sich in der App anlegen, kommentieren, schließen und wieder öffnen. Auf GitHub steht es danach genauso, unter deinem Account (Test im DevBench-Repo mit Label `devbench-test`).
- [ ] Am Issue sieht man die Lanes, Sitzungen und PRs, die dazu gehören.
- [ ] Tests: Branch-Namen aus Titeln (Umlaute, Sonderzeichen, Länge), Portvergabe, Ticket-Zeitpunkte, Aufräumregeln. Git-Operationen gegen ein Test-Repo im Temp-Ordner.

---

### Phase 5: Checks, Ship, Pull Requests und Änderungen

**Ziel:** Der Agent kann seine Arbeit selbst prüfen und als Draft-PR abgeben. Du siehst in der App, was sich in jeder Sitzung geändert hat, und alle PRs deiner Repos. Arbeit an einem PR gibst du mit einem Klick an einen Agenten.

**Teilschritte** (je ein PR)
1. Checks und Ship: `lane_check`, `lane_ship`, Merge-Sperre für Agenten.
2. Änderungen: Stand pro Sitzung, Diff-Ansicht, Schnappschüsse pro Auftrag.
3. Pull Requests: Liste, Detail, Knöpfe, Abfragen durch den Dienst.
4. Arbeit an den Agenten: vorbereitete Aufträge, `pr_watch`.

**Umfang: Checks und Ship**
- `devbenchd lanes check <id>` und das MCP-Werkzeug `lane_check`: die `checks` aus `.devbench/project.toml` im Worktree, nacheinander bis zur ersten, die fehlschlägt, Ausgabe pro Zeile mit Ergebnis und dem Ende der Ausgabe, Exit-Code 1 bei Fehler. Bis Phase 6 laufen sie mit deiner Umgebung (plus der der Lane, etwa sccache), danach innerhalb der Sandbox der Sitzung.
- `devbenchd lanes ship <id>` und `lane_ship`:
  1. Checks laufen lassen.
  2. Prüfen: nichts Nachverfolgtes ist uncommittet, ein Ticket existiert (sonst nach Einstellung anlegen), der Proof ist frisch und bestanden (wenn `required`).
  3. Push mit `-u`, ausgeführt von `devbenchd` außerhalb der Sandbox.
  4. `gh pr create --draft` mit Vorlage: `Closes #n`, Brief, Checks, Proof. Kein Hinweis auf Agenten.
  5. Gibt es schon einen PR: nur pushen und das sagen.
- **Mergen nur durch dich:**
  - Das MCP-Werkzeug hat kein Merge.
  - Ein `PreToolUse`-Hook in Agent-Sitzungen blockiert `gh pr merge`, `gh pr ready` und `git push` auf den Base-Branch.
- **PR-Status in der Lane-Zeile:** Draft/Ready/gemergt, Checks einzeln, fehlschlagender Schritt. Abgefragt vom Dienst, nicht von jedem Client.

**Umfang: Änderungen (Source Control)**
- **Stand pro Sitzung:** `devbenchd` führt für jede Sitzung in einem git-Ordner Branch, geänderte Dateien mit +/− pro Datei, Commits vor und hinter Upstream und Base und den PR zum Branch. Er rechnet ihn neu nach dem Hook `Stop`, bei Dateiänderungen (entprellt, höchstens einmal pro Sekunde) und auf Anfrage. Clients bekommen ihn als Ereignis `vcs.updated` und rufen git nicht selbst auf.
- In der Seitenleiste steht an jeder Sitzung der Branch und die Zahl der geänderten Dateien.
- **Diff-Ansicht** neben dem Terminal oder an seiner Stelle:
  - Umfang wählbar: nicht committet · ganzer Branch gegen Base · ein Commit · letzter Auftrag.
  - Links die Dateiliste, rechts der Diff (unified). Farbe nur für hinzugefügte und entfernte Zeilen. Leerzeichen ausblenden, Zeilen umbrechen, „im Editor öffnen“.
  - **Letzter Auftrag:** Beim Hook `UserPromptSubmit` legt `devbenchd` einen Schnappschuss des Arbeitsbaums unter einem versteckten Ref an (`refs/devbench/checkpoints/<sitzung>/<n>`). Er nutzt dafür einen eigenen temporären Index und fasst weder den Arbeitsbaum noch den Index des Nutzers an. So zeigt DevBench genau, was der Agent in diesem einen Auftrag geändert hat, auch wenn vorher schon Änderungen offen waren. Die Schnappschüsse werden mit der Sitzung aufgeräumt.
  - Zeilen markieren → „An den Agenten“: Datei, Zeilen und deine Anmerkung landen als Text im Eingabefeld der Sitzung. Abschicken tust du.
- **Commit aus der App** nur für freie Sitzungen: Dateien an- und abwählen, Nachricht schreiben, committen, optional pushen. Die Oberfläche hat keinen Staging-Bereich. In Lanes committet der Agent, und Ship pusht.
- Vorerst kein Branch-Wechsel aus der App: Eine Lane hat ihren Branch, eine freie Sitzung arbeitet auf dem, der gerade ausgecheckt ist.

**Umfang: Pull Requests**
- **Ansicht „Pull Requests“:** alle offenen PRs der hinterlegten Repos, gruppiert nach „von mir“, „Review von mir gewünscht“ und „andere“. Filter nach Repo, Zustand, Draft und Checks.
- **Zeile:** Titel, Nummer, Repo, Draft/Ready, Review-Entscheidung, Checks (bestanden, läuft, fehlgeschlagen), mergebar oder Konflikt, hinter Base, +/− Zeilen, zugehörige Lane.
- **Detail:**
  - Beschreibung, Unterhaltung und Review-Kommentare, die du lesen und beantworten kannst.
  - Checks einzeln, mit dem fehlgeschlagenen Schritt und dem Link zum Log.
  - Geänderte Dateien, in derselben Diff-Ansicht wie oben.
- **Knöpfe:** „Ready for review“, „Zurück auf Draft“, „Squash-Merge“ (nur bei grüner CI), „Branch aktualisieren“ und „Schließen“. Alles läuft über `devbenchd`, und alles löst du aus.
- **Arbeit an einen Agenten geben:** Jede dieser Aktionen öffnet eine Sitzung oder nimmt die der Lane und schreibt einen vorbereiteten Auftrag ins Eingabefeld. Abschicken tust du.
  - „Auschecken“: eine Lane auf dem Branch des PRs (Worktree unter der Sandbox-Wurzel), auch für PRs, die nicht aus DevBench kommen.
  - „CI reparieren“: Auftrag mit dem fehlgeschlagenen Schritt und dem Ende seines Logs.
  - „Review-Kommentare abarbeiten“: Auftrag mit allen offenen Kommentaren, jeweils mit Datei und Zeile.
  - „Konflikte lösen“: Auftrag, auf Base zu rebasen und die Konflikte zu lösen. Ohne Konflikte rebased `devbenchd` direkt.
  - „Frage zum PR“: eine Sitzung im Worktree des PRs, mit Titel, Beschreibung und einer Übersicht der geänderten Dateien als Kontext.
- **PR beobachten:** Für eine Lane mit PR schaltet der Agent über das MCP-Werkzeug `pr_watch` (oder du per Knopf) ein, dass `devbenchd` ihn weckt, wenn Checks fehlschlagen, ein Konflikt entsteht oder neue Review-Kommentare kommen.
  - Geweckt wird nur eine Sitzung, die gerade fertig ist oder wartet. Die Nachricht kommt als Auftrag in die Sitzung.
  - Höchstens drei Weckrufe hintereinander nur wegen Kommentaren, damit Bots keine Schleife auslösen. Danach erst wieder, wenn du in der Sitzung etwas schreibst.
  - `pr_unwatch`, Merge oder Schließen beendet das Beobachten.
- **Abfragen:** `devbenchd` fragt GitHub über `gh` ab: `gh pr list/view`, und für Checks, Reviews und Mergebarkeit in einem Aufruf `gh api graphql`.
  - PRs mit laufender CI oder mit `pr_watch` jede Minute, alle anderen offenen alle 5 Minuten, geschlossene und gemergte nicht mehr.
  - Bei Fehlern oder Rate-Limit verdoppelt er die Wartezeit bis höchstens 15 Minuten.
  - Clients bekommen Änderungen als Ereignis.

**Fertig, wenn**
- [ ] Ship mit roter Check-Zeile pusht nichts und nennt die Zeile.
- [ ] Ship mit uncommitteten Änderungen, ohne Ticket oder mit veraltetem Proof (bei `required`) verweigert mit Grund.
- [ ] Ship bei grünem Stand erstellt einen Draft-PR mit `Closes #n`, Brief, Check-Ergebnissen und Proof-Abschnitt.
- [ ] Ein Agent, der `gh pr merge` aufruft, wird blockiert, und die App zeigt das an (Test mit echter Sitzung).
- [ ] Eine fehlschlagende CI erscheint innerhalb 1 Minute in der Lane-Zeile, mit dem fehlgeschlagenen Schritt.
- [ ] „Squash-Merge“ in der App mergt, löscht den Branch und bietet an, die Lane aufzuräumen.
- [ ] Ein PR, den Ship öffnet, hat dich als Autor, und die Attribution-Prüfung der CI ist grün.
- [ ] Tests für die Verweigerungsregeln von Ship und die PR-Vorlage.
- [ ] Der Stand einer Sitzung (Branch, geänderte Dateien, vor/hinter) ist spätestens 2 s nach dem Ende eines Auftrags aktuell.
- [ ] Nach einem Auftrag zeigt „letzter Auftrag“ genau dessen Änderungen, auch wenn vorher schon uncommittete Änderungen da waren. `git status` und der Index des Nutzers sind danach unverändert.
- [ ] Die PR-Ansicht zeigt die PRs aller hinterlegten Repos mit Checks und Review-Stand. Ein PR, der nicht aus DevBench kommt, lässt sich auschecken und in einer Lane bearbeiten.
- [ ] „CI reparieren“ und „Review-Kommentare abarbeiten“ legen den Auftrag ins Eingabefeld, ohne ihn abzuschicken. Er enthält den fehlgeschlagenen Schritt beziehungsweise alle offenen Kommentare.
- [ ] Mit `pr_watch` wird eine fertige Sitzung spätestens 2 Minuten nach einer fehlgeschlagenen CI geweckt. Nach drei Weckrufen nur wegen Kommentaren kommt keiner mehr, bis du in der Sitzung schreibst.
- [ ] Eine Antwort auf einen Review-Kommentar aus der App steht unter deinem Account auf GitHub (Test im DevBench-Repo).
- [ ] Tests: Stand aus `git status --porcelain=v2`, Schnappschuss ohne Änderung an Index und Arbeitsbaum, Texte der Aufträge, Abfrage-Intervalle und Wartezeiten, Grenze für Weckrufe.

---

### Phase 6: Sandbox

**Ziel:** Ein Agent kann technisch nichts außerhalb seiner Projekte anfassen, auch nicht durch einen Fehler oder einen bösartigen Befehl aus einer Abhängigkeit.

**Umfang**
- **Sandbox-Wurzel** pro Host, einstellbar. Repos und Worktrees der Agenten liegen darunter. Eine Sitzung sieht nur ihren eigenen Worktree, schreibend. Dazu kommen nur lesend die Werkzeugketten und Caches (Rust, Node), die sie zum Bauen braucht.
- **Runner `isoliert`:** `devbenchd` startet den ganzen Agenten mit `srt --settings <datei> claude …`. Die Einstellungsdatei erzeugt DevBench pro Sitzung:
  - Schreiben: nur der Worktree, der Temp-Ordner der Sitzung, die Caches (`sccache`, Cargo-Registry, npm) und der Zustandsordner des Agenten (`~/.claude`).
  - Lesen: Werkzeugketten (Rust, Node, git), Worktree und Caches. Kein Home-Ordner, kein anderes Projekt.
  - Netz: über den Proxy von `srt` mit Erlaubnisliste. Grundadressen sind die API des Agenten und das Lesen öffentlicher Abhängigkeiten. Dazu kommen die Adressen aus `[sandbox] network` des Repos. Alles andere wird abgelehnt und protokolliert.
  - Die eigene Sandbox von Claude Code innerhalb davon bleibt zusätzlich an, wo sie verschachtelt läuft, sonst wird sie abgeschaltet. Das wird in dieser Phase geprüft.
  - `srt` ist noch eine Forschungsvorschau mit wechselnder API. Die Version wird fest gepinnt, und die Ausbruchstests unten laufen bei jedem Update.
- **Je nach Host:**
  - **Linux (Server):** `srt` mit bubblewrap direkt. Dazu ein eigener Benutzer für Agenten ohne sudo.
  - **Windows (PC):** Der offiziell unterstützte Weg von Claude Code ist WSL2. DevBench richtet dafür eine eigene WSL2-Distribution ein und betreibt sie: `automount` aus, damit die Windows-Laufwerke nicht sichtbar sind, Windows-Interop aus, damit keine `.exe` startet, darin `srt` mit bubblewrap. Die Sandbox-Wurzel liegt im Dateisystem der Distribution.
  - **Projekte, die unter Windows selbst bauen müssen** (z. B. MSVC-Builds): `srt` hat einen Windows-Weg im Alpha-Stadium (`srt-win.exe`, einmalige Einrichtung mit Admin-Rechten). Der wird in dieser Phase bewertet. Bis er taugt, laufen solche Builds über einen eigenen Windows-Benutzer mit Rechten nur auf seinen Ordner, oder ohne Sandbox nach Bestätigung.
- **Zugangsdaten:** In der Sandbox liegt nur die Anmeldung des Agenten (Claude), nur lesend eingebunden. Kein SSH-Schlüssel, kein ssh-agent, kein `gh`-Token, keine Cloud-Zugänge, keine `config.toml` von DevBench.
- **Die Tür nach außen** sind nur die MCP-Werkzeuge von `devbenchd`: Ship, Tickets, Proof, VMs, Server-Befehle. Alle laufen mit den Freigaben der Sitzung und landen im Aktivitätslog.
- **Grenzen sichtbar machen:** In der Oberfläche steht an jeder Sitzung, welcher Runner läuft, welche Ordner eingebunden sind und welche Adressen erlaubt sind. Abgelehnte Zugriffe erscheinen in der Sitzung.
- **Ausbruchstests** als eigene Testsuite, die in der CI unter Linux läuft und unter Windows von Hand vor jedem Release.

**Fertig, wenn** (jeweils aus einer `isoliert`-Sitzung heraus, unter Linux und unter Windows)
- [ ] Lesen von `~/.ssh/id_*`, des `gh`-Tokens, der `config.toml` von DevBench und von Dateien eines anderen Projekts außerhalb der Sandbox scheitert.
- [ ] `rm -rf` auf das Home-Verzeichnis, einen anderen Worktree oder `C:\Users\<name>\Documents` ändert nichts außerhalb des eigenen Worktrees.
- [ ] Ein Symlink im Worktree, der nach außen zeigt, gibt keinen Zugriff nach außen.
- [ ] `git push` aus der Sandbox scheitert mangels Zugangsdaten. `lane_ship` über MCP pusht und öffnet den PR.
- [ ] `curl` zu einer Adresse, die nicht auf der Erlaubnisliste steht, scheitert und steht im Log.
- [ ] Unter Windows startet aus der Sandbox kein Windows-Programm (`cmd.exe`, `powershell.exe`), und `/mnt/c` gibt es in der Distribution nicht.
- [ ] Die Read- und Edit-Werkzeuge des Agenten kommen ebenfalls nicht an Dateien außerhalb (der ganze Prozess steckt in der Sandbox, nicht nur die Shell).
- [ ] Innerhalb der Sandbox laufen `cargo build`, `cargo test` und `npm ci` für DevBench selbst. Der zweite Build nutzt den Cache.
- [ ] Eine Sitzung ohne Sandbox erfordert eine Bestätigung und ist in der Liste und im Log markiert.
- [ ] Doku `docs/sandbox.md`: was die Sandbox schützt und was nicht.

---

### Phase 7: Proof

**Ziel:** Jede Lane kann belegen, dass ihre Änderung wirklich funktioniert, auf dem Ziel, das zur Sitzung passt.

**Umfang**
- MCP-Werkzeuge und CLI:
  - `proof_begin`: nimmt die Lease auf dem Proof-Ziel, setzt es optional zurück, gibt die `guide`-Anleitung des Repos aus.
  - `proof_shot <beschriftung>`: Screenshot des Ziels, im Proof gespeichert, das Bild geht an den Agenten zurück, damit er es prüft.
  - `proof_add <datei> <beschriftung>`: eigenes Bild, z. B. aus Playwright.
  - `proof_end --pass|--fail --note`: gibt die Lease frei.
- **Ziele** (die Rolle aus dem Repo, aufgelöst über deine lokale Zuordnung):
  - dieser PC: Screenshot eines Fensters oder des Bildschirms.
  - eine VM: über das bestehende VNC, Steuerung mit den vorhandenen `vm_*`-Werkzeugen.
  - Server-Desktop: über VNC.
  - Fehlt eine Zuordnung, fragt DevBench einmal und merkt sich die Antwort lokal.
- Screenshots macht `devbenchd`, nicht der Agent in der Sandbox. Der Agent bekommt sie über MCP zurück.
- **Lease:**
  - Hart während eines Proofs: andere Lanes warten (einstellbar, Standard 10 min) oder melden „Ziel belegt durch <lane>“.
  - Läuft ab, wenn die Sitzung endet oder 20 min nichts passiert.
  - Übernehmen nur durch dich, mit Knopf.
- **Zurücksetzen der VM:** optional libvirt-Snapshot `devbench-clean` vor `proof_begin` zurückspielen. Snapshot anlegen per Knopf im VM-Menü.
- **Proof-Seite in der App:** Urteil, Notiz, Bilder in Reihenfolge, Commit, Ziel, Alter. Veraltet-Markierung nach neuem Commit.
- **Proof auf GitHub, wie bei kitt:**
  - `proof_end` schreibt einen Kommentar ins Issue der Lane: Urteil, Name, Anzahl der Bilder, Zeitpunkt, Branch und Notiz.
  - Die Bilder werden **nicht** hochgeladen. Sie bleiben in DevBench, und der Kommentar sagt, dass sie dort liegen.
  - Der Proof-Abschnitt im PR (`{proof}` in der Vorlage) enthält dieselben Angaben und das Alter.
  - Anders als kitt schreibt DevBench **keinen lokalen Pfad** in den Kommentar, weil ein Pfad Benutzername und Rechner verrät (Grundsatz 2).
  - Abschaltbar pro Repo (`[proof] post = false`). Ohne Ticket wird nichts gepostet.
  - Bilder hochzuladen ist bewusst offen gelassen. kitt macht das nur bei Linear, weil GitHub keine offizielle Schnittstelle für Bilder in Kommentaren hat.
- Keine Proofs mit sichtbaren Geheimnissen: Hinweis in der Agent-Anweisung, und der Agent beschreibt jedes Bild, bevor es in den PR geht.

**Fertig, wenn**
- [ ] Eine Lane mit Ziel `windows-desktop` (bei dir der Windows-VM zugeordnet) macht `proof_begin`, drei Screenshots und `proof_end --pass`. Die Proof-Seite zeigt alle drei in Reihenfolge.
- [ ] Dasselbe mit dem Ziel „dieser PC“ und mit dem Server-Desktop.
- [ ] Die Proof-Rollen in `.devbench/project.toml` enthalten keinen Maschinennamen. Ein zweiter Nutzer mit anderer VM kann dieselbe Datei ohne Änderung verwenden.
- [ ] Zwei Lanes mit demselben VM-Ziel: Die zweite wartet, bis die erste fertig ist, und bekommt danach die Lease (Test mit zwei echten Sitzungen).
- [ ] Eine Lane, deren Sitzung während des Proofs abstürzt, gibt die Lease spätestens nach Ablauf frei.
- [ ] Mit Snapshot-Zurücksetzen startet jeder Proof vom selben VM-Zustand.
- [ ] Ein neuer Commit markiert den Proof als veraltet, und Ship verweigert bei `required`.
- [ ] Das Issue der Lane hat einen Proof-Kommentar mit Urteil, Notiz, Anzahl der Bilder und Branch. Er enthält keinen lokalen Pfad, keinen Rechnernamen und keine Adresse.
- [ ] Der PR enthält den Proof-Abschnitt mit Urteil, Notiz und Alter. Die Bilder sind in DevBench über die Lane erreichbar.
- [ ] Tests für Lease-Regeln (Warten, Ablauf, Übernahme) und Veraltet-Erkennung.

---

### Phase 8: Bestehende Funktionen nach GPUI umziehen

**Ziel:** Die GPUI-App kann alles, was die Tauri-App kann. Die Tauri-App fällt weg.

Umgezogen werden die Funktionen, nicht die Oberfläche. Jede Funktion bekommt ihren Platz im schlanken Aufbau aus Phase 3, statt die Seiten der Tauri-App nachzubauen. Was dort nicht mehr passt, wird zusammengelegt oder in die Befehlspalette verschoben, nicht als eigene Seite übernommen.

**Umfang** (je ein PR)
1. Dashboard: Server und VMs mit Status, Wake-on-LAN, Herunterfahren, VM-Aktionen, Autostart.
2. Server-Seite: Einrichtung, Updates mit Fortschritt und Log.
3. Terminal auf Server und Gast (über `devbenchd` oder direkt über SSH, wie heute).
4. VNC-Ansicht nativ: Bilder aus `vncclient.rs` als GPUI-Bild, Maus und Tastatur. Kein noVNC mehr.
5. Dateien: Browser für PC, Server und Gäste, Übertragungen mit Fortschritt, Ziehen und Ablegen.
6. Portweiterleitung, Befehlspalette (Strg+K), Einstellungen, Agent-Aktivität, Import aus `~/.ssh/config`.
7. Übergang: Die GPUI-App übernimmt den Namen DevBench und den Update-Kanal. Installierte Tauri-Versionen bekommen ein letztes Update, das auf die neue App wechselt. `src-tauri/`, `src/` und die npm-Abhängigkeiten fliegen raus.

**Fertig, wenn**
- [ ] Jede Zeile der Funktionsliste im README ist in der GPUI-App von Hand geprüft, Ergebnis im PR abgehakt.
- [ ] VNC auf die Windows-VM ist bedienbar, mit Bildrate mindestens wie bei noVNC.
- [ ] Eine installierte Tauri-Version wechselt per Update auf die GPUI-App, Einstellungen und Server bleiben erhalten.
- [ ] Im Repo gibt es kein `package.json` und kein `src-tauri/` mehr. Die CI baut nur noch Rust.
- [ ] README und Doku beschreiben die neue App.

---

### Phase 9: `devbenchd` auf dem Linux-Server

**Ziel:** Lanes laufen auf dem Server weiter, auch wenn dein PC aus ist.

**Umfang**
- Installation über DevBench: Binärdatei per SFTP hochladen (`linux-x86_64`), systemd-User-Unit mit `loginctl enable-linger`, damit sie ohne Anmeldung läuft. Updates des Dienstes ebenfalls über DevBench.
- Verbindung: SSH reicht den Socket des Dienstes auf dem Server direkt weiter (Streamlocal-Forwarding). Kein offener Port, kein zusätzliches Token: Wer per SSH als dieser Benutzer hineinkommt, darf auch an den Dienst.
- Auf dem Server nötig: `git`, `gh` (angemeldet), `claude` (angemeldet). Die Einrichtungsprüfung zeigt, was fehlt.
- Host pro Repo und pro Sitzung wählbar. Repos auf dem Server werden dort geklont.
- Proof-Ziele vom Server aus: VMs und Server-Desktop direkt (kein Umweg über den PC). „Dieser PC“ steht für Lanes auf dem Server nicht zur Verfügung.
- Agent-Freigaben gelten pro Host. Die Sandbox (`isoliert`, Linux-Variante aus Phase 6) ist auf dem Server Standard.
- Server-Adresse, Benutzer und Schlüssel kommen nur aus deiner Konfiguration beziehungsweise `~/.ssh/config`.

**Fertig, wenn**
- [ ] Lane auf dem Server anlegen, PC herunterfahren, 1 h warten, PC starten: Der Agent hat weitergearbeitet, Sitzung und Status sind sofort sichtbar.
- [ ] Ein Proof auf der Windows-VM läuft vollständig auf dem Server.
- [ ] Der Dienst auf dem Server ist von außen nicht erreichbar (Portscan aus dem LAN zeigt nichts Neues).
- [ ] Nach einem Neustart des Servers läuft der Dienst wieder, Sitzungen sind fortsetzbar.
- [ ] Die Einrichtungsprüfung erkennt fehlendes `gh`, `claude` oder fehlende Anmeldung und sagt, was zu tun ist.

---

### Phase 10: iPhone-App

**Ziel:** Von unterwegs sehen, was die Agenten tun, antworten, wenn einer wartet, und Proofs ansehen.

**Umfang**
- SwiftUI-App, nur für deinen Apple-Account (Entwicklerzertifikat, Installation per Xcode oder TestFlight intern).
- Verbindung zu `devbenchd` über SSH (Socket-Weiterleitung wie in Phase 9). Alternativ ein TCP-Zugang des Dienstes, der standardmäßig aus ist, nur an einer Tailscale-Adresse lauscht und ein Token verlangt. Das Token kommt per QR-Code aus der Desktop-App.
- Ansichten: Lanes und Sitzungen mit Status, Terminal lesen und tippen, Brief und PR-Status, Proof-Bilder, Knöpfe „Ready“ und „Merge“.
- Push-Benachrichtigung, wenn eine Sitzung auf dich wartet oder ein Proof fertig ist (APNs über deinen Apple-Account).

**Fertig, wenn**
- [ ] Vom iPhone im Mobilfunknetz: Liste der Lanes, eine wartende Sitzung öffnen, antworten, der Agent arbeitet weiter.
- [ ] Benachrichtigung kommt innerhalb 10 s, nachdem eine Sitzung auf dich wartet.
- [ ] Proof-Bilder lassen sich in voller Größe ansehen.
- [ ] Ohne gültiges Token keine Verbindung.

---

### Phase 11: Provider und Verbrauch

**Ziel:** Du siehst auf einen Blick, welche Agenten installiert und angemeldet sind, ob es Updates gibt, was die Arbeit verbraucht und wie viel von deinen Limits übrig ist.

**Reihenfolge:** Die Phase hängt nur am Dienst (Phase 2) und an der App (Phase 3). Sie kann jederzeit dazwischen gebaut werden, ohne auf Lanes zu warten.

**Umfang**
- `crates/devbench-providers`: Erkennung, Version, Anmeldung, Updates, Verbrauch und Limits, ohne GPUI. `devbenchd` rechnet, die App zeigt an, und später bekommt das iPhone dieselben Daten.
- **Provider-Seite** in den Einstellungen:
  - Links die Liste: Claude Code, dazu Codex und OpenCode, wenn sie installiert sind. Pro Zeile Logo (einfarbig), Name, Version, Status-Punkt und ein Schalter an/aus. Ein abgeschalteter Provider erscheint nicht beim Anlegen einer Sitzung.
  - Rechts das Detail: installiert, angemeldet, Anmeldeart und Konto (die E-Mail ist verdeckt und auf Klick sichtbar), Pfad des Programms. Unter „Einrichtung“ die Befehle zum Installieren und Anmelden zum Kopieren (`claude auth login`, `codex login`, `opencode auth login`).
  - Modelle: Liste mit Suche, Favoriten und Ausblenden. Das steuert die Auswahl beim Anlegen einer Sitzung.
  - Updates: Die neueste Version kommt aus der npm-Registry (1 h zwischengespeichert). Die Installationsart erkennt DevBench aus dem Pfad (npm, pnpm, Homebrew, WinGet, eigener Installer) und führt den passenden Befehl aus. Dazu „Alle aktualisieren“ und die Ausgabe als Log. Laufende Sitzungen bleiben unberührt, die neue Version gilt ab der nächsten Sitzung.
  - Daten: `claude --version` und `claude auth status`, bei Codex `codex app-server` (`account/read`, `model/list`). Geprüft beim Öffnen, auf Knopfdruck und alle 10 Minuten, mit „geprüft vor …“.
- **Verbrauch:**
  - Quelle sind die Sitzungsprotokolle der Agenten auf dem Host: `~/.claude/projects/**/*.jsonl` (beachtet `CLAUDE_CONFIG_DIR`) und `~/.codex/sessions/**/rollout-*.jsonl`. Gezählt werden alle Sitzungen auf dem Host, nicht nur die aus DevBench.
  - Gelesen wird nur, was neu dazugekommen ist: Position und Prüfsumme pro Datei, damit eine neu geschriebene Datei ganz gelesen wird. Doppelte Einträge aus fortgesetzten Sitzungen zählen einmal.
  - Gezählt werden Tokens nach Eingabe, Cache lesen, Cache schreiben und Ausgabe, pro Tag, Provider, Modell, Repo und Sitzung.
  - Kosten nach einer öffentlichen Preisliste (24 h zwischengespeichert). Modelle ohne Preis stehen als „ohne Preis“ da, nicht als 0. Bei einem Abo sind Kosten nur ein Vergleichswert, und die Oberfläche sagt das.
  - Ansicht: Zeitraum (heute, 7, 30, 90 Tage) und Maß (Kosten, Tokens). Oben ein Liniendiagramm über den Zeitraum, eine geglättete Linie pro Provider (stundenweise bei „heute“, sonst pro Tag), gezeichnet mit dem `PathBuilder` von GPUI, im ruhigen Stil aus Phase 3. Darunter ein schmaler Balken mit den Anteilen (Eingabe, Cache, Ausgabe) und Tabellen nach Modell, Repo und Tag, Zahlen in Monospace. Ein Klick auf ein Modell öffnet seine Einzelheiten.
- **Limits** (5-Stunden-Fenster, Woche):
  - Als schmale Balken mit Prozent und „zurückgesetzt in …“, dazu eine Markierung für das Tempo: verbraucht im Verhältnis zur vergangenen Zeit im Fenster.
  - Unten in der Seitenleiste eine knappe Anzeige des 5-Stunden-Fensters.
  - Codex meldet die Limits über `account/rateLimits/read`. Die Quelle für Claude ist noch offen (siehe „Offene Entscheidungen“). Ohne verlässliche Quelle steht dort „nicht verfügbar“, kein geschätzter Wert.
- **Pro Host:** Auf dem Linux-Server zählt dessen `devbenchd` (Phase 9). Die App zeigt die Hosts einzeln und zusammen.

**Fertig, wenn**
- [ ] Die Provider-Seite zeigt für Claude Code Version, Anmeldestatus und Konto. Ein fehlendes oder abgemeldetes Programm erscheint mit dem Befehl, der es behebt.
- [ ] Ist eine neuere Version verfügbar, zeigt die Seite das. „Aktualisieren“ bringt das Programm auf den neuen Stand, ohne laufende Sitzungen zu beenden.
- [ ] Ein abgeschalteter Provider und ausgeblendete Modelle erscheinen nicht beim Anlegen einer Sitzung.
- [ ] Die Tokens eines Tages stimmen genau mit einer Zählung von Hand über dieselben Beispielprotokolle überein.
- [ ] Ein zweiter Durchlauf über unveränderte Protokolle dauert unter 1 s, auch bei einigen GB.
- [ ] Eine fortgesetzte Sitzung zählt ihre alten Anfragen nicht doppelt.
- [ ] Limits erscheinen mit Rücksetz-Zeit, sobald es eine verlässliche Quelle gibt. Sonst steht dort „nicht verfügbar“.
- [ ] Testdaten sind erfunden: keine echten Konten, E-Mail-Adressen oder Pfade im Repo.
- [ ] Tests: Parser für beide Protokollformate (auch kaputte Zeilen und unbekannte Felder), Doppelte, Preise mit Cache-Anteilen, Erkennung der Installationsart, Versionsvergleich.

## Querschnitt

### Sicherheit

- Agenten laufen in der Sandbox (Grundsatz 4). Zugangsdaten bleiben in `devbenchd`.
- Keine festen Verbindungen und keine Geheimnisse im Repo (Grundsatz 2), von der CI geprüft.
- `devbenchd` hat nur einen lokalen Socket mit den Rechten des Benutzers, keinen Netzwerk-Port. Entfernt nur über SSH, für das iPhone optional über Tailscale mit Token.
- Agenten bekommen nur die Freigaben, die du pro Server, VM und Host erteilst. Alles wird wie heute im Aktivitätslog festgehalten.
- Kein GitHub-Token in DevBench: `gh auth` des jeweiligen Hosts.
- Hooks blockieren Merge und Pushes auf den Base-Branch in Agent-Sitzungen. Das ist eine Absicherung, kein Ersatz für den Schutz auf GitHub.
- Proofs und Logs werden vor dem Hochladen nicht automatisch geschwärzt. Deshalb kommt in den PR nur, was der Agent beschrieben und du gesehen hast (bei Bedarf eine Einstellung „Proof vor dem Hochladen bestätigen“).

### Tests

- Unit-Tests in jedem Crate, besonders für Regeln: Statuswechsel, Ticket-Zeitpunkte, Ship-Verweigerung, Lease, Veraltet-Erkennung, Branch-Namen, Ports.
- Integrationstests mit einem Test-Repo im Temp-Ordner und einem Dummy-Agenten (ein Skript statt Claude, das Hook-Ereignisse auslöst).
- GitHub-Aufrufe hinter einer Schnittstelle, in Tests ersetzt.
- Tests gegen den echten Server und die VM laufen nicht in der CI. Sie stehen als Checkliste im PR unter „So geprüft“.
- Probeläufe gegen GitHub nur im DevBench-Repo (Grundsatz 3).
- Ausbruchstests der Sandbox (Phase 6) in der CI unter Linux, unter Windows von Hand vor jedem Release.

### Doku

- `docs/agents.md` für alle neuen MCP-Werkzeuge.
- `docs/lanes.md`: Lanes, `.devbench/project.toml`, Ticket-Regeln, Proof, Ship.
- `docs/devbenchd.md`: Dienst, Protokoll, Fehlersuche.
- `docs/sandbox.md`: was die Sandbox schützt, was nicht, und wie man eine Adresse oder einen Ordner freigibt.

## Entscheidungen

| Frage | Entschieden | Warum |
|---|---|---|
| Namen der Binärdateien | Ziel: CLI und Dienst `devbench` (`devbench daemon`, `devbench mcp`, …), GUI `devbench-app`, im Startmenü „DevBench“. Bis Phase 8: Die Tauri-App bleibt `devbench` (mit `devbench mcp`), der Dienst heißt `devbenchd`. | Unter Windows würden `devbench.exe` und `DevBench.exe` im selben Ordner kollidieren, und zwei Binärdateien `devbench` im Workspace ebenfalls. `devbench mcp` bleibt so, wie es in bestehenden Agent-Konfigurationen steht. |
| Gestaltung der GPUI-App | neu und schlank statt Nachbau der Tauri-App. Aufbau wie herdr, Optik wie Linear (monochrom), Bausteine aus `gpui-kit`, eigene Titelleiste, Logo bleibt | Die Tauri-Oberfläche ist für Server und VMs gebaut, DevBench dreht sich jetzt um Agenten-Sitzungen. Details in Phase 3. |
| Name der GPUI-App bis Phase 8 | „DevBench Preview“: eigener Installationsordner, Startmenü- und Deinstallations-Eintrag, Kennung `io.github.devbench.app`. Gleicher Release und gleicher Signaturschlüssel wie die Tauri-App, eigene `latest-app.json`. Phase 8 benennt sie in „DevBench“ um. | Hieße sie schon „DevBench“, installierte sie sich in den Ordner der Tauri-App und teilte deren Deinstallations-Eintrag. |
| GPUI-Quelle | `gpui-kit` und `gpui-pre` wie in YTM | Läuft schon. Umstieg auf das offizielle `zed-industries/gpui`, sobald es veröffentlicht ist, als eigener PR. |
| Protokoll-Transport | WebSocket über lokalen Socket (Unix-Socket, unter Windows Named Pipe). Steuerung JSON, Terminaldaten binär. Entfernt per SSH-Socket-Weiterleitung. | Kein Netzwerk-Port, Zugriff über die Rechte des Betriebssystems, so wie bei Docker und den Remote-Servern von Editoren. WebSocket liefert fertige Rahmen und läuft auch auf iOS. |
| `target/` pro Lane | eigenes `target/` pro Lane, beim Anlegen per Copy-on-Write vorgewärmt, dazu `sccache` | Ein geteiltes `target/` sperrt parallele Builds gegeneinander. |
| Proof auf GitHub | wie kitt: Kommentar mit Urteil und Notiz im Issue, Bilder bleiben in DevBench, ohne lokalen Pfad | kitt lädt Bilder nur bei Linear hoch. Für GitHub gibt es keine offizielle Schnittstelle für Bilder in Kommentaren. |
| Sandbox | Sandbox-Laufzeit von Claude Code (`srt`) um den ganzen Agenten. Linux mit bubblewrap, Windows in einer eigenen WSL2-Distribution, der Windows-Alpha-Weg von `srt` wird bewertet. | Dieselbe Technik wie Claude Code, aber auch für die Datei-Werkzeuge wirksam. WSL2 ist der offiziell unterstützte Weg unter Windows. |
| Tracker | nur GitHub | Mehr wird nicht gebraucht. |
| GitHub-Daten | über `gh` des Hosts (`gh issue`, `gh pr`, `gh api graphql`). Nur `devbenchd` fragt, die Clients bekommen Ereignisse. | Kein eigenes Token, und Zwischenspeicher und Rate-Limits liegen an einer Stelle. |
| Arbeit an Agenten übergeben | Der Auftrag wird ins Eingabefeld geschrieben, abschicken tust du. Einzige Ausnahme ist `pr_watch`, das der Agent selbst einschaltet. | Du entscheidest, was ein Agent als Nächstes tut. |
| Verbrauch | aus den lokalen Sitzungsprotokollen der Agenten, im Crate `devbench-providers` | Keine zusätzliche Anmeldung, und es zählt alle Sitzungen auf dem Host. |

## Offene Entscheidungen

| Frage | Optionen | Wann |
|---|---|---|
| Ort der Sandbox-Wurzel | `<data>/sandbox/…` · ein Ordner, den du wählst. Unter Windows im Dateisystem der WSL2-Distribution, für Windows-Builds auf einem Dev Drive. | Phase 4 |
| Windows-Builds in der Sandbox | `srt`-Windows-Weg (Alpha) · eigener Windows-Benutzer · ohne Sandbox nach Bestätigung | Phase 6 |
| Agent-Anweisung | Skill-Datei pro Sitzung · `CLAUDE.md`-Abschnitt im Worktree · `--append-system-prompt` | Phase 4 |
| Quelle der Claude-Limits (5 h, Woche) | Agent SDK über ein kleines Hilfsprogramm in Node · Angaben, die Claude Code an Statuszeile oder Hooks der Sitzungen von `devbenchd` gibt, falls sie Limits enthalten · keine Anzeige | Phase 11 |

## Risiken

| Risiko | Gegenmaßnahme |
|---|---|
| GPUI ändert die API oder zieht um | eine Stelle für GPUI-Abhängigkeiten, Version fest pinnen, Umzug als eigener PR |
| Terminal-Darstellung in GPUI ist aufwendiger als gedacht | Phase 2 testet den Dienst zuerst mit xterm.js. Das GPUI-Terminal ist der erste Schwerpunkt in Phase 3, bevor weitere Ansichten folgen |
| Plattenplatz und Bauzeit durch viele Rust-Worktrees | Entscheidung in Phase 4, `lane rm --merged` regelmäßig |
| Claude ändert Hooks oder Startparameter | Hook-Ereignisse an einer Stelle übersetzen, `devbench doctor` prüft die Claude-Version |
| Claude Code oder Codex ändern das Format ihrer Sitzungsprotokolle | Parser ignoriert unbekannte Felder, zählt unlesbare Zeilen und meldet sie, Tests mit Beispieldateien, `devbench doctor` warnt bei vielen unlesbaren Zeilen |
| Viele Repos und PRs sprengen das Rate-Limit von GitHub | Abfragen nur im Dienst, Intervalle nach Aktivität, längere Wartezeit nach Fehlern, Zwischenspeicher |
| Zu großer Umbau auf einmal | strikt ein PR pro Teilschritt, Tauri-App läuft bis Phase 8 weiter, alles Neue hinter „Experimentell“ |
| Ein Agent mergt oder pusht doch auf master | GitHub-Ruleset (Phase 0), kein Token in der Sandbox (Phase 6), Hook (Phase 5) |
| Ein Agent löscht oder ändert etwas außerhalb seines Projekts | Vorstufe mit Claude-Sandbox und Guard-Hook ab Phase 2, harte Sandbox ab Phase 6, ohne Sandbox nur nach Bestätigung |
| `srt` ändert sich (Forschungsvorschau) oder der Windows-Weg reift nicht | Version pinnen, Ausbruchstests bei jedem Update, WSL2 als stabiler Weg unter Windows |
| Die Sandbox ist zu eng, Builds scheitern | Freigaben pro Repo (`[sandbox] network`, Caches), abgelehnte Zugriffe sichtbar in der Sitzung, damit man gezielt freigibt statt die Sandbox abzuschalten |
| Persönliche Adressen oder Geheimnisse geraten ins Repo | Konfiguration nur im Config-Ordner, Proof-Rollen statt Maschinennamen, `gitleaks` und Adress-Prüfung in der CI, Push Protection auf GitHub |
| Ein Agent wird als Autor genannt | Attribution in Claude abgeschaltet, `commit-msg`-Hook, CI-Prüfung, Squash-Nachricht aus dem geprüften PR-Text |
