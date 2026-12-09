# GPU and neural (Maia) bot setup

Grandmaster Forge works fully without a GPU. A GPU only speeds up the optional
neural, human-like bot: Maia networks run by Leela Chess Zero (lc0). Stockfish
(analysis, review, puzzles) always runs on the CPU, governed by the
Performance profile in Settings -> Performance.

Nothing here is downloaded for you. Install the files yourself.

## 1. Performance profile (CPU)

Settings -> Performance shows the detected CPU, RAM and GPU and lets you pick:

- Light: 1-2 engine threads, small hash.
- Balanced (default): about half the logical cores.
- Max: all logical cores minus one (one is always left for the interface).
- Custom: your own thread count, capped at logical cores minus one.

Hash is scaled to your free RAM with caps. All running engines (live analysis, the
bot, batch analysis) share this budget, so the total never exceeds it.

## 2. Install lc0

Download one lc0 build from https://lczero.org/play/download/ (the v0.32.1 release
is at https://github.com/LeelaChessZero/lc0/releases). Pick the build for your hardware:

| Hardware | Release zip |
| --- | --- |
| NVIDIA RTX 20/30/40 | `lc0-v0.32.1-windows-gpu-nvidia-cuda12.zip` |
| NVIDIA GTX 16xx or older | `lc0-v0.32.1-windows-gpu-nvidia-cudnn.zip` |
| Any DirectX 12 GPU (AMD, Intel, NVIDIA; small download) | `lc0-v0.32.1-windows-onnx-dml.zip` (Windows 11's own DirectML is usually enough; if lc0 fails to load, run the zip's `install.cmd` once) |
| No GPU | `lc0-v0.32.1-windows-cpu-dnnl.zip` (or `-cpu-openblas.zip` for old CPUs) |

Unzip it and put `lc0.exe` plus every DLL from the zip into the app's engines folder,
the same folder that holds `stockfish.exe` (an `engines` folder next to the app, or
`./engines` in the working directory). lc0.exe on your `PATH`, or the `LC0_PATH`
environment variable, also works.

## 3. Install the Maia networks

Download the Maia-1 networks from https://github.com/CSSLab/maia-chess/releases/tag/v1.0:
`maia-1100.pb.gz` ... `maia-1900.pb.gz` (about 1.3 MB each; any subset works).
Put them, still gzipped, in `engines/maia/` next to `lc0.exe`. (`MAIA_WEIGHTS_DIR` also works.)

Final layout:

```
engines/
  stockfish.exe
  lc0.exe            (+ its DLLs)
  maia/
    maia-1100.pb.gz
    ...
    maia-1900.pb.gz
```

## 4. Use it

Restart the app. Settings -> Performance reports the Maia ratings found and the
backend. In Play vs Bot choose the "Maia (neural, human-like)" engine; the network
closest to the bot's rating is used with `go nodes 1`, Maia's intended setting (no search).

- With a GPU detected, turn on "Use GPU for neural bot". The backend is chosen from the
  backends your lc0 build reports: NVIDIA prefers `cuda`/`cudnn`, other GPUs use
  `onnx-dml`. With the toggle off, or no GPU, a CPU backend (`dnnl`, `blas`) is used.
- To force a backend, set the `perf_gpu_backend` setting to the lc0 backend name.
- If lc0 or the weights are missing, everything else works and the Settings line
  tells you what to add.

Maia networks are GPL-3.0 (see the maia-chess repository) and are not bundled.
