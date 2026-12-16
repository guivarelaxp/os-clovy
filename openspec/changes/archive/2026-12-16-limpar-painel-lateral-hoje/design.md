# Design

## Context

Veja `proposal.md` para a motivação e `specs/activity-timeline/spec.md` para o contrato de comportamento.

Hoje, `src/components/activity-timeline/TimelineStats.tsx` possui dois ramos de renderização acima de **Categorias** e **Principais apps**:

1. Quando `report` está ausente, renderiza os 3 cartões visuais compactos `.timeline-stats-metrics` (`focused`, `idle`, `away`) com barras proporcionais.
2. Quando `report` está presente (o caso normal desde a v0.1.20), renderiza `ReportMetrics`, um `<dl>` de ~24 linhas de texto cru divididas em `Período selecionado`, `Atividade simultânea` e `Parcela do tempo elegível`.

O backend (`src-tauri/src/activity/timeline/stats.rs`), o MCP, a CLI, `CaptureHealth.tsx` (Configurações -> Atividade) e `DayActivityReport.tsx` (Resumo do dia) já recebem e preservam todos os campos detalhados de `ActivityReport`. O problema é restrito à apresentação do topo da coluna lateral direita em `TimelineStats.tsx`.

## Goals / Non-Goals

**Goals:**
- Unificar o topo de `TimelineStats.tsx` num resumo visual compacto e legível para qualquer usuário, tanto com `report` quanto com fallback `stats`.
- Manter **Categorias** e **Principais apps** imediatamente visíveis logo abaixo do bloco de cartões, sem rolagem desnecessária.
- Respeitar integralmente as regras de interface em `spec/` (`sentence-case`, `no-all-caps`, `no-typographic-dashes`, `no-tabular-numerals`, `design-tokens`, `type-scale`, `font-weights`) e os princípios de `impeccable` (`distill` e `clarify`).
- Manter suporte completo a temas claro e escuro, inglês e português do Brasil, e navegação acessível por teclado/leitor de tela.

**Non-Goals:**
- Alterar cálculos, schemas, IPC, MCP ou CLI no backend Rust.
- Alterar `Categorias`, `Principais apps`, `CaptureHealth.tsx`, `DayActivityReport.tsx`, `DaySummaryPanel.tsx`, `ReportExplorer` ou `ObjectiveTimeline`.
- Criar novas abas, painéis ou controles inspirados no Trace; a referência serve apenas para clareza visual e contenção de texto.

## Decisions

### 1. Cartões visuais unificados para o período selecionado
- **Decisão:** Remover `ReportMetrics` e renderizar sempre a grade compacta de 3 cartões `.timeline-stats-metrics` dentro de `<section className="timeline-stats-summary" aria-label={t("activity.report.selected")}>`:
  - **Ativo** / **Active** (`data-metric="focused"`): usa `report?.foregroundMs ?? stats.focusedMs`, barra em `var(--brand)`.
  - **Ocioso** / **Idle** (`data-metric="idle"`): usa `report?.idleMs ?? stats.idleMs`, barra em `var(--muted-foreground)`.
  - **Ausente** / **Away** (`data-metric="away"`): usa `report?.awayMs ?? stats.awayMs`, barra em `var(--border)`.
- **Rótulo "Ativo" / "Active" em vez de "Primeiro plano" ou "Focado":** "Primeiro plano" é jargão técnico e "Focado" conflita com o conceito de foco profundo (>= 25 min) usado em `Resumo do dia`. "Ativo" / "Active" traduz exatamente tempo em uso na tela em linguagem natural. A chave `activity.stats.focused` é usada exclusivamente por `TimelineStats.tsx` e passa a exibir `"Active"` (en) / `"Ativo"` (pt-BR).
- **Estado vazio:** Quando `report` indica ausência completa de registros no período (`activeMs === 0 && idleMs === 0 && awayMs === 0 && report.coverage.basicMs === 0 && report.coverage.recordedDays === 0`), exibir apenas uma frase curta (`activity.report.noData`) no lugar de 3 cartões zerados.
- **Alternativa descartada:** Manter um acordeão/botão "Diagnóstico" na coluna lateral. Descartado porque o usuário pediu expressamente remover esses textos técnicos da coluna lateral e eles já permanecem disponíveis no backend/MCP/CLI e nas demais superfícies técnicas.

