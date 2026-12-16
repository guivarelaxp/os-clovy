## Why

Depois da retirada do chat interno do Clovy, vários recursos exclusivos do antigo agente embutido permaneceram na interface, no backend Rust, no servidor MCP local e no empacotamento de release: **Rotinas** (e sons de rotinas / triggers de conectores), **Skills** (e cópia de skills embutidas no bundle), **Servidores MCP personalizados** (proxy de servidores arbitrários do usuário), **Memória** (aba inteira de Configurações, toggle/contagem por projeto e ferramentas MCP), **Instruções do projeto** e **Importar projetos do Claude**, além dos dois subsistemas pesados empacotados no app — **Navegador embutido (`agent-browser`)** e **Uso do computador (`computer-use` / `agent-desktop` / `Clovy Computer Use Driver`)**.

Manter esses subsistemas aumenta o peso do instalador e do build (inclusive toolchain Rust 1.89 extra só para `agent-desktop` e binários Chromium/Playwright no `agent-browser`), espalha superfícies sem utilidade na UI, mantém daemons de fundo desnecessários (scheduler de rotinas, polling de triggers do Google) e polui o catálogo MCP exposto para agentes externos. O dono pediu a remoção completa de tudo em uma única entrega, seguida de release `v0.1.22` (macOS + Windows).

## What Changes

- **Navegação e Configurações (UI):**
  - Remove o item **Rotinas** da barra lateral, a rota `routines` (`RoutinesView` e `src/components/routines/`), notificações de atenção de rotinas e **Sons de rotinas** em `Configurações -> Geral`. Destinos legados de `routines` redirecionam para **Hoje**.
  - Remove a aba **Memória** (`MemorySettingsSection`) das Configurações e redireciona destinos legados (`memory`, `skills`, `agent`) para **Geral**.
  - Remove **Servidores personalizados** (`AgentMcpServersSection`) e **Skills** (`SkillsSettingsSection`) de `Configurações -> Plugins`, além da seção `Avançado` (`BrowserUseControl` e `ComputerUseControl`) de `ConnectorsSection`, mantendo **Conectores** (Google, Linear, GitHub, Notion, Obsidian) intactos.
  - Remove as bandejas `BrowserSessionsTray` e `ComputerUseApprovalsTray` do layout global.
  - Em **Projetos** (que continuam como pastas de notas de reunião): remove o botão/diálogo **Importar projetos do Claude** (`ImportClaudeProjectsDialog`), o campo **Instruções do projeto** e a seção **Memória** dentro de `ProjectSettingsDialog`.
- **Backend Rust e startup:**
  - Remove inicialização e estado de `routines::start_scheduler`, `connectors::triggers::start`, `browser::setup`, `BrowserBroker`, `ComputerUseState`, `setup_computer_use_asset_scope`, `computer_use::shutdown` e `agent_sessions::skills::seed_bundled_skills`.
  - Remove comandos IPC do Tauri e módulos obsoletos para rotinas, skills, memória, servidores MCP personalizados do usuário, importação de projetos Claude, instruções/memória de pastas, navegador embutido e uso do computador.
  - **Preserva o conector gerenciado do Linear (`MANAGED_LINEAR_SERVER_ID`)** e suas ferramentas `mcp_linear_*` para clientes MCP externos, retirando apenas os servidores MCP personalizados da tabela `agent_mcp_servers`.
  - **Preserva tabelas e migrações SQLite existentes** (`routines`, `routine_runs`, `memories`, `memory_tombstones`, `agent_mcp_servers`, `agent_skill_settings`, `agent_sessions`, `agent_runs`, colunas de `folders`) e `identity_migration`, sem apagar nem corromper bancos existentes de usuários.
- **Servidor MCP local (`clovy-mcp`):**
  - Remove do catálogo e despacho (externo e vinculado): `list_memories`, `save_memory`, `update_memory`, `forget_memory`, todas as ferramentas de rotinas, todas as ferramentas de skills (`list_skills`, `load_skill`, `list_skill_settings`, `read_skill`, `update_skill`, `enable_skill`, `disable_skill`), servidores MCP personalizados do usuário, todas as 14 ferramentas de navegador e `computer_use`.
  - Limpa `projects` MCP tools removendo `instructions`, `memoryDisabled` e `memoryCount`.
  - Preserva intactos: `get_obsidian_vault`, notas, ditados, projetos (como pastas de notas), atividade (todos os relatórios e consultas), conectores (Google/Gmail/Calendar, GitHub, Notion), Linear gerenciado (`mcp_linear_*`), gravador (`start_recording`/`stop_recording`/`recording_status`), `clovy://context` e `clovy://guide`.
