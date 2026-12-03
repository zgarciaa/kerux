# Phase 0, milestone 8 — Gate round

[Phase 0](README.md) · Done 2026-12-03

## Goal

Gate 1: every item of [*Gate criteria*](README.md#gate-criteria) with its
command, on Windows and on WSLg (Wayland and X11), with the GPU path recorded
for each Linux run. Results go to *Results*; the decision (GPUI at rev
`<rev>`, or iced) is written here and in the roadmap's
[*Status*](../ROADMAP.md#status); `CLAUDE.md` lists the xtask scenarios.
Phases 1 and 2 are re-estimated from the real durations recorded in the
Phase 0 milestones ([Q26](../open-questions.md#q26)), and the roadmap's
phase table gets the new estimates.

If the gate fails on GPUI, milestones 3, 5 and 6 are redone on iced 0.14
(their `core` and `http` parts stay) and the gate runs again before Phase 2.

## Results

Measured on 2026-12-03, in one session, on the build of `14246ec` (the
milestone 6 and 7 code): `gpui-kit =0.12.0`, which pins `gpui-pre =0.3.15`
(snapshot of `zed@a36d485`). Release build (fat LTO), `cargo xtask
perf-bench --no-build --scenario <name>`, same machine as milestones 4–6
(Windows 11, Rust 1.100.0; WSL Ubuntu 26.04 with 7.7 GB, Rust 1.100.1).
Memory and sizes in MiB.

**The machine was not idle** on Windows: other applications were running
(31 % CPU load, 4.5 GB free of 15.8). That moves startup and frame times,
not memory. Startup and `large-json` were re-measured later on a lighter
load; see *Startup* below.

### Gate criteria

| Criterion | Budget | Windows 11 | WSLg Wayland | WSLg X11 |
|---|---|---|---|---|
| GPU path | | Direct3D 11 (GPUI's DirectX renderer), adapter 0 | lavapipe (software Vulkan, through wgpu) | lavapipe (software Vulkan, through wgpu) |
| Idle RSS, 30 s, 1 window | ≤ 60 | **71.2 (over)** | **166.7 (over)** | **163.3 (over)** |
| Idle private | — | 89.0 | 152.8 | 158.8 |
| First frame, median of 20 | < 300 ms | **406 ms (over; loaded machine)**; 276 ms re-measured | 188.5 ms | 173.5 ms |
| First frame, max of 20 | — | 479 ms | 236 ms | 240 ms |
| GUI binary | < 40 | 24.7 | 34.8 | 34.8 |
| `large-json`: RSS, 10 MB JSON shown | ≤ 150 | 93.6, 93.7, 93.9, 93.8 | **192.9 (over)** | **189.6 (over)** |
| `large-json`: longest frame, Send to formatted | < 16 ms | **16.1 (over)**, 6.8, 5.7, 5.9; 5.4, 3.5 re-measured | 6.2 | 3.7 |
| `large-json`: longest frame, scrolling to the end | < 16 ms | 2.9, 5.8, 4.0, 4.1 | 1.1 | 1.3 |
| `cancel`: cancel shown | ≤ 50 ms | 7.2 | 19.9 | 11.6 |
| `cancel`: longest frame, running / after cancel | < 16 ms | 4.1 / 0.7 | 1.9 / 0.9 | 1.2 / 0.6 |

The 20 Windows launches (ms): 418 398 470 410 406 379 415 479 448 433 406
388 393 391 399 411 400 387 397 416. Wayland: 201 187 171 196 183 190 173
218 217 202 227 236 186 194 180 175 179 172 215 161. X11: 165 162 173 161
209 174 183 172 208 163 172 162 157 182 186 198 240 196 169 192.

Recorded, not budget lines: Send to first lines 153.6–216.1 ms on Windows,
184.3 on Wayland, 121.6 on X11; Send to formatted 216.5–274.9, 215.2 and
170.0 ms; RSS after Close against before Send +6.2 MiB (Windows), +11.2
(Wayland), +9.1 (X11).

### Where the idle memory goes

**Windows.** The working set of the idle window (71.2 MiB), read page by
page with `QueryWorkingSet`, `VirtualQueryEx` and `GetMappedFileName` 30 s
after start:

| Part | MiB | Of it, shareable |
|---|---|---|
| DLL and EXE images | 45.2 | 40.8 |
| Mapped sections (12.4 an unnamed section, likely GPU and composition memory; locale and shader-cache files) | 14.6 | 14.6 |
| Private (heap, stacks, GPUI and app state) | 11.4 | 0 |

The largest images are the GPU drivers, and both are loaded: NVIDIA's D3D11
driver (`nvwgf2umx.dll` 6.3, `nvgpucomp64.dll` 1.8) and Intel's
(`igc64.dll` 4.2, `igd10iumd64.dll` 1.3), on a laptop with hybrid graphics.
GPUI takes DXGI adapter 0 (`gpui-pre-windows`, `directx_devices.rs`).
`kerux-gui.exe` itself is 5.6. The **private working set** (resident pages
no other process shares, Task Manager's "Memory" column) is **16.2 MiB**.
So ~55 MiB of the RSS is the system's and the drivers', and any
GPU-rendered window pays it on this machine.

**WSLg.** By mapping, from `/proc/<pid>/smaps` (Wayland, VmRSS 171 MiB):
`libLLVM.so.21.1` 56.6 (lavapipe compiles shaders with LLVM), heap 32.4,
`kerux-gui` 24.6, `libgallium` 10.2, `memfd:mesa-shared` 9.4,
`memfd:allocation` 8.0, `libvulkan_lvp.so` 7.7. About 95 MiB is the
software renderer. All of it counts as *private* on Linux, because no other
process maps those libraries. There is still no `dzn` ICD in Ubuntu 26.04's
`mesa-vulkan-drivers` (asahi, gfxstream, intel, intel_hasvk, lvp, nouveau,
radeon, virtio), so WSLg cannot measure a hardware path without building
Mesa.

### Plan B measured: iced 0.14

The gate's alternative was measured instead of assumed. The test program
is the Phase 0 window's shape in iced 0.14.0 (method label, URL input with
focus, Send button, empty pane), with the same release profile (fat LTO,
stripped). It was built in a scratch crate outside the workspace and
measured with the same page walk, idle 30 s, on Windows, minutes after the
GPUI window:

| Build | RSS | Private bytes | Private working set¹ | Notes |
|---|---|---|---|---|
| Kerux on GPUI (D3D11) | 71.1 | 88.9 | 15.8 | |
| iced, defaults (wgpu picks Vulkan) | 173.8 | 208.0 | 89.6 | NVIDIA and Intel Vulkan and D3D drivers all loaded |
| iced, `WGPU_BACKEND=dx12` | 122.6 | 117.6 | 60.2 | |
| iced, DX12 on the integrated GPU (`WGPU_POWER_PREF=low`) | 78.8 | 49.1 | 36.9 | |
| iced, `ICED_BACKEND=tiny-skia` (CPU rendering) | 25.5 | 9.5 | 8.5 | no GPU |

¹ Working set minus its shareable pages, from the page walk; for Kerux
`perf-bench` reads 16.2 from `PrivateWorkingSetSize`.

With a GPU renderer, iced uses more memory than GPUI on every backend; it
only wins with the CPU renderer. A CPU renderer would make the `large-json`
frames and Phase 2's typing budget the risk. GPUI on Linux renders through
wgpu too, so on WSLg both would sit on the same lavapipe.

### Decision

**GPUI stays** (owner, 2026-12-03), at `gpui-kit =0.12.0`, which pins
`gpui-pre =0.3.15`, the snapshot of `zed@a36d485`. Gate 1 did not pass as
written, with idle RSS over on every platform and Windows startup over
(on a loaded machine; 276 ms when re-measured, see *Startup*).
What decided it: the overrun is the platform's (shared system and driver
pages on Windows, the software renderer on WSLg), not GPUI's; the plan B
uses more memory with any GPU backend; and everything that depends on the
framework passes on Windows (frames, cancel, the 10 MB viewer's memory,
binary size).

**The idle budget line moves from RSS to private memory** (owner,
2026-12-03): ≤ 60 MB of the app's private resident memory, the private
working set on Windows and `smaps_rollup` `Private_*` on Linux, with RSS and
Private Bytes recorded next to it. `perf-bench` checks it since `86f5c78`;
the roadmap budget, `CLAUDE.md`, the Phase 2 README and the `perf-bench`
skill say so. On Windows: **16.2 MiB, within budget**. On WSLg: **153.4 MiB
(over)**, because lavapipe's pages count as private there. The WSLg memory
numbers stay a software-rendering reading, recorded and not decisive, until
native Linux is measured before v0.1 (Q4). The 10 MB JSON line
(≤ 150 MB) is still RSS, and passes on Windows (93.6 MiB).

### Startup

Re-measured on Windows on 2026-12-03, same binary (`14246ec`, `--no-build`),
on a lighter but not idle machine: an agent working in WSL and a browser
open, 20 % CPU load, 5.7 GB free of 15.8. Load only slows startup and
frames, so a pass here holds on an idle machine.

| Criterion | Budget | Windows 11, re-measured |
|---|---|---|
| First frame, median of 20 | < 300 ms | **276 ms (ok)** |
| First frame, max of 20 | — | 311 ms |
| `large-json`: RSS, 10 MB JSON shown | ≤ 150 | 93.6, 93.7 (private 37.1, 37.2) |
| `large-json`: longest frame, Send to formatted | < 16 ms | 5.4, 3.5 |
| `large-json`: longest frame, scrolling to the end | < 16 ms | 2.8, 2.5 |

The 20 launches (ms): 276 270 282 278 287 273 266 264 272 285 296 288 311
287 263 267 276 269 275 284. Send to first lines 107.6 and 104.4 ms; Send
to formatted 145.5 and 144.4 ms; RSS after Close +6.3 and +6.4 MiB against
before Send.

With these, every Windows budget line of the gate passes; the 406 ms and the
16.1 ms frame of the first round were the load. What stays open is macOS
CI.

### CI

- **Windows, Ubuntu and `deny`: green**
  (run 47158754932,
  push of `14246ec`, the 17 commits of milestones 4–7): `deny` 39 s,
  `check (ubuntu-latest)` 6 min 10 s, `check (windows-latest)` green.
- **macOS: green**, on the fifth attempt.
  Run 47158783542,
  started by hand for the gate, was cancelled after 15 minutes in the queue
  with "The job was not acquired by Runner of type hosted even after
  multiple attempts" (capacity constraints on macOS arm64 runners), the
  third time since milestone 2. A retry the same day (run 47186024335, on
  `13560e4`) failed the same way, the fourth. On the recreated repo, where
  `CI macOS` runs on every push to `main`
  ([repository settings](../repo-settings.md)), the push of `f97088e` got
  a runner and passed:
  [47190197444](https://github.com/zgarciaa/kerux/actions/runs/47190197444),
  8 min 5 s; `CI` on the same push
  ([47190197309](https://github.com/zgarciaa/kerux/actions/runs/47190197309))
  green on Windows, Ubuntu and `deny`. Every CI criterion of the gate
  passes.

The run ids 47158754932, 47158783542 and 47186024335 belong to the first,
private repo, which was recreated before going public; those runs are gone
and their results are the ones written here
([repository settings](../repo-settings.md#history)).

### Format

`docs/collection-format.md` v1 and `docs/adr/0001-collection-format.md` are
in `main` since `eda33b8` (milestone 7).

### Re-estimates

Real durations (Q26): milestone 1 (design) on 2026-12-01; milestones 2–7 in
about six sessions between 2026-12-02 10:17 and 2026-12-03 11:38, each M
milestone taking about one session, release builds included; this gate
round one session. Phase 0 took three calendar days against an estimate of
2–3 weeks. Phases 1 and 2 are re-estimated from that pace with margin:
**Phase 1, 2–3 weeks** (was 4–6) for its 18 milestones, which have no
framework risk; **Phase 2, 3–5 weeks** (was 8–10) for 15 GUI milestones,
where gpui-component has more unknowns and every view needs screenshot
review. Proposed; the roadmap's phase table carries them.

**Duration:** one session (2026-12-03), most of it waiting on the iced
build (5 min 52 s) and on CI.
