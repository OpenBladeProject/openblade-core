# Telemetry and battery history

[OpenBlade user guide](README.md) · [简体中文](zh-CN/README.md#history) · [Русский](ru-RU/README.md#history)

| What do you want to know? | Where to start |
| --- | --- |
| How much power am I using right now? | Check the live readings on **Dashboard**. |
| Did my fans speed up when the CPU got hotter? | Open **Telemetry** and turn on **Enable telemetry**. |
| What happened during a game? | [Record a session and replay it](#record-and-replay). |
| How much did the battery drain overnight? | [Load the Windows battery report](#windows-battery-report). |

## Read the chart

Move the pointer over a peak to compare temperature, power and fan speed at
that moment. Each has its own scale. Gaps mean readings were unavailable or
collection paused. Choose **Metrics and colors** to pick sensors and colors.

Click to pin a reading. **Previous sample** and **Next sample** move one
reading at a time. Choose **Follow latest** to return to live readings.

Telemetry starts off. OpenBlade remembers your choice for your Windows user.
Turning it off stops history collection and finishes an active recording.
It keeps your CSV files. Dashboard live readings have a separate setting.

<details>
<summary><strong>Zoom, compare readings and check statistics</strong></summary>

Hover over a chart to inspect the nearest original sample. The vertical
crosshair, on-chart value callouts and **At sample** column show the same original
sample across every metric. Callouts include the sample time and stay inside the
plot at either edge. These graph details hide when the pointer leaves, including
for a pinned sample. The table keeps its selected values and pin; moving back
over a graph shows that selected moment again.
Click to pin it, or use the sample arrows (**Previous sample** and **Next sample**)
in the compact tool group with the keyboard. The play/pause toggle controls
**Follow latest**; its tooltip and accessible name identify the action.
A pinned moment and its time window stay fixed as readings arrive. Choose
**Follow latest** to follow the newest readings again. Turn it off to hold the
visible window while browsing samples. If a pinned reading ages
out of the retained history, the chart clears it and says so. Hover, use
**Next sample**, or choose **Follow latest** to inspect available readings.

The analysis table shows each metric's minimum, average, maximum and available
reading count within the visible range. Counts expose missing readings in their
tooltips and accessible labels. All statistics use the original readings; drawing
fewer points does not change them. On a narrow window, expand **Range statistics**
for the minimum, average and maximum.

Drag either edge of the overview to resize the visible range, or drag its center
to move it. The start and end fields allow precise keyboard edits, including
fractional seconds and a UTC offset. The chart keeps the selected time bounds,
including empty spans before or after readings. Edited ranges stay fixed until
you choose **Follow latest** or use the timeline
inline **Full range** action beside the timeline label. If older readings expire, the
chart shows the available range and explains the adjustment. Starting or stopping
a CSV recording keeps the current selection.

The page identifies live data, stale data and local CSV replay. Power-source and
active-profile changes appear below the chart. Available sensors depend on the
laptop and the current control state.

</details>

## Record and replay

1. Choose **Record CSV**, pick a local file, then start the game. You can
   close the window while you play. Exiting the tray app ends the recording.
2. Choose **Stop recording** to finish saving the CSV.
3. Choose **Open CSV replay** and select your file. **Return to live** takes
   you back to your current readings.

Replay uses the original times and power sources. It stays separate from
live history. OpenBlade keeps recordings on your computer.

<details>
<summary><strong>Recording limits and unfinished files</strong></summary>

The app requests sensor readings while the live view is open or a recording
is active. Recording works even when normal live readings are off.

Recordings are limited to 24 hours and 86,400 readings. Queue and file size
limits also apply. OpenBlade writes a `.partial` file beside the destination
until it finishes saving. If it can’t finish, it shows where to find the
partial file. You can start a new recording.

</details>

## Windows battery report

Open **Telemetry > Windows battery report** and choose **Load battery history**. The
current-user agent asks Windows `powercfg /batteryreport` for the last 24 hours.
The timeline shows battery, AC power and unknown periods in labeled rows on a
shared time scale. Expand **Interval details** for activity, start charge and
discharged energy. Missing activity or energy remains unknown. This is Windows'
historical report, separate from OpenBlade's live telemetry.

The summary shows design capacity, full-charge capacity, health and cycle count
when Windows provides them. The report's generation time identifies its age.
