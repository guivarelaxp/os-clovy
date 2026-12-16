## Context

O Clovy já removeu o agente nativo (sidecar Node SEA) e a interface de chat interno, tornando-se um aplicativo desktop focado em:
- **Hoje** (Atividade, linha do tempo, resumo do dia, captura e blocos de agentes de código);
- **Notas de reunião** e **Projetos** (pastas de notas de reunião);
- **Ditado** e transcrição local macOS (`Clovy Local Transcriber.app`);
- **Modelos** (transcrição local e provedores CLI/endpoint para notas, limpeza e Atividade);
- **Servidor MCP local** (`clovy-mcp`) para clientes externos;
- **Conectores nativos** (Google/Gmail/Calendar, Linear, GitHub, Notion e Obsidian).

Restaram, porém, grandes fatias herdadas do agente interno em todas as camadas:
1. **UI & estado:** Rotinas (`RoutinesView`, sidebar, notificações de atenção, `RoutineSoundsSettingsSection`), aba Memória (`MemorySettingsSection`), Skills (`SkillsSettingsSection`), Servidores MCP personalizados (`AgentMcpServersSection`), controles avançados de Navegador e Uso do computador dentro de `ConnectorsSection` (`BrowserUseControl`, `ComputerUseControl`), bandejas flutuantes (`BrowserSessionsTray`, `ComputerUseApprovalsTray`), e sobras de chat em Projetos (`ImportClaudeProjectsDialog`, campo `Instruções do projeto` e toggle/link de Memória em `ProjectSettingsDialog`).
2. **Backend Rust & MCP:** agendador `routines::start_scheduler`, daemon `connectors::triggers::start`, `browser` / `browser_broker`, `computer_use*` + binário `clovy-computer-use-driver`, `claude_projects`, comandos IPC de memória/skills/rotinas/servidores personalizados, seeding de `agent-skills` no startup, e os grupos MCP correspondentes.
3. **Empacotamento & CI:** `agent-browser` (~417 MB de cache/Chromium + patch/adapter) e `computer-use` (`agent-desktop` que exige toolchain Rust 1.89 extra no workflow de release + `Clovy Computer Use Driver.app` / `clovy-computer-use-driver.exe` + self-tests macOS/Windows), além de `resources/agent-skills`.

Esta especificação documenta as decisões de engenharia para remover tudo de uma vez sem quebrar:
- bancos SQLite existentes de usuários;
- conector gerenciado do **Linear** (`mcp_linear_*`);
- descoberta do cofre **Obsidian** (`get_obsidian_vault`);
- transcrição local macOS (`Clovy Local Transcriber.app`);
- builds e verificações de release **macOS universal** e **Windows NSIS**.

## Goals / Non-Goals

**Goals:**
- Retirar 100% da UI, rotas, comandos IPC, daemons, ferramentas MCP, recursos empacotados, scripts de build e passos de CI de: Rotinas (+ sons/triggers), Skills, Servidores MCP personalizados, Memória, Instruções/Memória de Projetos + Importar projetos do Claude, Navegador embutido (`agent-browser`) e Uso do computador (`computer-use`).
- Garantir fallback silencioso e seguro para abas/destinos persistidos antigos (`routines` -> `Hoje`; `memory`/`skills`/`agent` -> `Configurações > Geral`).
- Manter integralmente funcionais: `Hoje`, `Notas de reunião`, `Projetos` (pastas de notas), `Ditado`, `Áudio`, `Modelos`, `MCP` (servidor local + aprovações externas), `Conectores` (Google, Linear, GitHub, Notion, Obsidian) e transcrição local.
- Deixar os pipelines de release macOS e Windows mais enxutos, mais rápidos e com verificação explícita contra vazamento de artefatos retirados.

