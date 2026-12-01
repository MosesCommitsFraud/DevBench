# DevBench: Plan für den Neuaufbau

Stand 2026-12-01. DevBench läuft ab jetzt auf einer React/Vite-Oberfläche mit einem Node-Server
(`apps/web`, `apps/server`). Dieser Branch (`redesign`) ersetzt den bisherigen Rust/GPUI-Stand auf
`master` schrittweise.

## Schritte

1. **Rebranding** (erledigt bis auf Reste): Name, Icon (`assets/brand`), App-ID `dev.devbench.app`,
   Paketpräfix `@devbench/`, Umgebungsvariablen `DEVBENCH_*`, Datenordner `~/.devbench`,
   Projektdatei `devbench.json`, Befehl `devbench`.
2. **Verschlanken:** gehostete Cloud-Anmeldung und Relay, Bildschirmaufnahme ("Snap Shot"),
   geplante Aufgaben, fremde Telemetrie und fremdes Branding entfernen. Updates kommen aus den
   GitHub-Releases dieses Repos.
3. **Tauri statt Electron:** `apps/desktop` wird durch eine Tauri-Hülle ersetzt. Die Web-App bleibt;
   der Node-Server läuft als Sidecar. Die Desktop-Bridge (`window.desktopBridge`) wird als
   Tauri-Commands nachgebaut; der eingebaute Browser zuerst vereinfacht.
4. **Eigene Funktionen:**
   - Rechtsklick-Menüs als eigenes In-App-Menü (nicht das native OS-Menü).
   - Issues in der Oberfläche anlegen (RPC `issues.create` gibt es schon).
   - Pull-Requests anlegen (vorhanden in den Git-Aktionen) und besser auffindbar machen.
   - CI-Checks mit Logs direkt in der App ansehen (`PullRequestService.checkLogs` gibt es schon)
     und einem Agenten zur Behebung übergeben.
   - Linux-Server und VMs (siehe unten).
   - Kein Agent erscheint je als Co-Autor (erledigt): Claude-Sitzungen bekommen `attribution` leer und
     `includeCoAuthoredBy: false`, "Agent-Credits beim Mergen entfernen" ist standardmäßig an.

## Linux-Server und VMs

Ziel: den Server per Wake-on-LAN starten; Agents bedienen den Server und die Windows-VM darauf
(Befehle, Dateien, VMs starten/stoppen, Screenshots, Maus und Tastatur).

- **Agents direkt auf dem Server:** den Server als SSH-Umgebung hinzufügen (gibt es schon). Dann
  laufen Threads dort mit Shell, Dateien und `virsh`, ohne neuen Code.

**Phase 1 (fertig):**

- **Einstellung `machines`** (`packages/contracts/src/machine.ts`): id, Name, SSH (Ziel, Port,
  Schlüsseldatei, Jump-Host), Wake-on-LAN (MAC, Broadcast, Port), libvirt-URI, VMs (Domain, Name,
  Gast mit OS, Adresse, SSH-Benutzer/-Port/-Schlüssel) und je Maschine der Agent-Zugriff als drei
  Schalter `see`/`exec`/`power`, alle standardmäßig aus. Oberfläche: **Einstellungen → Maschinen**.
- **`MachineService`** (`apps/server/src/machine/`): Wake-on-LAN über `node:dgram` (wartet danach
  begrenzt, bis SSH antwortet), Status per SSH-Skript (Uptime, Last, Speicher, Platte,
  `virsh list --all`), Befehle per SSH (Ausgabe auf 100 KiB je Strom begrenzt), im Gast über den
  Server als ProxyCommand, VM-Aktionen per `virsh`, Screenshots per `virsh screenshot` (PPM → PNG,
  verkleinert). Jeder Agent-Aufruf wird gegen die Schalter der Maschine geprüft und geloggt.
- **RPCs** `machines.list`/`status`/`wake`/`vmAction`/`testConnection`.
- **MCP-Toolkit** mit Fähigkeit `machines`: `machine_list`, `machine_status`, `machine_wake`,
  `machine_exec`, `vm_list`, `vm_action` (start/shutdown/reboot/destroy; alles außer start fragt den
  Nutzer über `McpClientInput.askApproval`), `vm_screenshot` (Bild-Tool). Die Fähigkeit bekommt eine
  Sitzung, sobald eine Maschine Agents irgendetwas erlaubt.
- **Anzeige:** Knopf **Maschinen** in der Sidebar-Fußleiste mit Status, Aufwecken und VMs
  starten/herunterfahren.

**Phase 2 (offen):** VNC über einen SSH-Tunnel (Passwort als Settings-Secret), eigener
Desktop-Viewer im rechten Panel (Bildstrom plus Maus/Tastatur, "Steuerung übernehmen" wie beim
Browser) und ein Tool `vm_act` (Klick, Ziehen, Scrollen, Tippen, Tasten).

Keine persönlichen Adressen oder Geheimnisse im Repo: alles kommt aus den Einstellungen.
