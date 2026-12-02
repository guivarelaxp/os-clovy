# Proposal

## Why

Em 2026-12-01 o repositório do Clovy foi transferido de `guilhermexp/os-clovy` para `guivarelaxp/os-clovy` (transferência nativa do GitHub, com releases, tags e secrets). O app instalado ainda busca atualizações no endereço antigo e só continua funcionando por causa do redirecionamento do GitHub, que se perde se algum dia existir outro `os-clovy` em `guilhermexp`. O app, as specs e a documentação precisam apontar para o dono novo.

## What Changes

- O updater do build de release passa a buscar `latest.json` em `https://github.com/guivarelaxp/os-clovy/releases/latest/download/latest.json` (mesma chave pública, mesmo canal único).
- Releases passam a ser gerados e publicados em `guivarelaxp/os-clovy` (o workflow já usa o repositório do próprio contexto; muda o contrato e a documentação).
- Links vivos para o repositório (README, modelos de issue, user-agent dos checadores de idade de release, `docs/release-macos.md`, nota do fork no `AGENTS.md`) passam para `guivarelaxp/os-clovy`.
- Publicação da v0.1.10 a partir do repositório novo: o app 0.1.9 instalado a recebe pelo redirecionamento e, dali em diante, consulta direto o endereço novo.
- Fica igual: identificador `dev.guilhermexp.clovy` (dados, Keychain, permissões do macOS), chave de assinatura do updater, ADRs e registros históricos (links antigos de runs de CI, namespace do SBOM do agent-desktop).

## Capabilities

### New Capabilities

### Modified Capabilities
- `app-updates`: a fonte única do manifesto passa de `guilhermexp/os-clovy` para `guivarelaxp/os-clovy`.
- `release-distribution`: o release é gerado por tag em `guivarelaxp/os-clovy`.

## Impact

- `src-tauri/tauri.conf.json` (endpoint do updater) e `src/test/updater-config.test.mjs`.
- `README.md` e `src/test/clovy-repository-branding.test.mjs`.
- `.github/ISSUE_TEMPLATE/*`, `scripts/check-cargo-release-age.py`, `scripts/check-pnpm-release-age.py`, `docs/release-macos.md`, `AGENTS.md`.
- Release v0.1.10 (`pnpm version:bump`, tag, workflow `release` no repositório novo).
