#!/usr/bin/env bash
# The app's tests that depend on the system it runs on. Used by CI on macOS and Windows.
set -euo pipefail
cd "$(dirname "$0")/../shuttle-app/src-tauri"
build=(cargo test --release --locked --lib --features tauri/custom-protocol)

if [[ "${OS:-}" == "Windows_NT" ]]; then
  # The app carries a manifest that asks for version 6 of the common controls. The test program
  # has none, and Windows may refuse to start it without one, so it gets one beside it.
  "${build[@]}" --no-run --message-format=json > "$RUNNER_TEMP/tests.json"
  node - "$RUNNER_TEMP/tests.json" <<'JS'
const fs = require('fs');
const manifest = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly>
    <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
      processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
  </dependentAssembly></dependency>
</assembly>
`;
const programs = fs.readFileSync(process.argv[2], 'utf8').split('\n')
  .filter((line) => line.startsWith('{')).map((line) => JSON.parse(line).executable).filter(Boolean);
if (!programs.length) throw new Error('no test program was built');
for (const program of programs) fs.writeFileSync(`${program}.manifest`, manifest);
JS
fi
"${build[@]}" -- hotkey components:: whatsapp_mutes::