**Non-Goals:**
- Não alterar schema/migrações SQLite nem dropar tabelas legadas (`routines`, `routine_runs`, `memories`, `memory_tombstones`, `agent_mcp_servers`, `agent_skill_settings`, `agent_sessions`, `agent_runs`, colunas de `folders`).
- Não remover `chat_engine` ou `agent_sessions` onde módulos ainda vivos (`db/repositories`, `mcp_server`, `agent_recorder`, `identity_migration`) dependam dos tipos compartilhados (`AgentSafetyMode`, `run_partition`, `legacy_import`/`retirement`); focar a limpeza nos subsistemas explicitamente aposentados para evitar regressões em migração de identidade e partições.
- Não mexer em `deteccao-reuniao-windows` (os 19 arquivos staged no checkout principal do MacBook) nem misturá-los nesta entrega.

## Decisions

### D1 — Navegação, Configurações, Projetos e fallbacks legados (Frontend)
- **Barra lateral (`src/components/sidebar/Sidebar.tsx`, `src/app/app-shell.tsx`, `src/app/tabs/tabs.ts`):**
  - Remover `"routines"` de `SidebarView` / `NavTarget` ativo e tratar `"routines"` no normalizador de abas legadas (`tabs.ts`) igual a `"home" | "agent" | "agent-sessions"` -> redireciona para `today`.
  - Remover o botão de navegação `Rotinas` da sidebar, `RoutinesViewRoute` de `workspace-lazy.tsx` e `app-workspace-view.tsx`, `ROUTINE_OPEN_EVENT` / `routineOpenReady` de `use-app-external-events.ts`, `useAgentAttentionNotifications` e `src/components/routines/`.
  - Remover comando de busca/atalho que menciona `computer use` ou `routines` ou `memory` em `Sidebar.tsx` (mantendo o atalho de `Conectores`/`Plugins` sem `"computer use"`).
- **Configurações (`src/components/settings/settings-config.ts`, `AppSettings.tsx`, `ConnectorsSection.tsx`):**
  - Remover `"memory"` de `SettingsTab` / `SETTINGS_TABS` e da lista de itens na `Sidebar.tsx`. `normalizeSettingsTab` já cai para `"general"` para qualquer destino desconhecido (`"memory"`, `"skills"`, `"agent"`).
  - Remover `<RoutineSoundsSettingsSection />` de `Configurações -> Geral` e remover `src/lib/agent-sound-settings.ts`.
  - Remover `<MemorySettingsSection />` (`src/components/settings/MemorySettingsSection.tsx`), `<AgentMcpServersSection />` (`AgentMcpServersSection.tsx` + `src/lib/agent-mcp.ts`) e `<SkillsSettingsSection />` (`SkillsSettingsSection.tsx`).
  - Em `ConnectorsSection.tsx`: remover o bloco `connectors-advanced-row`, `advancedOpen`, `<BrowserUseControl />`, `<ComputerUseControl />` e toda a pasta `src/components/plugins/` (que só continha esses controles).
  - Em `src/app/app-layout.tsx`: remover `<BrowserSessionsTray />` e `<ComputerUseApprovalsTray />` e apagar ambos em `src/components/agent/` (mantendo `MarkdownContent.tsx` se usado em notas/resumo; conferir referências antes).
- **Projetos (`src/components/folders/FoldersWorkspace.tsx`, `ProjectSettingsDialog.tsx`):**
  - Remover `ImportClaudeProjectsDialog.tsx` e qualquer botão/estado de importação de projetos do Claude em `FoldersWorkspace.tsx`.
  - Em `ProjectSettingsDialog.tsx`: remover o campo `Instruções do projeto` (`instructions`, `setFolderInstructions`, validação de limite), toda a seção `<section className="project-settings-memory">` (`listMemories`, `memorySettings`, `setFolderMemoryDisabled`, `onManageMemory`), e prop `openMemorySettings` / `memoryFolderFilter` de `use-app-state.ts`, `App.tsx`, `app-workspace-view.tsx` e `FoldersWorkspace.tsx`.
  - Manter em `ProjectSettingsDialog.tsx`: nome, descrição, salvar e excluir projeto.
  - Respeitar `spec/sentence-case.md`, `spec/no-typographic-dashes.md`, `spec/no-tabular-numerals.md` e `spec/design-tokens.md`.

