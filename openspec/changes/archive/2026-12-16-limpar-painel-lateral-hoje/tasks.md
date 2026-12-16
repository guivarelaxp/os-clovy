# Tasks

## 1. Painel lateral limpo em `TimelineStats`

- [x] 1.1 Atualizar as mensagens em `src/i18n/messages/activity.ts` (`en` e `pt-BR`): ajustar `activity.stats.focused` para `"Active"` / `"Ativo"`, adicionar `activity.stats.meetings` (`"Meetings"` / `"Reuniões"`) e `activity.stats.agents` (`"Agents"` / `"Agentes"`) em sentence case, preservando todas as chaves `activity.report.*` ainda usadas fora de `TimelineStats.tsx`; verificar com `pnpm typecheck` e busca no repo sem chaves quebradas.
- [x] 1.2 Substituir `ReportMetrics` em `src/components/activity-timeline/TimelineStats.tsx` pelo resumo visual compacto (grade de 3 cartões `Ativo`, `Ocioso`, `Ausente` com barras proporcionais, estado vazio limpo quando não há registros no período e pills condicionais de `Reuniões` / `Agentes` apenas quando a duração for maior que zero), removendo toda a lista textual de presença e cobertura da coluna lateral; verificar com testes focados (RED -> GREEN) em `src/test/activity-timeline.test.tsx`.
- [x] 1.3 Atualizar estilos em `src/styles/activity-timeline.css` (remover `font-variant-numeric: tabular-nums` de `.timeline-metric-value` conforme `spec/no-tabular-numerals.md`, garantir `min-width: 0` nos cartões, estilizar `.timeline-stats-parallel` e `.timeline-parallel-pill` só com tokens existentes e remover apenas as regras órfãs do `<dl>` antigo de `.timeline-report` sem tocar nas classes `.timeline-report-*` do explorador); verificar com `pnpm check` e revisão contra `spec/`.
- [x] 1.4 Atualizar e ampliar `src/test/activity-timeline.test.tsx` cobrindo: totais coerentes nos 3 cartões em `en` e `pt-BR`, omissão total de atividade simultânea quando zerada/desconhecida, exibição separada de `Agentes`/`Reuniões` quando > 0 sem dupla contagem, estado vazio sem dados e asserções negativas comprovando ausência de textos técnicos (`Parcela do tempo elegível`, `Somente Trace`, `Interação observada`, `Desconhecido`, etc.) na coluna lateral; verificar com `pnpm test src/test/activity-timeline.test.tsx src/test/activity-timeline-lifecycle.test.tsx`.

## 2. Verificação visual e integração local

- [x] 2.1 Validar build e checagens de frontend (`pnpm check`, `pnpm typecheck`, `pnpm build` e testes focados de atividade) e conferir visualmente a tela "Hoje" no app de desenvolvimento no `Mac-mini-M1-Dev` (temas claro e escuro, largura normal e estreita, `Categorias` e `Principais apps` visíveis logo abaixo dos cartões sem poluição textual), salvando capturas de prova em `.tmp/verify/`.
- [x] 2.2 Conferir que os 19 arquivos staged de `deteccao-reuniao-windows` no checkout principal permanecem preservados e rodar `gitleaks git --staged --redact --no-banner` limpo antes do commit de entrega.

## Workflow follow-up

- Entregue na mesma release `v0.1.22` junto com `remover-recursos-obsoletos-agente`: arquivar ambas via `/openspec-archive-change`, publicar `v0.1.22`, sincronizar memória/repo via `/sync` e executar `/cleanup`.
