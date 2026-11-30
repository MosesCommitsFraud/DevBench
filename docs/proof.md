# Proof: zeigen, dass eine Änderung funktioniert

*English summary at the end.*

Eine Lane belegt mit Bildern, dass ihre Änderung wirklich funktioniert. Der Agent nimmt sie mit den Werkzeugen seiner Lane auf, `devbenchd` macht die Screenshots, hebt sie auf und sagt dem Issue und dem Pull Request Bescheid.

## Einrichten im Repo

In `.devbench/project.toml`:

```toml
[proof]
target = "local"      # eine Rolle, nie ein Rechnername: local, windows-desktop, linux-desktop, none
required = true       # Ship nur mit bestandenem Proof des neuesten Commits
guide = "docs/proof-guide.md"   # optional: wie der Agent zu den Ansichten kommt, die zählen
post = true           # Ergebnis als Kommentar ins Issue der Lane (Standard)
wait = 10             # Minuten, die eine Lane auf ein belegtes Ziel wartet (Standard)
```

Die Datei nennt nur eine Rolle, nie eine Maschine. Wohin eine Rolle zeigt, legt jeder Rechner selbst fest (siehe unten), damit dieselbe Datei für alle im Team passt.

## Wohin eine Rolle zeigt (auf deinem Rechner)

Eine Rolle zeigt auf eines von drei Zielen:
- **dieser PC:** der ganze Bildschirm, alle Monitore. `local` zeigt ohne Einstellung hierher.
- **eine VM:** ihr Bildschirm über das VNC, das DevBench schon für die VM nutzt (durch SSH).
- **der Desktop einer Maschine:** über deren Desktop-VNC aus den Einstellungen.

Die Zuordnung speichert `devbenchd` lokal, nicht im Repo (`proof.places`, `proof.place.set`, `proof.place.remove`). Zeigt eine Rolle noch nirgendwohin, sagt der Agent das, und du wählst einmal in DevBench.

**Jeder Proof vom selben Stand:** Eine VM kann vor jedem Proof zu ihrem Snapshot `devbench-clean` zurückkehren (`reset` in der Zuordnung). Den Snapshot legst du einmal an, wenn die VM im gewünschten Zustand ist (`proof.snapshot`, mit `virsh snapshot-create-as`). Danach geht bei jedem Proof alles verloren, was sich in der VM seither geändert hat.

## Was der Agent tut

1. `lane_check` läuft durch.
2. `proof_begin`: Die Lane bekommt das Ziel. Beweist dort gerade eine andere Lane, wartet sie bis zu `wait` Minuten. Ist eine Anleitung (`guide`) eingetragen, bekommt der Agent sie mit.
3. `proof_shot <beschriftung>` für jede Ansicht, die die Änderung zeigt. Der Agent bekommt eine verkleinerte Kopie zurück und prüft, ob sie zeigt, was er meint. `proof_add <datei> <beschriftung>` nimmt ein eigenes PNG aus dem Ordner der Lane, etwa von Playwright.
4. `proof_end` mit Urteil (bestanden oder nicht) und einer kurzen Notiz. Ein bestandener Proof braucht mindestens ein Bild.

## Was daraus wird

- **Bilder** liegen in DevBench (`<data>/proofs/<id>/`), in voller Größe. Die App holt sie mit `proof.list` und `proof.image`.
- **Issue der Lane:** ein Kommentar mit Urteil, Rolle, Anzahl der Bilder, Zeit, Branch und Notiz. Die Bilder selbst werden nicht hochgeladen, und der Kommentar nennt keinen Pfad, keinen Rechner und keine Adresse.
- **Pull Request:** Ship schreibt einen Abschnitt „Proof“ mit denselben Angaben, den Beschriftungen und dem Alter.
- **Veraltet:** Hat die Lane neuere Commits als der Proof, gilt er als veraltet. Mit `required = true` verweigert Ship dann, ebenso ohne Proof oder mit einem nicht bestandenen.

## Wer gerade beweist (Lease)

Auf einem Ziel beweist immer nur eine Lane. Die Lease endet
- mit `proof_end`,
- wenn die Sitzung endet,
- nach 20 Minuten ohne neues Bild,
- oder wenn du sie freigibst (`proof.release` in der App).

`proof.leases` zeigt, wer wo beweist.

## Keine Geheimnisse auf den Bildern

Die Bilder werden nicht automatisch geschwärzt. Der Agent soll vor jedem Bild prüfen, dass nichts Geheimes zu sehen ist, und jedes Bild beschriften. Ins Issue und in den PR kommen nur Urteil, Notiz und Beschriftungen, nicht die Bilder.

---

## English summary

A lane proves its change works with pictures:
- **Setup:** `.devbench/project.toml` names a target role in `[proof] target`. Each machine maps a role to this PC, a VM or a machine's desktop (over DevBench's VNC), kept locally (`proof.place.set`). `local` means this PC unless mapped otherwise.
- **Same state each time:** a VM can be reverted to its snapshot `devbench-clean` before each proof (`reset`; take the snapshot with `proof.snapshot`).
- **Agent tools:** `proof_begin`, `proof_shot`, `proof_add` and `proof_end`. devbenchd takes the screenshots and keeps them in full size in DevBench.
- **Issue:** gets a comment with verdict, role, picture count, time, branch and note. There are no pictures, paths or machine names in it.
- **Pull request:** gets the same as a "Proof" section.
- **Stale proofs:** a proof older than the lane's latest commit is stale. With `required = true`, shipping needs a passing, fresh proof.
- **Leases:** one lane at a time per target. A lease ends with `proof_end`, when the session ends, after 20 idle minutes, or when the user frees it.