### 2. Atividade simultânea condicional (somente > 0)
- **Decisão:** Quando `report` trouxer `meetingMs > 0` ou `agentMs != null && agentMs > 0`, renderizar logo abaixo dos 3 cartões uma linha compacta `.timeline-stats-parallel` com pills discretas (`.timeline-parallel-pill`) mostrando apenas os itens positivos:
  - `Reuniões` / `Meetings` + duração formatada (`meetingMs`)
  - `Agentes` / `Agents` + duração formatada (`agentMs`)
- **Quando ambos forem `0` ou `null`:** Nada é renderizado. Elimina `"Execução do agente: Desconhecido"`, `"Reunião gravada: 0 min"` e a nota de rodapé `"Os intervalos podem coincidir com o primeiro plano."`.
- **Preservação de contrato:** Mantém o cenário de atividades simultâneas (30 min ativos + 18 min de agente exibidos separadamente sem dupla contagem) de forma visual e sem ruído.

### 3. Adequação estrita às regras de estilo (`spec/`)
- **Decisão:** Ao ajustar `.timeline-metric-value` em `src/styles/activity-timeline.css`, remover `font-variant-numeric: tabular-nums;` conforme `spec/no-tabular-numerals.md`.
- Usar exclusivamente tokens existentes (`--sp-*`, `--fs-xs`, `--fs-md`, `--fw-medium`, `--radius-sm`, `--border-subtle`, `--surface-subtle`, `--foreground`, `--muted-foreground`, `--brand`) sem cores ou tamanhos fixos novos.
- Remover apenas regras CSS exclusivas do `<dl>` antigo de `.timeline-report` (`.timeline-report dl > div`, `.timeline-report dd`, `.timeline-report [data-part]`, `.timeline-report p`, `.timeline-report .timeline-stats-heading:not(:first-child)`), preservando intactas todas as classes `.timeline-report-*` usadas por `ReportExplorer` na aba `Sessões`.

### 4. Higiene de mensagens i18n sem regressão
- **Decisão:** Não remover nenhuma chave `activity.report.*` ainda referenciada em `ActivityTimelineView.tsx`, `DaySummaryPanel.tsx`, `TimelineSessionDetail.tsx`, `ActivitySettingsSection.tsx` ou `timeline-utils.ts`. Adicionar apenas as chaves curtas novas necessárias para os pills simultâneos (`activity.stats.meetings` e `activity.stats.agents`, em `en` e `pt-BR`) e atualizar `activity.stats.focused` para `"Active"` / `"Ativo"`.

## Risks / Trade-offs

- **Testes existentes que verificavam strings antigas de `ReportMetrics`:** `src/test/activity-timeline.test.tsx` afirma `"60%"`, `"40%"`, `"70%"`, `"Trace"`, `"Focused"` e `"Focado"` na região lateral. → **Mitigação:** Atualizar esses testes para o novo contrato visual (cartões `Active`/`Ativo`, `Idle`/`Ocioso`, `Away`/`Ausente`, pill condicional de `Agents`/`Meetings` quando > 0, e asserções negativas comprovando ausência de `"Parcela do tempo elegível"`, `"Trace"`, `"Interação observada"` e `"Desconhecido"` no painel lateral).
- **Largura estreita da coluna lateral em `pt-BR`:** Em janelas mais estreitas, 3 cartões lado a lado com valores como `"6 h 18 min"` podem quebrar ou apertar. → **Mitigação:** Garantir `min-width: 0` nos cartões e verificar visualmente em janelas larga e estreita, claro e escuro, no `Mac-mini-M1-Dev`.
- **19 arquivos staged de `deteccao-reuniao-windows` no checkout principal:** O checkout principal do MacBook mantém esses arquivos preparados no índice. → **Mitigação:** Executar a implementação e provas em clone/worktree limpo a partir da `main` (`e97aa5f6c`) no dispositivo escolhido pelo usuário, preservando o índice do checkout principal intacto até a integração.
