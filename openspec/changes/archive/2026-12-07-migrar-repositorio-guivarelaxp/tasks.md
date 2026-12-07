# Tasks

## 1. Endpoint do updater

- [x] 1.1 Atualizar `src/test/updater-config.test.mjs` para exigir `https://github.com/guivarelaxp/os-clovy/releases/latest/download/latest.json` e ver o teste falhar (RED)
- [x] 1.2 Trocar o endpoint em `src-tauri/tauri.conf.json`; `pnpm vitest run src/test/updater-config.test.mjs` passa (GREEN)

## 2. Links vivos do repositório

- [x] 2.1 Atualizar `src/test/clovy-repository-branding.test.mjs` para o clone de `guivarelaxp/os-clovy` (RED), depois o `README.md` (GREEN)
- [x] 2.2 Trocar o repositório nos modelos de issue, nos user-agents de `scripts/check-cargo-release-age.py` e `scripts/check-pnpm-release-age.py`, em `docs/release-macos.md` e na nota do fork no `AGENTS.md`; `git grep "guilhermexp/os-clovy"` fora de ADRs, changes, histórico de CI, SBOM e fixtures retorna vazio
- [x] 2.3 Rodar a suíte leve afetada (`pnpm vitest run src/test/updater-config.test.mjs src/test/clovy-repository-branding.test.mjs src/test/release-manifest.test.mjs`) e `make org-references-check`; exit 0

## 3. Release no repositório novo

- [x] 3.1 Commit de entrega na `main` com gate `review-pair.sh --staged --gate` e `--verify-receipt`; push para `guivarelaxp/os-clovy`
  > `a8ab5311` (troca de repositório) + `53b6679f` (`release: v0.1.10`), push 2026-12-01. Gate exit 6, 1 achado refutado; `--verify-receipt --commit HEAD` tree=ok. Recibo: `.tmp/verify/migrar-repositorio-guivarelaxp/review-pair/1/` (`findings-1.md`).
- [x] 3.2 Primeiro release publicado a partir de `guivarelaxp/os-clovy` com o endpoint novo; workflow `release` conclui com sucesso
  > v0.1.10 (tag `53b6679f`, run 46791927509) não publicou: tentativa 1 falhou no Windows (variável `CLOVY_RELEASE_PLATFORMS` não veio na transferência; recriada), tentativas 2–4 canceladas por falta de runner macOS arm64 no GitHub. Substituída pela sequência concluída em `v0.1.18` (tag `dad76a30`, run `46863499170`), publicada em `2026-12-07T04:33:18Z` (`RE_kwDOUtZVDc4cH1RU`) com o endpoint novo.
- [x] 3.3 `curl -sL` dos endereços antigo e novo de `latest.json` mostra a versão publicada (v0.1.11), e o `latest.json` novo aponta pacotes em `guivarelaxp/os-clovy`
  > Verificado em 2026-12-07: tanto `guilhermexp/os-clovy` (redirect) quanto `guivarelaxp/os-clovy` retornam `version: "0.1.18"` com todos os pacotes apontando para `guivarelaxp/os-clovy/releases/download/v0.1.18/`.

## Workflow follow-up

- Arquivar a change, `/sync` e `/cleanup`.
- O app instalado (0.1.9) oferece a 0.1.10 na próxima verificação; o aceite e a instalação são do dono.