### D2 — Startup, estados gerenciados e comandos IPC do Tauri (Backend Rust)
- Em `src-tauri/src/lib.rs`:
  - Remover módulos `browser`, `browser_broker`, `claude_projects`, `computer_use`, `computer_use_cancel`, `computer_use_cursor`, `computer_use_macos`, `computer_use_owned_runtime`, `computer_use_permission_drag`, `computer_use_policy`, `computer_use_windows`, `routines` (e seus arquivos de teste `routine_dispatch_failure_tests.rs`).
  - Remover `.manage(Arc::new(browser_broker::BrowserBroker::default()))` e `.manage(computer_use::ComputerUseState::default())`.
  - Em `.setup`: remover `agent_sessions::skills::seed_bundled_skills`, `setup_computer_use_asset_scope`, `browser::setup`, `routines::start_scheduler` e `connectors::triggers::start`.
  - Em `src-tauri/src/shutdown.rs`: remover `crate::computer_use::shutdown(app)` e qualquer limpeza de browser/rotinas.
  - Em `.invoke_handler`: remover os comandos IPC de:
    - skills (`list_agent_skills`, `read_agent_skill`, `update_agent_skill`, `set_agent_skill_enabled`);
    - browser (`browser_access_get`, `browser_access_set`, `browser_sessions`, `browser_human_takeover`, `browser_resume_control`, `browser_stop_session`);
    - custom MCP servers (`list_agent_mcp_servers`, `create_agent_mcp_server`, `update_agent_mcp_server`, `delete_agent_mcp_server`, `test_agent_mcp_server`, `connect_agent_mcp_oauth`, `cancel_agent_mcp_oauth`, `disconnect_agent_mcp_oauth`);
    - rotinas e triggers (`list_agent_routines`, `create_agent_routine`, `update_agent_routine`, `pause_agent_routine`, `resume_agent_routine`, `trigger_agent_routine`, `delete_agent_routine`, `list_agent_routine_runs`, `routine_browser_access_get`, `routine_browser_access_set`, `routine_trust_get`, `routine_trust_set`, `routine_trust_record_run`, `connector_triggers_list`, `connector_trigger_set`, `connector_trigger_delete`, `notifications::routine_open_ready`);
    - Claude projects import (`discover_claude_projects`, `import_claude_projects`);
    - memória e instruções/memória de pastas (`list_memories`, `create_memory`, `update_memory`, `delete_memory`, `set_folder_instructions`, `set_folder_memory_disabled`, `memory_settings`, `set_memory_enabled`);
    - computer use (`computer_use_status`, `set_computer_use_grant`, `computer_use_request_permissions`, `set_computer_use_permission_drag_bounds`, `computer_use_stop`, `computer_use_begin_run`, `computer_use_end_run`, `computer_use_approvals_pending`, `computer_use_approval_respond`).
  - Remover também `src-tauri/src/connectors/triggers.rs` e suas referências em `src-tauri/src/connectors/mod.rs` e `commands.rs` (preservando Google, Linear, GitHub, Notion e `connectors/approvals.rs`!).
  - Conferir `src/lib/tauri.ts` e remover os wrappers IPC dos comandos removidos.

