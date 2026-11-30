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

## Noch offen

- **Einrichten über DevBench:** die Linux-Binärdatei hochladen, eine systemd-User-Unit mit `loginctl enable-linger` anlegen, Updates.
- **Einrichtungsprüfung:** `git`, `gh` und `claude` auf dem Server, jeweils angemeldet.
- **Host pro Repo und Sitzung wählen**, und Proofs direkt vom Server aus.

---

## English summary

A server's devbenchd listens only on its socket in the user's runtime folder, like on any Linux machine, and opens no network port. The app reaches it through the SSH connection DevBench already has, opening a channel straight to that socket (`Core::daemon_link`). It then speaks the usual protocol over it (`Connection::over`). Whoever may log in over SSH as that user may talk to the daemon; nobody else can reach it.

Still to do: installing and updating the daemon through DevBench (systemd user unit with lingering), the setup check, and choosing the host per repository and session.
