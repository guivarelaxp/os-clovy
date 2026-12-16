# Proposal

## Why

Na vista "Hoje", a coluna lateral direita exibe atualmente cerca de 24 linhas de texto técnico de telemetria e auditoria de captura (`Primeiro plano`, `Interação observada`, `Leitura provável`, `Supervisão provável`, `Presença indeterminada`, `Execução do agente: Desconhecido`, `Parcela do tempo elegível`, `Local, básico ou superior`, `Somente Trace`, `Sem diagnóstico`, `Dias parciais` e correlatos). Esse bloco polui a tela, exibe termos sem sentido para um usuário leigo e empurra **Categorias** e **Principais apps** para fora da área visível inicial. As métricas detalhadas continuam úteis no sistema, mas não devem aparecer como uma lista crua de texto no painel lateral principal.

## What Changes

- Substituir o bloco textual `ReportMetrics` no topo do painel lateral direito da vista "Hoje" (`TimelineStats.tsx`) por um resumo visual compacto e em linguagem simples, mantendo **Categorias** e **Principais apps** imediatamente abaixo.
- Exibir 3 cartões visuais com barra proporcional para o período selecionado: **Ativo** (`foregroundMs`, fallback `stats.focusedMs`), **Ocioso** (`idleMs`) e **Ausente** (`awayMs`), em pt-BR e en, seguindo as regras de UI em `spec/`.
- Exibir indicadores compactos de **Reuniões** e **Agentes** apenas quando houver duração medida maior que zero no período selecionado; omitir totalmente linhas com `0 min`, `Desconhecido` e textos explicativos de rodapé.
- Remover do painel lateral direito toda a lista textual de decomposição de presença e de cobertura/diagnóstico de captura (`Interação observada`, `Foco estimado`, `Leitura provável`, `Supervisão provável`, `Presença indeterminada` e toda a seção `Parcela do tempo elegível`).
- Preservar integralmente o cálculo e a disponibilidade dessas métricas no backend Rust, no banco SQLite, nas ferramentas MCP, na CLI, na aba `Resumo do dia` (`DayActivityReport`) e em `Configurações -> Atividade` (`CaptureHealth`).

## Capabilities

### New Capabilities

Nenhuma.

### Modified Capabilities

- `activity-timeline`: ajustar os requisitos `Estatísticas do dia` e `Cobertura por período e fonte` para que o painel lateral direito de "Hoje" apresente apenas um resumo visual enxuto e legível (tempo ativo, ocioso, ausente e atividade simultânea positiva, seguido por categorias e principais apps), mantendo os detalhamentos técnicos de presença e cobertura fora da coluna lateral principal (no backend, MCP, CLI, Resumo do dia e Configurações -> Atividade).

## Impact

- Somente frontend e testes de interface, sem mudança em Rust, banco, IPC, MCP ou CLI.
- Arquivos afetados: `src/components/activity-timeline/TimelineStats.tsx`, `src/styles/activity-timeline.css`, `src/i18n/messages/activity.ts` (se necessária chave nova de rótulo limpo ou remoção de chaves exclusivamente órfãs, sem quebrar textos usados em outros componentes) e `src/test/activity-timeline.test.tsx`.
- Fora de escopo (confirmado pelo usuário): `Categorias` e `Principais apps`, banner de captura no topo (`CaptureHealth.tsx`), aba `Resumo do dia` (`DayActivityReport.tsx`), explorador de `Sessões` e `Objetivos`.
- Sem novas dependências. Verificação visual em claro e escuro no app de desenvolvimento no `Mac-mini-M1-Dev` (conforme regra do projeto em `.tmp/session-context.md`).
