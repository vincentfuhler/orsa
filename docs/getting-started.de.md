# Erste Schritte mit ORSA

ORSA (Open Resin Slicing Assistant) ist ein Slicer für MSLA-Harzdrucker mit eingebautem
KI-Assistenten: Du bereitest einen Druck mit Schaltflächen vor, fragst Claude – oder beides.

*English: [Getting started with ORSA](getting-started.md)*

## 1. Installieren, starten und Claude verbinden

Lade ORSA auf der [Release-Seite](https://github.com/vincentfuhler/orsa/releases) herunter oder baue
es aus dem Quelltext, wie im [README](../Readme.md#try-it) beschrieben. Beim ersten Start erscheint
die Begrüßung (**Schritt 1 von 2**); **Weiter** führt zur Druckerwahl. Der Chat nutzt dein
Claude-Abo über die Claude-Code-CLI: Installiere sie, starte `claude` in einem Terminal und melde
dich mit `/login` an. Ein API-Schlüssel ist nicht nötig: Ist die CLI über API-Abrechnung angemeldet,
startet ORSA den Chat nicht – so entstehen keine API-Kosten. Wenn alles passt, steht im Chat-Kopf **verbunden**.

![Begrüßung, Schritt 1 von 2](getting-started/de/01-start.jpg)

## 2. Drucker wählen

In **Schritt 2 von 2** („Welchen Drucker hast du?“) suchst du dein Modell, wählst es aus und
klickst **Übernehmen**; Drucker mit **In ORSA geprüft** sind getestet. Der Drucker legt die
Druckplatte und das Dateiformat fest. Ändern kannst du ihn jederzeit über den Drucker-Chip in der
Titelleiste. Mit **Später** geht es ohne Wahl weiter; der Chip bleibt dann gelb, und vor dem ersten
Slicen fragt ORSA nach. Kennt ORSA das Dateiformat deines Druckers nicht, fragt es „Welches Dateiformat nimmt
dein Drucker an?“ – wähle es und klicke **Format übernehmen**.

![Druckerwahl in Schritt 2 von 2](getting-started/de/02-printer.jpg)

## 3. Modell öffnen

Über **Modell › Modell importieren** oder per Ziehen einer STL- oder 3MF-Datei ins Fenster. Aus
Fusion: ORSA einmal unter **Einstellungen** (Zahnrad in der Titelleiste) **› Integrationen**
einrichten, danach in Fusion **3D-Druck › Druckprogramm „Benutzerdefiniert“** wählen. Aus
SolidCraft: einmal unter **An Slicer senden › Custom…** ORSA wählen. Kommt dieselbe Datei erneut,
fragt ORSA, ob es das Modell **ersetzen** soll (Position, Drehung und Skalierung bleiben) oder es
**als neues Modell** lädt.

![Reiter Modell mit importiertem Modell und der Karte Netz](getting-started/de/03-open.jpg)

## 4. Ausrichten

Im Reiter **Ausrichten** holt **Lage vorschlagen** Lagevorschläge vom Assistenten. Sie zeigen
Stützfläche, Inseln, Saugnäpfe, Harzfallen und Abzugsfläche; der erste erscheint als Vorschau, die
du **übernimmst** oder **verwirfst**. Mit **Sichtflächen festlegen** markierst du Flächen, die
sauber bleiben sollen – Stützen und Löcher halten sich davon fern.

![Lagevorschläge mit Vorschau zum Übernehmen oder Verwerfen](getting-started/de/04-orient.jpg)

## 5. Stützen erzeugen und Risiken lesen

Im Reiter **Stützen** setzt **Stützen generieren** Stützen mit der gewählten Voreinstellung
(**Fein**, **Normal**, **Schwer**). Die Karte **Halt** zeigt danach die Risiken als Ampel: Rot heißt
kritisch, Gelb heißt prüfen, Grün: **Keine Risiken erkannt**. **Zeigen** dreht die Ansicht zur
Zone, die Schaltfläche **Risiken** färbt die Zonen am Modell ein.

![Karte Halt mit kritischem Saugnapf und gelbem Überhang](getting-started/de/05-risks.jpg)

## 6. Löcher

Hohle Teile können Harz einschließen oder wie ein Saugnapf wirken. **Loch vorschlagen** neben einem
Risiko – oder **Löcher vorschlagen** im Reiter **Ausrichten** – zeigt Ablauf- oder
Belüftungslöcher als Vorschau mit dem Risiko vorher und nachher; **Bohren** schneidet sie ins
Modell (rückgängig mit ⌘Z). Mit **Loch setzen** klickst du aufs Modell, um selbst ein Loch zu
setzen; ein gesetztes Loch verschiebst du per Ziehen. Wo kein Loch passt, wird der Zeiger rot.
**Esc** beendet das Werkzeug.

![Vorgeschlagenes Belüftungsloch als Vorschau mit Bohren und Verwerfen](getting-started/de/06-holes.jpg)

## 7. Slicen und drucken

Wähle im Reiter **Slicen** dein Harz und klicke **Slicen** (⌘R). Die Karte **Slice-Ergebnis** zeigt
Druckzeit, Harzverbrauch und ob alle Löcher in den Schichten offen bleiben; **Weiter zu „Drucken“**
führt in den Reiter **Drucken**. Dort schreibt **Speichern als …** die Datei für den USB-Stick (der
Knopf trägt das Dateiformat deines Druckers, z. B. .goo; andere unter **Weitere Formate**). Für
Drucker mit Chitu-Mainboard: **Netzwerkdruck einschalten**, dann **Hochladen** – das überträgt nur
die Datei. Gedruckt wird erst mit **Druck starten**.

![Slice-Ergebnis mit Druckzeit, Harzverbrauch und offenen Löchern](getting-started/de/07-slice.jpg)

## 8. Claude fragen

Schreib rechts in den Chat, zum Beispiel:

- „Mach das Modell druckfertig.“
- „Schlag eine Lage mit möglichst wenig Stützen auf der Vorderseite vor.“
- „Ist das so druckbereit?“

Claude arbeitet mit den ORSA-Werkzeugen und zeigt jede Änderung in der App; du übernimmst oder
verwirfst sie. Abschalten lässt sich der Assistent unter **Werkzeuge › Assistent an**: Dann sind
seine Schaltflächen ausgeblendet, und er kann die Szene nicht mehr verändern.

![Claude beantwortet, ob die Tasse druckbereit ist](getting-started/de/08-claude.jpg)

---

ORSA basiert auf [mslicer](https://github.com/connorslade/mslicer) von Connor Slade und steht wie
mslicer unter der GPL-3.0.
