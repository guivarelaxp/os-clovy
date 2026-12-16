## ADDED Requirements

### Requirement: Atividade disponível sem rotinas
Captura, classificação, resumos, linha do tempo, provedores e leitura de agentes de código da Atividade SHALL continuar disponíveis sem depender de agendador de rotinas, triggers de conectores ou navegador/uso do computador embutidos.

#### Scenario: Hoje funciona sem subsistemas removidos
- **WHEN** o usuário abre o aplicativo atualizado em Hoje
- **THEN** linha do tempo, resumo do dia, captura e leitura de agentes de código operam normalmente sem inicializar agendador de rotinas, polling de triggers, navegador embutido ou uso do computador

## MODIFIED Requirements

### Requirement: Interface sem chat interno
O Clovy SHALL abrir em Hoje e apresentar suas áreas de Atividade, notas de reunião, projetos (pastas de notas), ditado e configurações. O shell, menu nativo, bandeja, atalhos, busca, abas, notificações, notas e projetos MUST deixar de oferecer abertura ou criação de chat e MUST deixar de exibir Rotinas. Navegação legada de chat ou rotinas SHALL redirecionar para Hoje sem iniciar um turno.

#### Scenario: Abre e navega
- **WHEN** o usuário abre o app, abre uma aba ou segue um destino legado de chat ou rotinas
- **THEN** ele alcança uma vista suportada do app, sem composer, conversa, vista de Rotinas ou início de turno

### Requirement: Configurações sem agente interno
As configurações SHALL deixar de oferecer página Agente, aba Memória, seleção de motor para chat, geração de imagem/vídeo, sons de rotinas, servidores MCP personalizados, skills instaladas, navegador embutido e uso do computador. Destinos antigos (`agent`, `memory`, `skills`) SHALL abrir Geral sem painel vazio ou erro. Motores CLI e endpoints usados por notas, limpeza de ditado e Atividade MUST permanecer funcionais.

#### Scenario: Destino antigo de Agente
- **WHEN** o usuário abre uma aba persistida ou um atalho antigo para Agente, Memória ou Skills
- **THEN** abre Geral sem painel vazio, chat, erro ou turno iniciado, e sem seção de sons de rotinas

#### Scenario: CLIs continuam disponíveis
- **WHEN** o usuário configura ou executa notas, limpeza de ditado ou Atividade após a atualização
- **THEN** detecção, autenticação, seleção e execução dos motores e modelos locais suportados continuam disponíveis, sem seletor de chat interno

### Requirement: Integrações preservadas e gerenciáveis
O sistema SHALL manter o servidor MCP local do Clovy e os conectores nativos (Google, Linear, GitHub, Notion e Obsidian) com seus controles e credenciais existentes. Servidores MCP personalizados, skills, memória, navegador embutido, uso do computador, importação de projetos do Claude e instruções/memória de projetos MUST ser retirados sem apagar dados existentes no SQLite. Projetos MUST seguir como pastas de notas.

#### Scenario: Integração existente após a limpeza
- **WHEN** o usuário abre Plugins ou um agente externo chama um conector nativo configurado
- **THEN** Plugins exibe apenas os Conectores nativos (sem seção Avançado de navegador/uso do computador, sem Servidores personalizados e sem Skills) e os conectores mantêm suas permissões e aprovações

#### Scenario: Projetos após a limpeza
- **WHEN** o usuário abre Projetos e as configurações de um projeto
- **THEN** pode criar, organizar, renomear, descrever e excluir pastas de notas sem botão de importar do Claude, campo de instruções do projeto ou seção de memória

## REMOVED Requirements

### Requirement: Atividade e rotinas disponíveis
**Reason**: O recurso de Rotinas pertencia ao antigo agente embutido e foi retirado do produto por decisão explícita do dono.
**Migration**: A disponibilidade da Atividade passa a ser regida por `Atividade disponível sem rotinas`; destinos legados de `routines` redirecionam para `Hoje` e os registros históricos permanecem preservados no SQLite.
