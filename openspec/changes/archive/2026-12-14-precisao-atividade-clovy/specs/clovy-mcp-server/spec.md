# Spec Delta

## ADDED Requirements

### Requirement: Consultas de atividade com cobertura e origem
O catálogo de leitura SHALL incluir `get_capture_health`, `get_activity_report`, `get_project_history`, `get_focus_patterns`, `get_context_switches`, `get_agent_productivity`, `get_rework_analysis`, `get_behavior_trends` e `get_activity_evidence`. MUST preservar os nomes existentes, escopos do cliente, separação de perfis e exclusões. As novas ferramentas MUST ficar indisponíveis com captura desligada.

#### Scenario: Conferência do mês
- **WHEN** o cliente autorizado consulta um mês com oito datas com sessões, dois dias parciais entre elas e sete dias de ditados
- **THEN** recebe cobertura separada, período, fuso, origem, limitações e totais iguais aos da interface, sem extrapolar um mês completo
- Test: integration — descoberta, chamada das nove ferramentas e confronto com Hoje

#### Scenario: Evidência restrita
- **WHEN** uma referência expira, é excluída, pertence a outro perfil ou perde autorização
- **THEN** o agente recebe indisponibilidade sem título, caminho, texto, identificador externo ou outro dado que revele a fonte
- Test: integration — perfil alternado, fonte desabilitada e referência forjada

### Requirement: Paginação estável de relatórios e detalhes
As consultas de período e detalhes com limite de saída SHALL oferecer continuação explícita, totais do intervalo completo, ordenação estável e indicação de resultado parcial. MUST manter a forma de consulta anterior e o indicador de truncamento, sinalizar quando uma continuação ficar inválida e permitir que clientes percorram todas as páginas.

#### Scenario: Milhares de registros
- **WHEN** um cliente consulta 2.198 sessões, lacunas e resumos longos, com limites de 300 registros por tipo e por página ou menos por tamanho
- **THEN** seguir as continuações até o fim recupera cada registro uma vez, inclusive empates de horário, e a soma recortada coincide com o agregado sem somar os totais de cada página
- Test: integration — paginação real pelo relay com truncamento por bytes e fronteiras de dia

#### Scenario: Mudança durante paginação
- **WHEN** a retenção ou uma regra de privacidade muda entre páginas
- **THEN** a continuação é invalidada com orientação de reinício, sem vazar dados retirados nem informar sucesso completo
- Test: integration — revogação, mudança de filtro, inserção concorrente e cliente legado