### D3 — Preservação do Linear gerenciado dentro de `agent_mcp` e `gateway`
- **Descoberta arquitetural verificada no código:** O conector Linear (`ConnectorsSection` -> Linear OAuth) expõe suas ferramentas `mcp_linear_*` (via `https://mcp.linear.app/mcp`, `MANAGED_LINEAR_SERVER_ID = "builtin:linear"`) para clientes MCP externos através de `src-tauri/src/mcp_server/tools/gateway.rs` chamando `agent_mcp::AgentMcpSubsystem::{discover_external_linear, invoke_external_linear}` e `agent_mcp::retire_server_sessions(MANAGED_LINEAR_SERVER_ID)` (chamado em `connectors/mod.rs:1572, 2103`).
- **Decisão:** NÃO apagar o suporte ao Linear gerenciado em `agent_mcp.rs` / `gateway.rs`.
  - Em `gateway.rs`:
    - `external_inventory` passa a consultar **exclusivamente** `discover_external_linear(app)` (NÃO chama `refresh_registry_for_workspace` sobre a tabela `agent_mcp_servers`).
    - `call_external` despacha exclusivamente ferramentas do Linear gerenciado; qualquer outra ferramenta (inclusive de servidores antes salvos em `agent_mcp_servers`) falha como indisponível.
    - No caminho de turno vinculado (`discover` / `call`), manter apenas Linear gerenciado (sem servidores customizados da tabela `agent_mcp_servers`), ou se `agent_mcp` tiver comandos CRUD de servidores customizados, remover os 8 comandos Tauri IPC (`list/create/update/delete/test/connect/cancel/disconnect_agent_mcp_*`) e manter `agent_mcp` enxuto para o transporte/OAuth/custódia do Linear gerenciado.
  - Garantir por teste automatizado que linhas preexistentes em `agent_mcp_servers` NÃO aparecem em `tools/list` nem são invocáveis via `tools/call`, enquanto Linear gerenciado continua funcionando.

### D4 — Limpeza do servidor MCP local (`src-tauri/src/mcp_server/`)
- Remover de `src-tauri/src/mcp_server/tools/mod.rs` e `external.rs`:
  - `routines` (`routines.rs`, `routines_tests.rs`, helper `routine_tool_allowed` e checagens de rotina);
  - `memory` (`memory.rs`, `memory_tests.rs`) e `LIST_MEMORIES` / handler `list_memories` de `read.rs` (e remover campo `memory_enabled` / `memory_settings` se não houver outro leitor, mantendo `McpData` limpo);
  - `browser` (`browser.rs`, `browser_tests.rs`);
  - `computer_use` (`computer_use.rs`, `computer_use_tests.rs`);
  - as 7 ferramentas de skills (`list_skills`, `load_skill`, `list_skill_settings`, `read_skill`, `update_skill`, `enable_skill`, `disable_skill`) de `vault_skills.rs` / `external.rs`, **preservando `get_obsidian_vault`** em um módulo enxuto (ex.: `vault.rs` ou `vault_skills.rs` reduzido apenas a `get_obsidian_vault`, mantendo os testes de descoberta do cofre Obsidian!).
- Em `src-tauri/src/mcp_server/tools/projects.rs`:
  - Remover `instructions` e `memoryDisabled` dos schemas e payloads de `list_projects`, `get_project`, `create_project` e `update_project`, e remover `memoryCount` / queries à tabela `memories` de `get_project` e `delete_project` (ou manter exclusão de projeto sem quebrar se houver FK/tombstones — verificar se `memories` tem FK `ON DELETE` ou se a tabela permanece intacta; preservar linhas ou evitar erro de constraint!).
- Atualizar `clovy://guide` em `src-tauri/src/mcp_server/protocol.rs` para remover menções a `list_memories`, `routines`, `skills`, `browser`, `computer_use` e servidores MCP personalizados.
- Remover `AgentMcpDiagnostic` de `mcp_server/protocol.rs` apenas se não for usado pelo Linear gerenciado (se Linear usa `AgentMcpDiagnostic`, manter!).

### D5 — Preservação de banco SQLite e perfis legados
- **Regra inviolável:** NÃO modificar nem remover migrações em `src-tauri/src/db/migrations.rs` nem arquivos SQL em `src-tauri/migrations/`. NÃO criar migração `DROP TABLE` ou `DELETE` para `routines`, `routine_runs`, `memories`, `memory_tombstones`, `agent_mcp_servers`, `agent_skill_settings`, `agent_sessions`, `agent_runs`, `folders.instructions` ou `folders.memory_disabled`.
- Manter `src-tauri/src/identity_migration/` compilando e passando seus testes.
- Em `db/repositories.rs`: se `delete_folder` hoje interage com `memories` / `memory_tombstones`, manter a integridade referencial para que excluir uma pasta de projeto num banco antigo com memórias gravadas continue funcionando sem erro de FK!

