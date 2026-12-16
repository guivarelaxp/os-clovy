## ADDED Requirements

### Requirement: Leitura de cofre Obsidian
`get_obsidian_vault` SHALL permanecer disponível para descobrir o cofre Obsidian configurado sem aprovação do broker e sem expor skills ou rotinas retiradas.

#### Scenario: Descoberta do cofre Obsidian
- **WHEN** um cliente autorizado consulta `get_obsidian_vault` com cofre configurado
- **THEN** recebe o estado e caminho do cofre sem depender do subsistema de skills

### Requirement: Gateway gerenciado do Linear
O servidor SHALL continuar anunciando e executando as ferramentas do conector gerenciado do Linear (`mcp_linear_*`) pelo caminho autenticado no app, exigindo aprovação quando aplicável. Servidores MCP personalizados da tabela `agent_mcp_servers` MUST NOT ser anunciados nem executados pelo gateway.

#### Scenario: Linear gerenciado continua ativo sem servidores personalizados
- **WHEN** um cliente MCP externo autenticado lista ferramentas com Linear conectado e registros antigos em `agent_mcp_servers`
- **THEN** apenas as ferramentas gerenciadas do Linear (`mcp_linear_*`) são anunciadas e nenhum servidor personalizado do usuário é descoberto ou invocado

### Requirement: Recursos obsoletos retirados do MCP
O servidor MUST NOT anunciar nem executar ferramentas de memória, rotinas, skills, navegador embutido, uso do computador ou servidores MCP personalizados do usuário. Chamadas diretas a nomes aposentados SHALL falhar como ferramenta indisponível sem produzir efeitos colaterais. As ferramentas de projetos MUST deixar de expor ou aceitar campos de instruções e memória.

#### Scenario: Chamada a ferramenta aposentada
- **WHEN** um cliente MCP com catálogo antigo chama `list_memories`, `save_memory`, `list_routines`, `create_routine`, `list_skills`, `load_skill`, `navigate`, `start_session` ou `computer_use`
- **THEN** recebe erro de ferramenta indisponível sem abrir navegador, sem alterar o banco e sem criar pedido de aprovação

#### Scenario: Projetos sem instruções nem memória
- **WHEN** um cliente MCP consulta `list_projects`, `get_project`, `create_project` ou `update_project`
- **THEN** o schema e os resultados contêm apenas os metadados de pasta (`id`, `name`, `description`, datas e notas), sem `instructions`, `memoryDisabled` nem `memoryCount`

## MODIFIED Requirements

### Requirement: Ferramentas de dados do Clovy
O servidor SHALL expor, somente leitura, ferramentas com nomes `verb_object`: `search_notes`, `get_note`, `list_dictations`, e as de atividade `get_activity_timeline`, `search_activity`, `get_activity_stats`, `get_active_session`, `list_app_usage`, `get_session_detail`, `list_coding_agent_sessions`, `get_day_summary`, `get_day_panels`, `get_day_schedule`. Notas e ditados MUST vir do perfil ativo. A atividade (captura, linha do tempo, blocos de agentes, resumos) é da instalação, sem partição por perfil, como na vista "Hoje". Ferramentas de atividade MUST existir apenas com a captura ligada e respeitar exclusões, retenção e limites de saída.

#### Scenario: Busca de notas pelo Claude Code
- **WHEN** o Claude Code, configurado com o servidor do Clovy, chama `search_notes` com um termo de uma nota existente
- **THEN** recebe a nota com título e trecho, do perfil ativo
- Test: integration — chamada MCP real ao servidor com banco de teste

#### Scenario: Painéis e agenda do resumo do dia
- **WHEN** um cliente MCP chama `get_day_panels` para um dia e `get_day_schedule`
- **THEN** recebe os números que o Resumo do dia desenha (foco, ocioso, ausente, categorias, apps, foco por hora, minutos por frente, reuniões da partição aberta, blocos de agentes de código das fontes ligadas, rateados no dia), sem apps e domínios excluídos nem nada antes da retenção, e o horário do resumo com as notificações e o horário de silêncio
- Test: integration — `mcp_server::tests::day_panels_draw_the_day_from_filtered_activity_meetings_and_coding_agents`, `mcp_server::tests::day_schedule_reports_the_summary_time_and_notification_settings`

### Requirement: Ferramentas de escrita com broker
Estas ferramentas MUST obter aprovação pelo broker antes de qualquer efeito.

| Grupo | Ferramentas |
|---|---|
| Gravador | `start_recording`, `stop_recording` |
| Interação | `request_clarification` (tipo clarificação); `approve_action` (só turno Claude, para `--permission-prompt-tool`) |

#### Scenario: Escrita aprovada
- **WHEN** uma chamada autorizada pede `start_recording` e o usuário aprova o cartão
- **THEN** a ação executa uma vez após a aprovação e a ferramenta devolve o resultado
- Test: integration — broker real com resposta pelo comando de resolução

### Requirement: Autoridade de clientes MCP externos
Clientes sem vínculo de turno interno SHALL manter o acesso de leitura existente. Somente conexões externas locais autenticadas pelo relay SHALL poder descobrir e invocar as ferramentas adicionais autorizadas para essa superfície. O host MUST vincular a chamada ao cliente e à autoridade de dados e, quando a operação puder produzir efeito ou custo, exigir aprovação da operação exata. Uma conexão sem identidade externa validada continua limitada à leitura.

#### Scenario: Cliente externo pede gravação
- **WHEN** um cliente externo autenticado pede para criar ou atualizar uma nota
- **THEN** a ferramenta registra a solicitação com a prévia, escreve apenas após aprovação e devolve o resultado ao mesmo cliente

#### Scenario: Alvo ou autorização muda
- **WHEN** um pedido é recusado, expira, é cancelado, perde sua conexão ou o perfil muda antes do efeito
- **THEN** a chamada termina com erro sem aplicar a mudança

### Requirement: Geração de mídia retirada do MCP
O servidor MUST NOT anunciar nem executar generate_image, edit_image ou generate_video. Chamadas antigas SHALL falhar como ferramenta indisponível antes de requisição, cobrança ou geração de artefato. Demais ferramentas e suas fronteiras de autorização SHALL permanecer disponíveis.

#### Scenario: Cliente externo com catálogo antigo
- **WHEN** um cliente chama um dos três nomes de geração retirados
- **THEN** recebe erro de ferramenta indisponível sem requisição externa ou alteração de dados, enquanto consultas de notas, ditados, projetos, atividade e conectores continuam operantes

## REMOVED Requirements

### Requirement: Leituras de vault, skills e rotinas
**Reason**: Skills e rotinas foram retiradas do produto e do catálogo MCP.
**Migration**: A descoberta do cofre Obsidian segue em `Leitura de cofre Obsidian`; ferramentas de skills e rotinas falham como indisponíveis conforme `Recursos obsoletos retirados do MCP`.

### Requirement: Browser use com a aprovação do próprio broker do navegador
**Reason**: O navegador embutido (`agent-browser`) foi retirado do produto e do empacotamento.
**Migration**: Todas as 14 ferramentas de navegador deixam de existir no catálogo e retornam ferramenta indisponível.

### Requirement: Gateway de MCP do usuário e do Linear
**Reason**: Servidores MCP personalizados do usuário foram retirados; somente o Linear gerenciado permanece.
**Migration**: O suporte ao conector Linear gerenciado passa a ser especificado em `Gateway gerenciado do Linear`.
