# clovy-mcp-server Specification

## Purpose
Expõe os dados do Clovy (notas, transcrições, ditados, memórias e atividade) a clientes MCP locais como Claude Code e Cursor, e fornece as ferramentas do Clovy aos motores CLI do chat.

## Requirements

### Requirement: Servidor MCP local opcional
O Clovy SHALL oferecer um servidor MCP por stdio, desligado por padrão, que só responde enquanto o Clovy está aberto e o servidor está ligado nas configurações. A conexão entre o processo stdio e o app MUST ser local, restrita ao usuário e autenticada por um segredo da instalação. Com o app fechado ou o servidor desligado, as ferramentas MUST responder com erro claro.

#### Scenario: Servidor desligado
- **WHEN** um cliente MCP chama uma ferramenta com o servidor desligado
- **THEN** recebe erro informando que o servidor MCP do Clovy está desligado
- Test: integration — processo stdio contra app de teste com servidor desligado

#### Scenario: Conexão de outro usuário
- **WHEN** um processo sem o segredo da instalação tenta conectar ao canal local
- **THEN** a conexão é recusada
- Test: integration — conexão sem segredo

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

### Requirement: Recursos de contexto
O servidor SHALL expor os recursos `clovy://context` (data, hora e fuso atuais) e `clovy://guide` (guia de uso das ferramentas para modelos).

#### Scenario: Contexto atual
- **WHEN** um cliente lê `clovy://context`
- **THEN** recebe data, hora e fuso do sistema
- Test: unit — handler de recursos

### Requirement: Configuração para clientes
As configurações SHALL mostrar o comando e o trecho de configuração prontos para Claude Code e Cursor, com botão de copiar. O transporte MUST continuar sendo o relay local autenticado por instalação.

#### Scenario: Copiar configuração
- **WHEN** o usuário abre Configurações MCP com o servidor ligado
- **THEN** pode copiar o trecho de configuração para Claude Code ou Cursor

#### Scenario: Cliente já configurado
- **WHEN** um agente externo já configurado conecta após a atualização
- **THEN** pode inicializar, listar e ler com as mesmas configurações e filtros

### Requirement: Vínculo de turno
Cada turno CLI com ferramentas do Clovy SHALL receber um token de turno de uso único nos argumentos do `clovy-mcp` (`--turn <token>`), registrado pelo app com sessão, execução, CLI, modo de segurança e se o turno é assistido. O relay MUST enviar o token no handshake como campo aditivo `turn`, mantendo `clovyMcp: 1`. O token MUST NOT dispensar o segredo da instalação nem a checagem de usuário.

#### Scenario: Turno vinculado reconhecido
- **WHEN** um turno Claude ou Codex inicia com o servidor ligado
- **THEN** a conexão do `clovy-mcp` desse turno é associada à sessão e à execução corretas e lista as ferramentas de escrita
- Test: integration — CLI falso que conecta pelo relay real com `--turn`, `tools/list` e registro do app

### Requirement: Revogação do token de turno
O app MUST revogar o token quando a execução termina, falha ou é cancelada e MUST fechar as conexões vinculadas a ele. Token desconhecido ou revogado MUST ser recusado com `turn_expired`.

#### Scenario: Token revogado no fim da execução
- **WHEN** a execução é cancelada e um processo reusa o mesmo token
- **THEN** o handshake é recusado com `turn_expired` e nenhuma ferramenta executa
- Test: integration — socket real, cancelamento pelo `ChatEngineHost` e nova conexão com o token antigo

### Requirement: Catálogo de paridade com nomes fixos
O servidor SHALL oferecer a turnos vinculados as ferramentas de leitura e alteração do catálogo vigente, com os mesmos argumentos, limites, gates e erros das ferramentas nativas equivalentes, salvo onde indicado. Nomes MUST ser exatamente os das tabelas; este delta é o dono deles.

#### Scenario: Paridade de leitura paginada
- **WHEN** um turno vinculado lê uma nota com conteúdo maior que uma página e um ditado longo por id
- **THEN** recebe páginas sucessivas com `nextContentOffset` e `nextTextOffset` até o fim, sem perder caracteres
- Test: unit — banco de teste com textos multibyte longos, comparando a concatenação com o original

### Requirement: Leituras de conectores
Estas leituras SHALL executar sem aprovação do broker, com o escopo e a revalidação de conta atuais.

| Grupo | Ferramentas |
|---|---|
| Gmail, Calendar | `search_threads`, `read_thread`, `list_unread`, `list_events`, `get_event`, `find_free_slots` |
| GitHub | `list_repositories`, `get_pull_request`, `search_issues`, `get_issue`, `list_issue_comments` |
| Notion | leitura `notion-*` da allowlist atual |