### D6 — Remoção de `agent-browser`, `computer-use` e `agent-skills` do build, Cargo e CI
- **`scripts/prepare-local-transcriber.mjs` (armadilha crítica já identificada):**
  - Atualmente importa `computerUseBundleIdentifier` de `scripts/computer-use-dev.mjs`.
  - Criar um utilitário neutro (ex.: `scripts/dev-helper-identity.mjs` exportando `devHelperBundleIdentifier` / `devHelperWorktreeKey`) e atualizar `scripts/prepare-local-transcriber.mjs` (e mover/atualizar o teste unitário de `src/test/computer-use-dev.test.mjs` -> `src/test/dev-helper-identity.test.mjs`) antes de remover `scripts/computer-use-dev.mjs`.
- **Arquivos e diretórios a remover:**
  - `src-tauri/Cargo.toml`: remover `[[bin]] name = "clovy-computer-use-driver"` (e qualquer dependência exclusiva dele, se houver; conferir com `cargo clippy --all-targets --locked` e **NÃO** rodar `cargo update` desnecessário, mantendo `Cargo.lock` consistente se remover crates — se não remover crates do `Cargo.toml`, `Cargo.lock` só muda se o target bin exigir; rodar `cargo check --locked` para confirmar).
  - `src-tauri/build.rs`: remover `prepare_computer_use_driver()`, `verify_computer_use_engine()`, `verify_computer_use_driver_source()`, `sign_computer_use_driver()`, `ensure_agent_browser_resources()` e seus auxiliares exclusivos, preservando intactos o restante de `build.rs` (local transcriber, audio/video/dictation helpers, `clovy-mcp`, `tauri_build::build()`).
  - `src-tauri/tauri.conf.json`:
    - `build.beforeBuildCommand`: `"pnpm run build"`
    - `bundle.resources`: remover `"../resources/agent-browser"` e `"resources/agent-skills"` (remover chave `resources` vazia se não restar entrada).
  - `src-tauri/tauri.macos.conf.json`:
    - `build.beforeBuildCommand`: `"pnpm run local-transcriber:prepare -- --release && pnpm run build"`
    - `bundle.resources`: remover `"../.tauri-helper/Clovy Computer Use Driver.app"`, `"../resources/agent-browser"` e `"resources/agent-skills"`.
    - `bundle.macOS`: remover `"files"` (`Resources/native/agent-browser`).
  - `src-tauri/tauri.windows.conf.json`:
    - `bundle.resources`: remover `"../resources/agent-browser"`, `"resources/agent-skills"` e `"../.tauri-helper/computer-use"`.
  - `package.json`: remover scripts `browser:prepare`, `computer-use:prepare`, `computer-use:self-test`, `computer-use:self-test:live`; atualizar `test:rust` para `cargo test --manifest-path src-tauri/Cargo.toml --locked`.
  - `Makefile`: remover target `computer-use-prepare` e sua dependência em `tauri-lint` e `tauri-test`.
  - `scripts/tauri-before-dev.mjs`, `scripts/tauri-dev.mjs`, `scripts/tauri-build.mjs`: remover chamadas a `prepare-agent-browser.mjs` e `prepare-computer-use.mjs`, preservando `prepare-local-transcriber.mjs` (macOS) e `prepare-windows-mcp.mjs` + `windows-dev-runner` (Windows).
  - Remover arquivos obsoletos: `scripts/prepare-agent-browser.mjs`, `scripts/agent-browser/`, `scripts/prepare-computer-use.mjs`, `scripts/prepare-computer-use-helper.mjs`, `scripts/prepare-agent-desktop.mjs`, `scripts/computer-use-dev.mjs`, `scripts/computer-use-host-path.mjs`, `scripts/computer-use-self-test.mjs`, `scripts/computer-use-release-self-test.sh`, `src-tauri/agent-desktop-pin.json`, `src-tauri/computer-use-contract.json`, `src-tauri/computer-use-build-inputs.json`, `src-tauri/native/computer-use-fixture/`, `src-tauri/resources/agent-skills/`.
  - `.github/workflows/release.yml`: remover o passo `Setup pinned computer-use Rust targets` (toolchain Rust `1.89.0` que só existia por causa de `agent-desktop`!) e atualizar comentário de Node se obsoleto.
  - `.github/workflows/desktop.yml` e `.github/workflows/coverage.yml`: remover os passos `node scripts/prepare-computer-use.mjs`.

