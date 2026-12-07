## MODIFIED Requirements

### Requirement: Gatilho e consistência de versão
Um release SHALL ser gerado por push de tag `vX.Y.Z` em `guivarelaxp/os-clovy` ou por disparo manual informando essa tag. O workflow MUST falhar antes de qualquer build quando a tag não bater com a versão de `package.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock` e `src-tauri/tauri.conf.json`, ou quando um release com essa tag já existir.

#### Scenario: Tag igual à versão
- **WHEN** os quatro arquivos dizem `0.1.0` e a tag `v0.1.0` é enviada
- **THEN** o workflow segue para os builds
- Test: unit — script de verificação da tag (`src/test/release-version-check.test.mjs`)

#### Scenario: Tag diferente da versão
- **WHEN** a tag é `v0.1.1` e os arquivos dizem `0.1.0`
- **THEN** o workflow falha no primeiro job, sem build e sem release
- Test: unit — mesmo script, caso de divergência
