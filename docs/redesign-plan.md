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
   - **Phase A (fertig):** `apps/desktop-tauri` startet den Server, lädt die App, hat eigene
     Titelleiste, Ordnerauswahl, Links, Benachrichtigungen und den Updater
     ([Tauri desktop shell](internals/18_tauri-desktop.md)). `vp run dev:tauri`,
     `vp run build:tauri`.
   - **Phase B (offen):** SSH- und WSL-Umgebungen, Netzwerkzugriff/Tailscale, eingebauter Browser,
     Release-Workflow mit `latest.json`, danach `apps/desktop` (Electron) entfernen.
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
  Schalter `see`/`exec`/`power`, alle standardmäßig aus (Phase 2 ergänzt `control`). Oberfläche:
  **Einstellungen → Maschinen**.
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

**Phase 2 (fertig):**

- **Einstellung je VM `display`:** `libvirt` (QEMU-eigene VNC-Anzeige, ohne Port per
  `virsh domdisplay --type vnc` gefunden) oder `guest` (VNC-Server im Gast, standardmäßig an der
  Gastadresse, Port 5900); Host und Port optional und streng geprüft, das Passwort ist ein
  Settings-Secret (`settingsSecret`, Secret-Store oder Secret-Provider; geht nie an Clients und wird
  verworfen, wenn sich das Ziel ändert). Neuer Agent-Schalter `control` (Maus/Tastatur), aus.
- **RFB-Client** (`apps/server/src/machine/vnc/`): Verbindung per `ssh -W host:port` über den
  Server (stdin/stdout als Socket; anders als `-L` ohne lokalen Port, den andere Prozesse erreichen
  könnten). RFB 3.3/3.7/3.8, Sicherheit None und VNC-Authentifizierung (DES mit bitgespiegeltem
  Schlüssel; OpenSSL 3 hat DES oft nicht mehr, daher ein kleines eigenes DES mit Testvektoren),
  32-Bit-True-Color, Raw, CopyRect und DesktopSize, Zeiger- und Tasten-Events mit X11-Keysyms.
  `VncDisplay` hält eine Verbindung je VM und schließt sie nach 2 Minuten ohne Nutzung.
- **`MachineService`:** `vmCapture` (VNC, bei Fehler `virsh screenshot`), `vmInput` (move, click,
  drag, scroll, type, key, wait; Koordinaten in Pixeln des letzten Screenshots, auf den Bildschirm
  zurückgerechnet), `displayFrame`/`displayInput`/`displayControl` für den Viewer. Wer steuert:
  ein Viewer nach "Steuerung übernehmen" (Lease, die jeder Frame-Abruf verlängert; Agent-Eingaben
  werden dann abgelehnt), sonst zeigt der Viewer, wenn ein Agent gerade handelt.
- **MCP:** `vm_act` (Bild-Tool, braucht `control`; das Bild danach braucht zusätzlich `see`),
  `vm_screenshot` nimmt VNC, wenn eingerichtet.
- **Viewer:** Tab im rechten Panel (`machine`-Fläche) oder Dialog, wo kein Thread offen ist;
  Long-Polling von PNG-Frames über RPC (`machines.displayFrame` wartet bis 1,5 s auf eine
  Änderung), Maus, Rad und Tastatur nach "Steuerung übernehmen", Strg+Alt+Entf als Knopf.
  Geöffnet aus dem Maschinen-Popover der Sidebar und aus den Einstellungen.

**Offen:** Zlib/Tight-Kodierungen (Raw reicht im LAN und über Tailscale, kostet aber Bandbreite),
Zwischenablage, ein Viewer, der sich öffnet, wenn ein Agent zu handeln beginnt, und Anzeigen über
SPICE.

Keine persönlichen Adressen oder Geheimnisse im Repo: alles kommt aus den Einstellungen.
