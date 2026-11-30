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

Bisher gibt es das Ziel `local`: den Bildschirm dieses PCs, alle Monitore. VMs und der Desktop des Servers folgen. Ihre Rollen löst jeder Rechner selbst auf, damit die Datei keine Maschine nennt.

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
- **Setup:** `.devbench/project.toml` names a target role in `[proof] target`. So far there is `local`, this PC's screen; VMs and the server desktop follow.
- **Agent tools:** `proof_begin`, `proof_shot`, `proof_add` and `proof_end`. devbenchd takes the screenshots and keeps them in full size in DevBench.
- **Issue:** gets a comment with verdict, role, picture count, time, branch and note. There are no pictures, paths or machine names in it.
- **Pull request:** gets the same as a "Proof" section.
- **Stale proofs:** a proof older than the lane's latest commit is stale. With `required = true`, shipping needs a passing, fresh proof.
- **Leases:** one lane at a time per target. A lease ends with `proof_end`, when the session ends, after 20 idle minutes, or when the user frees it.
