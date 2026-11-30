# Verbrauch: Tokens und Kosten der Agenten

*English summary at the end.*

`devbenchd` zählt, wie viele Tokens Claude Code und Codex auf seinem Rechner verbraucht haben, und rechnet aus, was das zu API-Preisen kosten würde. Die App zeigt das an.

## Woher die Zahlen kommen

Beide Agenten schreiben jede Sitzung in eine Protokolldatei. `devbenchd` liest sie, nur lesend:
- **Claude Code:** `~/.claude/projects/**/*.jsonl`. Ist `CLAUDE_CONFIG_DIR` gesetzt, zusätzlich `<CLAUDE_CONFIG_DIR>/projects`.
- **Codex:** `~/.codex/sessions/**/*.jsonl`, oder `<CODEX_HOME>/sessions`.

Gezählt werden alle Sitzungen auf dem Rechner, nicht nur die aus DevBench.

## Was einmal zählt

- Claude Code schreibt eine Antwort einmal pro Block. Fortgesetzte und abgezweigte Sitzungen bekommen Kopien früherer Antworten. Jede Anfrage zählt einmal, mit ihren vollständigen Zahlen.
- Codex meldet laufende Summen. Gezählt wird nur, was eine Anfrage dazu bringt. Wiederholte, zurückgesprungene oder unstimmige Zählerstände werden übersprungen und als „fehlerhaft“ gemeldet, nicht geraten.
- Platzhalter, die nie die API erreicht haben, zählen nicht.

## Schnell beim zweiten Mal

Die Protokolle werden schnell mehrere GB groß. Deshalb merkt sich `devbenchd`, was jede Datei ergeben hat:
- Eine unveränderte Datei wird nicht noch einmal gelesen.
- Eine gewachsene Datei wird ab der letzten vollständigen Zeile weitergelesen.
- Eine neu geschriebene Datei wird ganz gelesen. Das erkennt eine Prüfsumme über die Bytes vor der letzten Leseposition.

Eine Probe mit 2,3 GB Protokollen: 1,3 s beim ersten Lesen der letzten 30 Tage, 75 ms beim zweiten.

## Kosten

- **Preise:** die öffentliche Preisliste von LiteLLM, einmal am Tag geladen und in `<data>/usage-rates.json` aufgehoben.
  - Ohne Netz gilt die alte Liste. Ohne jede Liste gibt es Tokens, aber keine Kosten.
- **Was berücksichtigt wird:** Cache-Lesen und Cache-Schreiben (5 Minuten und 1 Stunde), längere Prompts zum teureren Satz, schnellere Stufen.
- **Ohne Preis:** Ein Modell, das die Liste nicht kennt, steht als „ohne Preis“ da, nicht als kostenlos.
- **Abo:** Mit einem Abo sind die Kosten nur ein Vergleichswert.

## Abfrage

`usage.summary` mit einem Zeitraum:
- `since_day` und `until_day` als `YYYY-MM-DD`, beide eingeschlossen.
- `time_zone` als IANA-Name. Leer heißt die Zone des Rechners.
- Stundenweise (`resolution: hour`) mit `since` und `until` in Sekunden, höchstens 48 Stunden.

Die Antwort zählt nach Tag (oder Stunde), Agent und Modell:
- Tokens nach Eingabe, Cache lesen, Cache schreiben und Ausgabe.
- Kosten, gesamt und nach diesen Anteilen.
- Anzahl der Anfragen, davon ohne Preis.

Dazu pro Ordner, wie viele Dateien und Sitzungen gelesen wurden und was fehlte. Außerdem der Stand der Preisliste.

Noch nicht dabei: Verbrauch nach Repo und nach Sitzung, die Limits (5 Stunden, Woche) und die Provider-Seite (Version, Anmeldung, Updates).

---

## English summary

devbenchd counts the tokens Claude Code and Codex used on its host, from their own transcripts:
- **Sources:** `~/.claude/projects` (plus `CLAUDE_CONFIG_DIR`) and `~/.codex/sessions` (or `CODEX_HOME`). All sessions on the host count, not only DevBench's.
- **Counting:** each request counts once, including copies from resumed or forked sessions and Codex's running totals.
- **Speed:** a file's result is kept, so unchanged files are skipped and grown ones are read on.
- **Cost:** priced with LiteLLM's public table, cached for a day. Unknown models are "unpriced", not free.
- **Request:** `usage.summary` takes a day range (or up to 48 hours by the hour) and a time zone. It returns buckets by day or hour, provider and model.