#### Scenario: Leitura de conector sem cartão
- **WHEN** um turno vinculado chama `list_unread` de uma conta conectada
- **THEN** recebe as conversas sem cartão de aprovação e com o escopo revalidado
- Test: integration — servidor HTTP falso do Google e conta de teste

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

### Requirement: Mutações de conectores com broker
Estas mutações MUST obter aprovação pelo broker antes de qualquer chamada externa.

| Conector | Ferramentas |
|---|---|
| Gmail | `create_draft`, `send_email`, `modify_labels`, `archive` |
| Calendar | `create_event`, `respond_to_invite` |
| GitHub | `create_issue`, `update_issue`, `add_comment` |
| Notion | `notion-create-pages`, `notion-update-page` |

#### Scenario: Escrita negada
- **WHEN** um turno vinculado chama `send_email` e o usuário nega
- **THEN** a ferramenta devolve `isError` com `user_denied` e nenhuma chamada ao Google é feita
- Test: integration — servidor HTTP falso do Google sem requisições registradas

### Requirement: Credenciais de MCP ficam no app
Credenciais, headers e tokens de servidores MCP e conectores MUST permanecer no Keychain e na memória do app e MUST NOT ser escritos em argv, ambiente ou arquivo lido pelo CLI.

#### Scenario: Linear sem token no CLI
- **WHEN** um turno Codex usa `mcp_linear_*`
- **THEN** o argv, o ambiente e os arquivos temporários do CLI não contêm o token do Linear
- Test: integration — CLI falso que grava argv/env/arquivos e busca pelo token de teste

### Requirement: Autoridade de clientes MCP externos
Clientes sem vínculo de turno interno SHALL manter o acesso de leitura existente. Somente conexões externas locais autenticadas pelo relay SHALL poder descobrir e invocar as ferramentas adicionais autorizadas para essa superfície. O host MUST vincular a chamada ao cliente e à autoridade de dados e, quando a operação puder produzir efeito ou custo, exigir aprovação da operação exata. Uma conexão sem identidade externa validada continua limitada à leitura.

#### Scenario: Cliente externo pede gravação
- **WHEN** um cliente externo autenticado pede para criar ou atualizar uma nota
- **THEN** a ferramenta registra a solicitação com a prévia, escreve apenas após aprovação e devolve o resultado ao mesmo cliente

#### Scenario: Alvo ou autorização muda
- **WHEN** um pedido é recusado, expira, é cancelado, perde sua conexão ou o perfil muda antes do efeito
- **THEN** a chamada termina com erro sem aplicar a mudança

### Requirement: Ferramentas para agentes externos
O relay SHALL reutilizar os handlers e a validação do catálogo do Clovy para todas as ferramentas aplicáveis a um agente externo. O host MUST fornecer contexto isolado para ferramentas que dele precisem, anunciar apenas ferramentas realmente habilitadas e nunca vincular chamadas externas a conversas internas por ID fornecido pelo cliente. Extração de dados, alterações, conectores e automação devem continuar sujeitos aos escopos, permissões e pré-condições do produto.

#### Scenario: Descoberta e chamada sem chat
- **WHEN** o agente externo chama as ferramentas anunciadas através do relay
- **THEN** recebe resultados no cliente externo, com aprovação no Clovy quando aplicável, sem abrir ou criar conversa no app

### Requirement: Ferramentas de leitura sem broker
As ferramentas get_dictation, get_note e recording_status SHALL executar sem aprovação do broker, preservando paginação, retenção e argumentos existentes. A retirada de geração de mídia MUST NOT retirar essas leituras.

#### Scenario: Leitura sem geração
- **WHEN** um cliente autorizado lê um ditado ou nota longa e consulta o gravador
- **THEN** recebe as páginas e o estado com os limites existentes, sem aprovação de alteração ou chamada a geração de mídia

### Requirement: Geração de mídia retirada do MCP
O servidor MUST NOT anunciar nem executar generate_image, edit_image ou generate_video. Chamadas antigas SHALL falhar como ferramenta indisponível antes de requisição, cobrança ou geração de artefato. Demais ferramentas e suas fronteiras de autorização SHALL permanecer disponíveis.

#### Scenario: Cliente externo com catálogo antigo
- **WHEN** um cliente chama um dos três nomes de geração retirados
- **THEN** recebe erro de ferramenta indisponível sem requisição externa ou alteração de dados, enquanto consultas de notas, ditados, projetos, atividade e conectores continuam operantes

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
