# Scope a UIKit preview to one catalog session

The preview can keep one guest process alive across story selections. Its
lifetime is limited to the running session. The experiment installs no
LaunchAgent, creates no shared device pool and uses no system-wide cleanup.
It is an opt-in measurement harness on the experimental branch. The existing
interactive catalog still has a single pad. No product CLI changes are needed
to reproduce this test.

## Reproduce on an Apple silicon Mac

Close Simulator and Device Hub. Use an installed iPhone 17 runtime with
Xcode 26 or 27, macOS 15+, Chrome, Node 22+, stable Rust and Python 3.
Use a graphical session with existing screen capture permission. Keep
the test window visible and leave the pad untouched until the run finishes.
Choose an empty output directory.

```sh
out=$(mktemp -d)
BACKEND=session bash experiments/ios-device/run.sh "$out"
python3 experiments/ios-session.py "$out"
```

The [runner](ios-device/run.sh) creates a disposable device and uses its
exact UDID for every command. The [fixture](ios-device/LivePad.h) listens on
a private FIFO inside that device's app container. A single byte requests
replacement of the current pad on the main queue. The fixture rejects a
switch while a touch is active. This receiver exists only in the session
build. It uses no polling timer.

## Measurements

The [driver](ios-device/session.mjs) warms up with one interaction, then
compares a guest process restart (A) with a view replacement in the same
process (B) in the order ABBA BAAB. The underlying Simulator, bridge,
display helper, Chrome tab and observer stay the same during these trials.
This isolates the guest lifecycle, unlike the separate viewer launches in
the [presentation comparison](ios-presentation.md). The test remounts a real
UIKit pad of the same type each time. It does not load new executable code
or switch a product app's dependency graph.

- **Switch** measures elapsed driver time from the command to confirmation
  of both the new guest state and a blue marker centered in the observed window.
  For a restart this includes two simctl calls. File observation, scheduling
  and polling at 10 ms intervals can add delay. This is a readiness check,
  not a physical display timestamp.
- **First press** measures from host HID injection to the matching mint
  marker's WindowServer display time. Each trial waits 250 ms after the
  readiness check before starting the gesture. That wait is excluded from
  both intervals. Each press is followed by a move and a release. The
  driver verifies positions and phases in the guest trace. The offline
  verifier checks each display timestamp against the saved observer trace.
- **View lifetime** counts creations and deallocations in the fixture. The
  last guest gets another 100 sequential remount requests without touches,
  followed by a check for exactly one live view. The fixture does not request other view
  types in this stress phase.
- **Idle resources** are sampled with ScreenCaptureKit stopped. The
  [sampler](ios-device/Usage.c) takes snapshots roughly once a second.
  It reports task physical footprint in MiB and CPU time as a percentage
  of one core. A tree can exceed 100%. Start, end, sampled peak, pressure
  indicators and task churn are retained in the raw output. The
  [XNU accounting fields](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/kern/bsd_kern.c)
  differ from resident set size. A sum of task footprints is an estimate,
  not a measurement of memory the system would recover by quitting.
- **Shutdown** records process IDs and start times and verifies their
  disappearance, along with absence of the test UDID from simctl. The
  [checker](ios-device/lifetime.py) never terminates processes. It does
  not require shared Apple services or an unrelated Simulator to exit.

The launchd_sim tree covers the dedicated Simulator including the guest.
The host helper and Rust bridge are separate. The dedicated Chrome tree
does not represent the incremental cost of one tab in an existing browser.
Short-lived tasks can be missed. System services outside these trees,
including WindowServer, are excluded. The whole-machine CPU and pressure
samples before boot and after teardown are context only. Idle windows
are sequential. In particular, terminating the guest exposes SpringBoard
and changes the content sent to the host, so subtracting those two tree
totals would be misleading.

## Results on two hosted Macs

