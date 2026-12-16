# Spec Delta

## MODIFIED Requirements

### Requirement: Estatísticas do dia
O painel lateral da vista "Hoje" SHALL exibir cartões visuais compactos de tempo ativo, ociosidade e ausência do período selecionado, seguidos por categorias e principais apps. Reuniões gravadas e execução de agentes MUST aparecer apenas com duração positiva, e o painel MUST NOT expor jargões de presença ou diagnóstico de captura.

#### Scenario: Totais coerentes
- **WHEN** o dia tem 6 h de sessões e 1 h de lacunas ociosas
- **THEN** o painel lateral mostra 6 h de tempo ativo e 1 h ociosa nos cartões visuais, e a soma por categoria é 6 h
- Test: unit — agregador de estatísticas; component — painel lateral com dados do dia

#### Scenario: Atividade simultânea omitida quando zerada ou desconhecida
- **WHEN** o relatório do período tem `meetingMs` igual a zero e `agentMs` ausente ou zero
- **THEN** o painel lateral não exibe linhas de reunião gravada, execução de agente, "Desconhecido" nem decomposições técnicas como "Interação observada", "Leitura provável", "Supervisão provável" ou "Presença indeterminada"
- Test: component — painel lateral com relatório completo sem atividade simultânea

#### Scenario: Atividade simultânea exibida apenas quando positiva
- **WHEN** o relatório do período tem 30 min de tempo ativo e 18 min de execução de agente ou reunião gravada
- **THEN** o painel lateral exibe 30 min de tempo ativo e mostra separadamente o indicador compacto de agente ou reunião com 18 min, mantendo o total ativo sem soma dupla
- Test: component — painel lateral com agente ou reunião simultânea

### Requirement: Cobertura por período e fonte
O sistema SHALL calcular e disponibilizar cobertura básica, contextual e de conteúdo, intervalos elegíveis, exclusões sem identidade, pausas, falhas e tempo sem diagnóstico por dia, semana ou mês nos relatórios do backend, MCP, CLI, Resumo do dia e Configurações de Atividade, distinguindo dado importado, expirado, parcial e ausente de um zero medido. O painel lateral direito da vista "Hoje" MUST NOT exibir essa lista textual de cobertura e diagnóstico.

#### Scenario: Cobertura parcial
- **WHEN** 60 dos 100 minutos elegíveis possuem dados locais, 40 com conteúdo e mais dez cobertos somente por importação
- **THEN** a cobertura básica é 60%, a de conteúdo é 40% e a combinada é 70% com origem separada
- Test: unit — união de intervalos sobrepostos, virada de dia e mudança de fuso

#### Scenario: Cobertura técnica omitida na coluna lateral
- **WHEN** o usuário abre a vista "Hoje" com um relatório que possui métricas de cobertura parcial, exclusões, falhas ou tempo sem diagnóstico
- **THEN** o painel lateral direito não exibe a seção textual "Parcela do tempo elegível" nem rótulos técnicos como "Local, básico ou superior", "Somente Trace" ou "Sem diagnóstico"
- Test: component — painel lateral sem seção de cobertura técnica
