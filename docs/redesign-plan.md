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
   - Kein Agent erscheint je als Co-Autor: Claude bekommt `includeCoAuthoredBy: false`,
     "Agent-Credits beim Mergen entfernen" ist standardmäßig an.

## Linux-Server und VMs

Ziel: den Server per Wake-on-LAN starten; Agents bedienen den Server und die Windows-VM darauf
(Befehle, Dateien, VMs starten/stoppen, Screenshots, Maus und Tastatur).

- **Agents direkt auf dem Server:** den Server als SSH-Umgebung hinzufügen (gibt es schon). Dann
  laufen Threads dort mit Shell, Dateien und `virsh`, ohne neuen Code.
- **Neue Einstellung `machineHosts`** (`packages/contracts/src/machine.ts`): id, Name,
  SSH-Ziel (Alias, Schlüssel, Port), Wake-on-LAN (MAC, Broadcast, Port), libvirt-URI,
  VMs (Domain, Name, VNC Host/Port/Passwort als Secret) und je Maschine der Agent-Zugriff
  (aus / nachfragen / erlaubt). Oberfläche nach dem Muster von `DeviceSourcesSettings`.
- **`MachineService`** (`apps/server/src/machine/`): SSH über `@devbench/ssh`, Wake-on-LAN über
  `node:dgram`, VMs über `virsh` per SSH, Screenshots zuerst über `virsh screenshot`, danach VNC
  über einen SSH-Tunnel mit Maus- und Tastatureingaben.
- **MCP-Toolkit `machine`:** `machine_list`, `machine_wake`, `machine_exec`, `vm_list`,
  `vm_start`/`vm_stop`, `vm_screenshot` (Bild-Tool wie `device_screenshot`), `vm_act` (Klick,
  Ziehen, Scrollen, Tippen, Tasten). Neue Fähigkeit `machine`; je Maschine gegatet, Rückfrage über
  `McpClientInput.askApproval`, zerstörerische Aktionen nur mit vollem Zugriff.
- **Anzeige:** eigener Desktop-Viewer im rechten Panel (Bildstrom plus Maus/Tastatur, "Steuerung
  übernehmen" wie beim Browser).

Keine persönlichen Adressen oder Geheimnisse im Repo: alles kommt aus den Einstellungen.