- **Build, empacotamento e CI/Release (macOS + Windows):**
  - Remove `clovy-computer-use-driver` de `src-tauri/Cargo.toml`, hooks de `agent-browser` e `computer-use` de `src-tauri/build.rs`, `src-tauri/tauri.conf.json`, `src-tauri/tauri.macos.conf.json`, `src-tauri/tauri.windows.conf.json`, `package.json`, `Makefile`, `scripts/tauri-*.mjs`, `scripts/build-macos-release.sh`, `scripts/build-windows.ps1`, `scripts/verify-windows-artifacts.ps1` e workflows `.github/workflows/{release,desktop,coverage}.yml`.
  - Remove `src-tauri/resources/agent-skills/`, `scripts/agent-browser/`, `scripts/prepare-agent-browser.mjs`, `scripts/prepare-computer-use*.mjs`, `scripts/prepare-agent-desktop.mjs`, `scripts/computer-use-*.{mjs,sh}`, `src-tauri/native/computer-use-fixture/`, `src-tauri/agent-desktop-pin.json` e `src-tauri/computer-use-*.json`.
  - Extrai o utilitário de bundle identifier usado por `scripts/prepare-local-transcriber.mjs` antes de remover `scripts/computer-use-dev.mjs`, mantendo a transcrição local macOS intacta.
  - Adiciona verificação explícita nos scripts de release macOS e Windows impedindo que `agent-browser`, `computer-use`, `agent-desktop` ou `agent-skills` reapareçam nos artefatos empacotados.

## Capabilities

### New Capabilities

- Nenhuma capability nova de produto; toda mudança reduz superfície obsoleta e endurece o contrato de empacotamento.

### Modified Capabilities

- `desktop-navigation-without-chat`: remove Rotinas, Memória, Skills, Servidores personalizados, Navegador embutido, Uso do computador, Importar projetos do Claude e Instruções/Memória de projetos; preserva Hoje, Notas de reunião, Projetos (pastas), Ditado, Áudio, Modelos, MCP e Conectores.
- `clovy-mcp-server`: remove ferramentas de memória, rotinas, skills, servidores MCP personalizados, navegador e computer use; preserva notas, ditados, projetos (pastas), atividade, conectores, Linear gerenciado, `get_obsidian_vault` e gravador.
- `computer-use-availability`: remove os requisitos do subsistema descontinuado de uso do computador.
- `cli-approval-broker`: remove requisito de turnos não assistidos de rotinas.
- `cli-engine-permissions`: remove cenário de rotina em `Modo de aprovação derivado do modo de segurança`.
- `chat-engine-presentation`: remove menção à importação de projetos do Claude Code da lista de superfícies de ícone.
- `release-distribution`: exige que os pacotes macOS e Windows não contenham `agent-browser`, `computer-use`, `agent-desktop` ou `agent-skills`, mantendo `clovy-mcp`, `Clovy Local Transcriber.app`, auxiliares de áudio/vídeo/ditado, assinaturas e `latest.json`.

## Impact

- **Frontend:** `src/components/sidebar/Sidebar.tsx`, `src/components/settings/{AppSettings,ConnectorsSection,settings-config}.tsx`, remoção de `src/components/routines/`, `src/components/plugins/`, `src/components/agent/{BrowserSessionsTray,ComputerUseApprovalsTray}.tsx`, `src/components/settings/{AgentMcpServersSection,MemorySettingsSection,SkillsSettingsSection}.tsx`, `src/components/folders/ImportClaudeProjectsDialog.tsx`, simplificação de `FoldersWorkspace.tsx` e `ProjectSettingsDialog.tsx`, limpeza de `src/app/`, `src/lib/`, `src/i18n/` (`en` e `pt-BR`) e `src/test/`.
- **Backend Rust:** `src-tauri/Cargo.toml`, `src-tauri/build.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/shutdown.rs`, `src-tauri/src/commands.rs`, `src-tauri/src/agent_mcp.rs`, `src-tauri/src/connectors/`, `src-tauri/src/mcp_server/`, remoção de `src-tauri/src/browser/`, `browser_broker.rs`, `computer_use*.rs`, `routines.rs`, `connectors/triggers.rs`, `claude_projects.rs` e recursos embutidos `src-tauri/resources/agent-skills/`.
- **Build & CI:** `package.json`, `Makefile`, `src-tauri/tauri*.conf.json`, `scripts/`, `.github/workflows/{release,desktop,coverage}.yml`.
- **Banco e dados existentes:** preservados sem migração destrutiva; perfis legados abrem normalmente em `Hoje`.
