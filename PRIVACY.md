# Privacy policy

ORSA – Open Resin Slicing Assistant – is a desktop application that runs on your computer. It
has no user accounts, no telemetry, no analytics and no crash reporting. The ORSA project does not
operate any server and does not receive any data from the application.

ORSA only connects to other systems in the cases listed below. Everything else – your models,
projects, settings, resin profiles and log files – stays on your computer (settings and the log
`latest.log` are kept in the ORSA settings folder, e.g. `%APPDATA%\ORSA` on Windows).

## 1. Update check (GitHub, only with your consent)

ORSA can look for new ORSA releases. It only does so after you have agreed: tick **Check for new
ORSA versions on GitHub at startup** in the welcome dialog and continue with **Next**, choose
**Enable** in the one-time **Update notifications** notice that users of an older ORSA version see
once, or choose a frequency other than *Never* in **Settings › Updates › Check for Updates**.
Without that consent – also on the very first start and after updating from an older ORSA
version – ORSA makes no request. *Later* in the welcome dialog makes no decision and sends
nothing; *No thanks* or closing the notice sends nothing either.

- **When:** at startup, at most as often as the chosen frequency (default *Daily*).
- **What is sent:** an HTTPS GET request to
  `https://api.github.com/repos/vincentfuhler/orsa/releases/latest` with the header
  `User-Agent: ORSA` and `Accept: application/vnd.github+json`. No ORSA version, operating
  system, file names, models, settings or identifiers are sent; ORSA compares the answer with its
  own version on your computer. As with every internet request, GitHub sees your IP address and
  the time of the request.
- **Who processes it:** GitHub, Inc., according to the
  [GitHub General Privacy Statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement).
- **What happens with the answer:** if a newer ORSA release exists, ORSA shows a notice with a
  link to its release page on GitHub. Nothing is downloaded or installed automatically.
- **How to turn it off:** untick the checkbox in **Help › About ORSA**, or set
  **Settings › Updates › Check for Updates** to *Never*.

## 2. Assistant chat (Claude by Anthropic)

ORSA's built-in assistant uses **your own installation of Claude Code**, Anthropic's command-line
program. Claude Code is not part of ORSA and is not shipped with it; you install it and sign in to
it with your own Claude account.

- **When:** only when you send a message in the chat (or answer one of the assistant's questions).
  At startup and when you open the chat panel, ORSA also runs `claude --version` and
  `claude auth status` locally to show whether Claude Code is installed and signed in; these do
  not send any of your content to the model.
- **What is sent:** Claude Code sends your messages, files you attach to the chat, and the results
  of ORSA's tools that the assistant calls (for example model names, measurements, analysis
  results, support and slicing data and rendered images of your model) to Anthropic, under your
  Claude account. ORSA itself does not send anything to Anthropic.
- **Who processes it:** Anthropic, according to its own terms and privacy policy:
  <https://www.anthropic.com/legal/privacy>. Claude Code also keeps its own local history and
  settings; see its documentation at <https://docs.claude.com/en/docs/claude-code>.
- **How to turn it off:** click **Assistant on/off** on the **Tools** tab. When the assistant is
  off, ORSA starts no Claude Code process and the chat is hidden. Without Claude Code installed,
  ORSA works as a regular slicer.

## 3. Remote printing on your local network

Network printing (from mslicer) is off by default and only starts when you use it (Print tab:
search or connect to a printer) or when you tick **Initialize at startup** in **Settings › Remote
Print**.

- Printer discovery sends a UDP broadcast (`M99999`, port 3000) to your local network
  (broadcast address configurable).
- ORSA connects to the printers you choose (Elegoo SDCP over WebSocket on port 3030, or the older
  MQTT protocol) and uploads the sliced files you send to print. For this it opens local MQTT,
  HTTP and UDP services on your computer that the printer connects to.
- Optional **webhook:** if you enable it, ORSA sends an HTTP POST with the text you configured
  (e.g. "Print %file% finished!") to the URL you entered when a print finishes.

No data leaves your local network unless you enter an external webhook URL yourself.

## 4. Local live channel

When the assistant is on (or ORSA is started with `--live`), ORSA listens on `127.0.0.1`, TCP port
47830 by default (`ORSA_LIVE_PORT`). Only programs on the same computer can connect – the ORSA
assistant tools (`orsa-mcp`) use it to show their suggestions in the app, and a second ORSA
instance uses it to hand over files to open. It is not reachable from other computers.

## 5. Links

Links and buttons such as *Getting started with ORSA*, *Report a Problem*, *ORSA on GitHub* or
the mslicer documentation open in your web browser only when you click them. The websites you
visit (e.g. GitHub, mslicer.com) have their own privacy policies. ORSA itself makes no requests
to mslicer.com.

## Third-party components with their own privacy terms

| Component | Used for | Privacy terms |
| --- | --- | --- |
| Claude Code / Anthropic | assistant chat (only if you install it and use the chat) | <https://www.anthropic.com/legal/privacy> |
| GitHub | update check (only with your consent); download, source code, issue reports (in your browser) | <https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement> |

## Contact

Questions about this policy: open an issue at <https://github.com/vincentfuhler/orsa/issues>.

---

## Kurzfassung (Deutsch)

ORSA hat keine Telemetrie, keine Analyse und keine Absturzberichte; das ORSA-Projekt betreibt
keinen Server. Verbindungen gibt es nur in diesen Fällen:

- **Update-Prüfung (nur mit Einwilligung):** erst wenn du im Begrüßungsdialog „Beim Start auf
  GitHub nach neuen ORSA-Versionen suchen“ ankreuzt und mit „Weiter“ bestätigst, im einmaligen
  Hinweis „Update-Hinweise“ für Nutzer älterer ORSA-Versionen „Aktivieren“ wählst oder in
  Einstellungen › Updates › Nach Updates suchen eine Häufigkeit wählst, fragt ORSA beim Start
  (Standard: täglich) per HTTPS-GET `https://api.github.com/repos/vincentfuhler/orsa/releases/latest`
  ab – nur mit `User-Agent: ORSA`, ohne Version, Betriebssystem oder Kennungen. GitHub sieht dabei
  deine IP-Adresse ([Datenschutzerklärung von GitHub](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement)).
  Ohne Einwilligung – auch beim ersten Start und nach einem Update von älteren ORSA-Versionen –
  keine Anfrage; „Später“ entscheidet nichts, „Nein danke“ und Schließen senden ebenfalls nichts. Bei einer neueren Version erscheint nur ein Hinweis
  mit Link zur Release-Seite, nichts wird automatisch geladen. Abschalten: Häkchen unter Hilfe ›
  Über ORSA entfernen oder „Nach Updates suchen“ = Nie. Anfragen an mslicer.com stellt ORSA nicht.
- **Assistent:** nur wenn du im Chat schreibst, sendet dein eigenes Claude Code (nicht Teil von
  ORSA) deine Nachrichten, Anhänge und Ergebnisse der ORSA-Werkzeuge (u. a. Modelldaten und
  gerenderte Bilder) unter deinem Claude-Konto an Anthropic
  ([Datenschutz von Anthropic](https://www.anthropic.com/legal/privacy)). Abschalten: Reiter
  Werkzeuge › Assistent an/aus.
- **Netzwerkdruck:** nur wenn du ihn nutzt – Drucker-Suche per UDP-Broadcast im lokalen Netz,
  Verbindung zum gewählten Drucker (SDCP/WebSocket, MQTT), optional ein selbst eingetragener
  Webhook.
- **Live-Kanal:** lokal auf `127.0.0.1` (Port 47830), nicht von anderen Rechnern erreichbar.
