# `devbenchd` auf einem Server

*English summary at the end.*

Auf einem Linux-Server arbeiten Lanes weiter, auch wenn dein PC aus ist (Phase 9 im Plan). Dafür läuft dort ein eigenes `devbenchd`, und die App spricht mit ihm wie mit dem auf deinem PC.

## Verbindung: nur SSH

Das `devbenchd` auf dem Server lauscht wie auf jedem Linux-Rechner nur an seinem Socket im Laufzeitordner des Benutzers (`$XDG_RUNTIME_DIR/devbench/devbenchd.sock`). Es öffnet keinen Netzwerk-Port.

Die App erreicht ihn über die SSH-Verbindung, die DevBench zu dem Server ohnehin hat. Sie öffnet darin einen Kanal direkt zu diesem Socket, wie `ssh -L` zu einem Socket-Pfad:
- **Kein offener Port und kein zusätzliches Token:** Wer sich per SSH als dieser Benutzer anmelden darf, darf auch mit dem Dienst sprechen. Wer das nicht darf, kommt nicht heran.
- **Adresse, Benutzer und Schlüssel** kommen aus deinen Einstellungen und `~/.ssh/config`, nie aus dem Repo.
- **Auf dem Server** muss `sshd` Socket-Weiterleitung erlauben (`AllowStreamLocalForwarding`, Standard: ja).

Im Code:
- `devbench_core::Core::daemon_link(machine)` öffnet den Kanal.
- `devbench_client::Connection::over` und `Client::over` sprechen darüber das übliche Protokoll.

Ein Test in der Linux-CI startet einen echten `sshd` und ein echtes `devbenchd` und legt über diesen Weg eine Sitzung an (`crates/devbenchd/tests/remote.rs`).

## Einrichten über DevBench

`Core::install_daemon` bringt `devbenchd` auf einen Server, `Core::daemon_status` sagt, wie es dort steht.
- **Woher das Programm kommt:** aus dem Release derselben Version (`devbenchd-linux-x86_64`, gebaut unter Ubuntu 22.04, also für Server mit glibc 2.35 oder neuer). Das Release signiert es wie die Updates der App. DevBench prüft die Signatur mit dem Schlüssel der App, bevor es die Datei irgendwohin bringt (`daemon_install::download_verified`).
- **Wohin:** per SFTP nach `~/.local/bin/devbenchd`. Erst als neue Datei, dann mit einem Umbenennen an ihren Platz. Ein laufendes `devbenchd` behält sein Programm bis zum Neustart.
- **Start:**
  - Eine systemd-User-Unit `devbenchd.service` startet den Dienst mit dem PATH deiner Login-Shell, damit die Sitzungen deine Programme finden.
  - `loginctl enable-linger` hält den Dienst ohne Anmeldung am Laufen. Braucht das auf deinem Server einen Administrator, sagt DevBench, was du einmal von Hand ausführen musst.
  - Ein Update startet den Dienst neu. Laufende Sitzungen enden dabei und lassen sich danach fortsetzen.
- **Einrichtungsprüfung:** `git`, `gh` und `claude`, jeweils mit Version, für `gh` und `claude` auch die Anmeldung. Fehlt etwas, steht der Befehl dabei, der es behebt, etwa `gh auth login`.

Ein zweiter Test in der Linux-CI richtet `devbenchd` über einen echten `sshd` in einem Test-Home-Ordner ein, ohne den systemd-Teil. Er bricht ab, statt in ein echtes Home zu installieren.

## Noch offen

- Den Host pro Repo und Sitzung wählen. Proofs direkt vom Server aus.
- Die Einrichtung in der App (die GPUI-Session).

---

## English summary

A server's devbenchd listens only on its socket in the user's runtime folder, like on any Linux machine, and opens no network port. The app reaches it through the SSH connection DevBench already has, opening a channel straight to that socket (`Core::daemon_link`). It then speaks the usual protocol over it (`Connection::over`). Whoever may log in over SSH as that user may talk to the daemon; nobody else can reach it.

Setting it up (`Core::install_daemon`):
- the program from the release of the same version, its signature checked with the app's key,
- copied over SFTP to `~/.local/bin/devbenchd`,
- started by a systemd user unit with lingering.

`Core::daemon_status` checks git, gh and claude and their sign-in, naming the command that fixes what is missing.

Still to do: choosing the host per repository and session, proofs from the server, and the app's setup page.