### D7 — Verificação de release macOS e Windows sem subsistemas removidos
- **`scripts/build-macos-release.sh`:**
  - Renomear/limpar variável `computer_use_target` -> `release_target="universal-apple-darwin"`.
  - Remover `pnpm browser:prepare`, `pnpm computer-use:prepare`, `./scripts/computer-use-release-self-test.sh` e `node scripts/prepare-agent-browser.mjs --release --check`.
  - Manter `pnpm local-transcriber:prepare -- --release`, `pnpm tauri build --bundles app,dmg --target "$release_target" ... -- --locked`, `codesign --verify --deep --strict --verbose=2 "$app"`, `node scripts/verify-macos-app-name.mjs "$app"`, notarização condicional e saída em `$out_dir/{Clovy_universal.dmg,Clovy.app.tar.gz,Clovy.app.tar.gz.sig}`.
  - Ampliar a guarda negativa em `$app/Contents/Resources` para falhar se encontrar `hermes`, `python.exe`, `python3`, `*agent-browser*`, `*computer-use*`, `*Computer Use*`, `*agent-desktop*` ou `agent-skills`.
- **`scripts/build-windows.ps1`:**
  - Remover chamadas a `prepare-agent-browser.mjs` e `prepare-computer-use.mjs`.
  - Manter `WINDOWS_CERTIFICATE_THUMBPRINT` (usado para assinar `clovy.exe`, `clovy-mcp.exe` e o instalador NSIS com Authenticode; atualizar mensagem de erro para refletir assinatura Authenticode do release Windows, sem citar Computer use), `prepare-windows-mcp.mjs`, `tauri-build.mjs`, assinatura do updater e chamada a `verify-windows-artifacts.ps1`.
- **`scripts/verify-windows-artifacts.ps1`:**
  - Remover exigências de `clovy-agent-browser.exe`, `chrome.exe`, `prepare-agent-browser.mjs --check`, `agent-desktop.exe`, `clovy-computer-use-driver.exe` e `agent-desktop-pin.json`.
  - Adicionar na varredura negativa (`foreach ($item in $items)`) rejeição explícita para `agent-browser`, `clovy-agent-browser*`, `agent-desktop*`, `clovy-computer-use-driver*`, `/native/agent-browser`, `/native/bin/computer-use` e `/native/agent-skills`.
  - Manter a verificação obrigatória de `clovy.exe`, `clovy-mcp.exe` + `clovy-mcp-manifest.json` (com `prepare-windows-mcp.mjs --check`), `clovy-dictation-helper.exe`, assinatura minisign `.sig` e Authenticode `Valid` + mesmo publisher em `$installer`, `$app` e `$relay`.
- Atualizar `src/test/build-macos-release.test.mjs`, `src/test/windows-powershell-env.test.mjs`, `src/test/tauri-dev-launcher.test.mjs` e demais testes de script/empacotamento para cobrir o novo contrato (incluindo falha se `agent-browser` / `computer-use` / `agent-skills` aparecerem).

### D8 — Traduções (`en` e `pt-BR`) e higiene de testes
- Limpar chaves i18n exclusivas dos módulos removidos (rotinas, sons de rotinas, memória, skills, servidores MCP personalizados, navegador embutido, computer use, importação de projetos do Claude, instruções/memória de projetos), mantendo todas as chaves usadas por `Hoje`, `Notas`, `Projetos` (pastas), `Ditado`, `Áudio`, `Modelos`, `MCP` e `Conectores`.
- Conferir que `src/test/i18n-app-locale.test.ts` e `src/test/i18n-settings-panels.test.tsx` passam sem chaves órfãs ou quebradas.
- Remover testes exclusivos dos recursos removidos (`routines-view.test.tsx`, `memory-settings-section.test.tsx`, `skills-settings-section.test.tsx`, `agent-mcp-servers.test.tsx`, `browser-use-control.test.tsx`, `computer-use-control.test.tsx`, `computer-use-approvals-tray.test.tsx`, `import-claude-projects-dialog.test.tsx`, `agent-browser-windows-signing.test.mjs`, `agent-desktop-artifact.test.mjs`, `computer-use-host-path.test.mjs`) e ampliar `retired-settings.test.tsx`, `connectors-section.test.tsx`, `project-settings-dialog` (se existir) e `mcp_server/tests.rs` com testes negativos provando que os recursos removidos não são exibidos, não são anunciados e falham com segurança quando invocados por destinos/catálogos antigos.

