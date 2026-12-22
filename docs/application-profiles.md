# Application profiles

[OpenBlade user guide](README.md) · [简体中文](zh-CN/README.md#games) · [Русский](ru-RU/README.md#games)

Want HDR to turn on when you start a game, but keep your usual fan and
lighting settings? Create a profile for that game and change just HDR.

## Set up a game or app

1. Open **Profiles → Application profiles**. Choose **Discover installed games**
   to search Steam, Epic Games, Xbox and Battle.net, or **Add application** to
   browse for an `.exe` file.
2. Check the path. Choose the game itself, not its launcher. Give the profile a name.
3. Choose when the profile should run:

   | Choose | What happens when you switch windows |
   | --- | --- |
   | **While in foreground** | The profile stops applying until you switch back. |
   | **Until the activated process exits** | The profile stays active until you quit the app. |

4. Choose **Plugged in**, **Battery** or **USB-C**. Change the settings you
   want for that power source. Leave the rest unset to use your usual settings.
5. Choose **Save profile**. If a setting needs attention, the editor keeps
   your changes while you correct it. **Back** and **Cancel** discard the draft.

## What can I change?

Choose performance, fans, lighting, display settings, Gaming mode and, with a
Razer Laptop Cooling Pad connected, its fan and lighting settings.
**Copy saved controls from this power profile** starts with the power profile’s
custom CPU and GPU levels, fan curve and complete lighting effect. You can
then change or clear individual settings. To design a new effect, use
**Lighting** and save it to a power profile first.

For the display, you can change refresh rate, HDR, color profile and brightness
independently. OpenBlade picks the closest brightness level the internal
display supports. If two levels are equally close, it picks the lower one.

## If the wrong settings appear

- **A game moved.** Update its path in the profile. Discovery reads local
  installation information and groups the files it finds by game. Selecting
  a file opens the editor without launching it.
- **Two profiles match.** Manual controls take priority. A matching foreground
  rule wins over a rule that runs until exit. Of several games running until
  exit, the most recently activated one wins.
- **The window is closed.** Profiles still switch in the background. To stop
  a rule, disable or delete it. The remaining profile takes over.
- **Display settings stopped switching.** OpenBlade restores the previous
  display settings when the rule ends. If it can’t confirm a display change,
  it pauses automation until it can check the display state.

Profile import and export include application rules and brightness for each
power source. The service, Session Agent and tray app must be the same version.

## Implementation

The current-user agent observes foreground executables and holds process handles
for activated while-running rules. It reports sequenced context through typed
service IPC; the service binds it to the admitted interactive session and expires
unrenewed context. Existing typed capability and hardware admission still govern
every requested control. An application rule grants no new model support or
firmware command.

Persisted profiles use schema 23, exported profiles use schema 15, service IPC is
73 and display IPC is 2. Schema 22/14 files retain their application rules and
brightness overrides; earlier formats migrate without those settings. Older
files leave the new Turbo and Maximum Power Windows power-mode associations unset.
