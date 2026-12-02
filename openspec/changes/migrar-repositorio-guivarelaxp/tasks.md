# Tasks

## 1. Endpoint do updater

- [x] 1.1 Atualizar `src/test/updater-config.test.mjs` para exigir `https://github.com/guivarelaxp/os-clovy/releases/latest/download/latest.json` e ver o teste falhar (RED)
- [x] 1.2 Trocar o endpoint em `src-tauri/tauri.conf.json`; `pnpm vitest run src/test/updater-config.test.mjs` passa (GREEN)

## 2. Links vivos do repositório

- [x] 2.1 Atualizar `src/test/clovy-repository-branding.test.mjs` para o clone de `guivarelaxp/os-clovy` (RED), depois o `README.md` (GREEN)
- [x] 2.2 Trocar o repositório nos modelos de issue, nos user-agents de `scripts/check-cargo-release-age.py` e `scripts/check-pnpm-release-age.py`, em `docs/release-macos.md` e na nota do fork no `AGENTS.md`; `git grep "guilhermexp/os-clovy"` fora de ADRs, changes, histórico de CI, SBOM e fixtures retorna vazio
- [x] 2.3 Rodar a suíte leve afetada (`pnpm vitest run src/test/updater-config.test.mjs src/test/clovy-repository-branding.test.mjs src/test/release-manifest.test.mjs`) e `make org-references-check`; exit 0

## 3. Release no repositório novo

- [ ] 3.1 Commit de entrega na `main` com gate `review-pair.sh --staged --gate` e `--verify-receipt`; push para `guivarelaxp/os-clovy`
- [ ] 3.2 `pnpm version:bump 0.1.10`, commit `release: v0.1.10`, push da tag `v0.1.10`; workflow `release` conclui com sucesso em `guivarelaxp/os-clovy`
- [ ] 3.3 `curl -sL` dos endereços antigo e novo de `latest.json` mostra `0.1.10`, e o `latest.json` novo aponta pacotes em `guivarelaxp/os-clovy`

## Workflow follow-up

- Arquivar a change, `/sync` e `/cleanup`.
- O app instalado (0.1.9) oferece a 0.1.10 na próxima verificação; o aceite e a instalação são do dono.
