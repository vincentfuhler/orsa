# Getting started with ORSA

ORSA (Open Resin Slicing Assistant) is a slicer for MSLA resin printers with a built-in AI
assistant: you prepare a print with buttons, by asking Claude, or both.

*Deutsch: [Erste Schritte mit ORSA](getting-started.de.md)*

## 1. Install, start and connect Claude

Download ORSA from the [Releases page](https://github.com/vincentfuhler/orsa/releases) or build it
from source as described in the [README](../Readme.md#try-it). On first start the welcome dialog
appears (**Step 1 of 2**); **Next** takes you to the printer. The chat uses your Claude subscription
through the Claude Code CLI: install it, run `claude` in a terminal and log in with `/login`. No API
key is needed: if the CLI is logged in with API billing, ORSA does not start the chat, so no API
costs arise. When it works, the chat header says
**connected**.

![Welcome dialog, step 1 of 2](getting-started/en/01-start.jpg)

## 2. Choose your printer

In **Step 2 of 2** ("Which printer do you have?") search for your model, select it and click
**Apply**; printers marked **Tested in ORSA** have been tested. The printer sets the build plate and
the file format. You can change it any time with the printer chip in the title bar. **Later** continues without a
choice; the chip then stays yellow, and ORSA asks again before the first slice. If ORSA does not
know your printer's file format, it asks "Which file format does your printer accept?" – pick it
and click **Apply Format**.

![Choosing a printer in step 2 of 2](getting-started/en/02-printer.jpg)

## 3. Open a model

Use **Model › Import Model** or drop an STL or 3MF file onto the window. From Fusion, set ORSA up
once under **Settings** (gear icon in the title bar) **› Integrations** and then choose **3D Print › Print Utility "Custom"** in
Fusion; from SolidCraft, choose ORSA once under **Send to Slicer › Custom…**. If the same file
arrives again, ORSA asks whether to **Replace** the model (position, rotation and scale stay) or
load it **As New Model**.

![Model tab with an imported model and the Mesh card](getting-started/en/03-open.jpg)

## 4. Orient

On the **Orient** tab, **Suggest Orientation** asks the assistant for orientation suggestions. They
come with support area, islands, suction cups, resin traps and peel area; the first is shown as a
preview that you **Apply** or **Discard**. With **Set Visible Faces** you mark the faces that must
look clean, so supports and holes stay off them.

![Orientation suggestions with a preview to apply or discard](getting-started/en/04-orient.jpg)

## 5. Generate supports and read the risks

On the **Supports** tab, **Generate Supports** places supports with the selected preset (**Fine**,
**Normal**, **Heavy**). The **Hold** card then lists the risks like a traffic light: red means
critical, yellow means check, green means no risks found (the label **Keine Risiken erkannt** is not
translated yet). **Show** turns the view to the
zone, and the **Risks** button colours the zones on the model.

![Hold card with a critical suction cup and a yellow overhang](getting-started/en/05-risks.jpg)

## 6. Holes

Hollow parts can trap resin or act as suction cups. **Suggest hole** next to a risk – or
**Suggest Holes** on the **Orient** tab – shows drain or vent holes as a preview with the risk
before and after; **Drill** cuts them into the model (undo with ⌘Z). With **Place Hole** you click
the model to place a hole yourself; drag a placed hole to move it. Where no hole fits, the pointer
turns red. **Esc** ends the tool.

![Suggested vent hole as a preview with Drill and Discard](getting-started/en/06-holes.jpg)

## 7. Slice and print

Choose your resin on the **Slice** tab and click **Slice** (⌘R). The **Slice Result** card shows
print time, resin usage and whether every hole stays open in the layers; **Continue to "Print"**
takes you to the **Print** tab. There, **Save as …** writes the file for a USB stick (the button
shows your printer's file format, e.g. .goo; others under **Other Formats**). For printers with a
Chitu mainboard: **Enable Remote Print**, then **Upload** – this only transfers the file. Printing
starts only with **Start Print**.

![Slice result with print time, resin usage and open holes](getting-started/en/07-slice.jpg)

## 8. Ask Claude

Type in the chat on the right, for example:

- "Get this model ready to print."
- "Suggest an orientation with as few supports as possible on the front."
- "Is this ready to print?"

Claude works with the ORSA tools and shows every change in the app; you apply or discard it. The
assistant can be switched off under **Tools › Assistant on**: its buttons are then hidden and it can
no longer change the scene.

![Claude answering whether the cup is ready to print](getting-started/en/08-claude.jpg)

---

ORSA is based on [mslicer](https://github.com/connorslade/mslicer) by Connor Slade and is licensed
under the GPL-3.0, like mslicer.