[The paired run](https://github.com/toqoz/whit/actions/runs/50686412466)
used the same experimental code on Xcode 26.3 and 27.1, each with three
virtual cores and 7 GiB RAM. The four measurements per mode are too few
to infer tail behavior. Times below are median (minimum–maximum), in ms.

| iOS | Switch method | Switch | First press after switch | Move | Lift |
| --- | --- | ---: | ---: | ---: | ---: |
| 26.2 | Restart | 1942 (1816–5637) | 49.5 (21.6–131.6) | 43.1 | 55.2 |
| 26.2 | Remount | 51 (40–60) | 44.2 (32.9–51.2) | 38.3 | 33.0 |
| 27.2 | Restart | 3858 (2844–6691) | 69.7 (51.6–90.8) | 102.2 | 44.2 |
| 27.2 | Remount | 60 (35–77) | 47.3 (36.8–86.6) | 41.3 | 37.3 |

The first press of the whole session took 556 ms and 462 ms respectively.
That initial interaction remains a separate problem. The consistent gain
came from avoiding guest termination and launch on each switch. The
press distributions after switching overlap. Both jobs matched all 27
contact events per job. The last process on each VM had created 102 views
and released 101 after the additional stress cycle.

### Idle cost

End footprint in MiB and mean percent of one core. The guest is included
in the Simulator tree. The helper column sums the macOS capture host and
Rust bridge. Chrome and the test driver are separate. Windows are 10 s
except the settled window of 15 s. Each window starts after a 1.5 s pause.
Only the first three rows per OS use the same guest process.

| iOS | Idle window | Simulator MiB / CPU | Guest MiB / CPU | Helpers MiB / CPU |
| --- | --- | ---: | ---: | ---: |
| 26.2 | Before stress | 4007 / 140.8% | 15.84 / 0.008% | 21.11 / 0.09% |
| 26.2 | After 100 remounts | 4085 / 120.0% | 15.87 / <0.001% | 21.20 / 0.12% |
| 26.2 | Settled | 4090 / 105.5% | 15.87 / <0.001% | 21.17 / 0.15% |
| 26.2 | Guest terminated | 4086 / 130.5% | — | 22.22 / 0.10% |
| 26.2 | Guest relaunched, browser closed | 4107 / 207.1% | 15.46 / 0.016% | 21.19 / 0.15% |
| 27.2 | Before stress | 2157 / 55.7% | 14.13 / 0.089% | 18.36 / 0.23% |
| 27.2 | After 100 remounts | 2155 / 75.4% | 14.13 / 0.026% | 18.41 / 0.20% |
| 27.2 | Settled | 2158 / 73.5% | 14.12 / 0.004% | 18.42 / 0.17% |
| 27.2 | Guest terminated | 2228 / 185.8% | — | 18.41 / 0.16% |
| 27.2 | Guest relaunched, browser closed | 3145 / 213.6% | 13.99 / <0.001% | 16.95 / 0.14% |

The two settled windows contained 274 and 231 sampled Simulator processes
respectively. The dedicated Chrome trees used another 200 and 193 MiB.
No Simulator read misses were reported in these windows. The iOS 26.2
run sampled warning-level memory pressure in the first idle window. Both
machines reported normal pressure in their final post-deletion samples.
The entire VM reported 100% busy CPU during the idle windows on both
runners. These newly created devices were still doing background work.
Here idle means no user input. Do not extrapolate these CPU percentages
to a settled development Mac or infer that closing Chrome raised CPU use.

An [earlier run](https://github.com/toqoz/whit/actions/runs/50685241257)
also completed on 26.2. Medians were 2474 vs 64 ms for switching and
59.8 vs 50.6 ms for the following press. The settled Simulator footprint
was 3655 MiB with warning-level pressure. Its 27.2 job timed out listing
processes during browser launch. It passed teardown for the five identities
recorded by then and the test device. The paired run reduced the scope
of PID queries and allowed a longer timeout.

### Lifetime and limits

During the paired run, closing Chrome alone left the session alive for
measurement. Then the driver signaled its own parent shell, using SIGINT
on 26.2 and SIGTERM on 27.2. The bridge, capture host, guest, test driver
and Simulator were still running. Both runners verified the expected exit
status, zero remaining tracked process identities and removal of the exact
UDID. Each run tracked 12 identities across the session, including six
guest launches and the already closed browser and observer. The final
[offline checks](ios-session.py) also passed against both artifacts.

This does not test a kill during a gesture, SIGKILL, a machine crash or
every descendant process. The owning shell uses exit traps and cannot
guarantee cleanup after SIGKILL. For a catalog implementation, keep one
fixture per active runtime, share it across selections, and release the
whole dedicated device when the session exits. Consider shutting down the
runtime after a grace period with no viewers, with a measured restart cost
on reconnection. This experiment does not impose a disconnect timeout.