## Risks / Trade-offs

- **Risco 1 — Quebrar o conector Linear ao mexer em `agent_mcp.rs`:** mitigado por D3: preservar `MANAGED_LINEAR_SERVER_ID`, `discover_external_linear`, `invoke_external_linear` e `retire_server_sessions(MANAGED_LINEAR_SERVER_ID)`, testando especificamente o caminho do Linear gerenciado junto com a rejeição de servidores customizados em `agent_mcp_servers`.
- **Risco 2 — Quebrar o build de release Windows (que só roda no GitHub Actions `windows-2025`, não no Mac mini):** mitigado por inspeção estática completa de `build-windows.ps1`, `verify-windows-artifacts.ps1`, `tauri.windows.conf.json`, `scripts/tauri-build.mjs`, `release.yml`, testes Node dos scripts (`windows-powershell-env.test.mjs`, `windows-release-certificate.test.mjs`) e acompanhamento real do job `windows` no workflow `release` da tag `v0.1.22` (lembrando que o job `publish` só publica se macOS e Windows passarem!).
- **Risco 3 — Quebrar `prepare-local-transcriber.mjs` ao apagar `computer-use-dev.mjs`:** mitigado por D6 extraindo `scripts/dev-helper-identity.mjs` e validando `pnpm local-transcriber:self-test` no `Mac-mini-M1-Dev`.
- **Risco 4 — Regressão em bancos SQLite antigos ou `identity_migration`:** mitigado por D5 mantendo todas as migrações e tabelas legadas intactas e rodando `cargo test --locked` completo.
- **Risco 5 — `Cargo.lock` / dependências não utilizadas após remover `clovy-computer-use-driver` e módulos `browser`/`computer_use`:** se alguma crate em `src-tauri/Cargo.toml` ficar não utilizada mas sem warning de clippy, não mexer no `Cargo.lock` sem necessidade; se `clippy` ou `Cargo.toml` exigir limpeza de `[[bin]]` e dependências exclusivas, atualizar `Cargo.lock` de forma determinística e validar com `--locked`.

## Migration Plan

1. Executar as alterações em clone limpo no `Mac-mini-M1-Dev` (branch `feat/limpeza-20261216`, preservando os 19 arquivos staged de `deteccao-reuniao-windows` no MacBook).
2. Rodar suíte completa no `Mac-mini-M1-Dev` (`pnpm check`, `pnpm typecheck`, `pnpm test`, `cargo fmt --check`, `cargo clippy --all-targets --locked`, `cargo test --locked`, `pnpm build`, `pnpm local-transcriber:self-test`) e provas visuais no app de desenvolvimento (`Hoje`, `Projetos` + diálogo de configurações de projeto, `Configurações -> Geral`, `Configurações -> Plugins`, `Configurações -> MCP`, sidebar sem `Rotinas` e sem `Memória`).
3. Aceitar a entrega do worker, integrar na `main`, rodar `gitleaks git --staged --redact --no-banner`, arquivar ambas as changes (`limpar-painel-lateral-hoje` e `remover-recursos-obsoletos-agente`), elevar a versão para `0.1.22` nos 4 arquivos (`package.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, `src-tauri/tauri.conf.json`), publicar a tag `v0.1.22` e validar o workflow `release` completo (macOS universal + Windows NSIS + `latest.json`).
4. Sincronizar Notion Brain (`/sync`) e executar `/cleanup` no Mac mini e no MacBook.
