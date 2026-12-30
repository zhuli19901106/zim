# SenseVoiceSmall local ASR assets

This directory holds the runtime and license files for Zim's default local
speech recognition engine (no Python, no external service). The model weights
are not committed to git; download them into this directory before packaging
the installer or deploying local speech recognition:

```powershell
.\download-sensevoice.cmd
```

The script (`scripts/download-sensevoice.ps1`) downloads the two files below
to `assets/sensevoice/` and verifies their size and SHA-256. Existing valid
files are skipped; pass `-Force` to re-download.

## Model

- `model.int8.onnx` (239,233,841 bytes, SHA-256
  `c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51`)
- `tokens.txt` (315,894 bytes, SHA-256
  `f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc`)

Source mirror: `https://modelscope.cn/models/poloniumrock/SenseVoiceSmallOnnx`
(the sherpa-onnx export of FunAudioLLM/SenseVoiceSmall INT8), matching the
official `csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17`
release. SenseVoiceSmall is Apache-2.0 licensed. The download script accepts
`-BaseUrl` (or `ZIM_SENSEVOICE_BASE_URL`) to use a different mirror.

## Runtime

`sherpa/` holds the Windows x64 runtime from the official
`sherpa-onnx-core==2.0.4` PyPI wheel (`py3-none-win_amd64`), plus an import
library for `onnxruntime.dll` generated from its two exported functions so the
Rust `sherpa-onnx` crate can link against the shared runtime. The installer
copies `sherpa-onnx-c-api.dll` and `onnxruntime.dll` next to the Zim
executables in `%LOCALAPPDATA%\zim`.

- sherpa-onnx (Apache-2.0), see `LICENSE-sherpa-onnx.txt`
- ONNX Runtime (MIT), `https://github.com/microsoft/onnxruntime`
