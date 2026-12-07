# Design

## Context

O repositório já está em `guivarelaxp/os-clovy` e o endereço antigo responde `301` para o novo, inclusive em `releases/latest/download/latest.json`. O workflow `release.yml` não fixa o nome do repositório; o endereço antigo aparece no endpoint do updater, em testes que travam esse endpoint e o link do README, em links de docs e nos user-agents dos checadores de idade de release.

## Goals / Non-Goals

**Goals:**
- O app passa a depender do endereço novo, sem depender do redirecionamento.
- A transição não deixa nenhum app instalado sem atualização.

**Non-Goals:**
- Trocar o identificador `dev.guilhermexp.clovy` ou a chave do updater.
- Reescrever ADRs, tarefas arquivadas, links antigos de runs de CI ou o namespace do SBOM do agent-desktop (identificador, não endereço consultado; mudá-lo exigiria refazer o pin do artefato).

## Decisions

- **Endpoint único trocado, sem lista dupla.** O Tauri aceita vários endpoints, mas a spec exige fonte única; e o redirecionamento cobre os apps antigos. Manter o antigo como segundo endpoint prenderia o app ao nome antigo para sempre.
- **Release ponte = próxima versão normal (v0.1.10).** O 0.1.9 instalado lê o manifesto pelo redirecionamento, instala a v0.1.10 (mesma chave) e passa a consultar o endereço novo. Não há release especial nem publicação no repositório antigo.
- **Fixtures de `release-manifest.test.mjs` ficam.** O nome do repositório ali é entrada do teste, não contrato do app.

## Risks / Trade-offs

- [Alguém criar `os-clovy` em `guilhermexp` antes de todos os apps chegarem à v0.1.10] → o redirecionamento quebra e esses apps param de receber update. Mitigação: regra registrada na memória do agente; a v0.1.10 sai logo após a migração.
- [Actions do repositório novo não rodarem (cobrança ou permissão)] → o release não sai. Mitigação: o repositório é público (minutos gratuitos); conferir a execução do workflow antes de dar a entrega por concluída.

## Migration Plan

1. Mesclar a troca de endpoint e links na `main` de `guivarelaxp/os-clovy`.
2. `pnpm version:bump 0.1.10`, commit `release: v0.1.10`, push da tag; acompanhar `release`.
3. Conferir que o endereço antigo e o novo servem `latest.json` 0.1.10.
4. Reversão: se o release falhar, a v0.1.9 continua servida pelos dois endereços; corrigir e publicar nova tag.
