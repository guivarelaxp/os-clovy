# Tasks

Pedido do dono em 15/12/2026: o Antigravity usa o login do computador, como Claude Code e Codex. Testes do app macOS só no Mac-mini-M1-Dev, com identidade de desenvolvimento própria (`CLOVY_DEV_APP_IDENTIFIER`). Não copiar, ler nem exibir credenciais; não autenticar o Antigravity por conta própria; não gravar na pasta de usuário do Antigravity; não tocar em `runtime-profiles/agy/home` de nenhuma instalação. Cargo com `jobs = 2` e `sccache`. Interface segue `~/.agents/skills/impeccable/SKILL.md`. Ler `proposal.md`, `design.md` e o delta antes de executar.

## 1. Ambiente do processo

- [ ] 1.1 Escrever primeiro os testes do ambiente entregue ao Antigravity (CLI falso que grava o que recebe) nas rotas de versão, teste, geração pontual e chat, e o teste de unidade com mapa de variáveis do Windows. Depois aplicar D1 em `src-tauri/src/llm/agy.rs`, `llm/detect.rs`, `llm/mod.rs` e `chat_engine/turn.rs`. Verificar: `HOME`, `XDG_*`, `USERPROFILE`, `APPDATA` e `LOCALAPPDATA` chegam iguais aos do ambiente de login; nenhuma credencial do Clovy chega ao processo.
- [ ] 1.2 Aplicar D4 e D5: identificador `agy-host-v1:`, fim da criação e da validação da subpasta `home`. Verificar: testes de integração do cenário "Atualização vinda do perfil próprio" (sentinelas intactas, sem `--conversation` para execução antiga) e retomada normal entre dois turnos novos.
- [ ] 1.3 Cobrir o cenário "Turno com ferramentas do Clovy" com `HOME` temporário e sentinelas, nos desfechos de sucesso, erro e cancelamento. Verificar: árvore do `HOME` idêntica antes e depois; conexão temporária presente só no diretório de execução do app e removida ao fim.
- [ ] 1.4 Remover o código de perfil que ficou sem chamador em `agy.rs`, `agy_private.rs` e nos testes de perfil, mantendo a proteção do diretório de execução. Verificar: `cargo clippy --all-targets` sem código morto e testes do módulo `llm::agy` passando.

## 2. Autenticação fora do app

- [ ] 2.1 Remover `llm_open_agy_login`, seu registro em `src-tauri/src/lib.rs` e `src-tauri/src/llm/agy_login.rs` com os testes. Verificar: busca por `llm_open_agy_login` e `agy_login` sem resultado em `src-tauri/src` e `src/`.
- [ ] 2.2 Atualizar primeiro `src/test/llm-providers-section.test.tsx` e depois remover `openAntigravityLogin`, o botão e seus estados de `LlmProvidersSection.tsx` e as quatro chaves `settingsPanels.llm.agyLogin*` nos dois idiomas; trocar o texto de `lib.errors.llm.agyAuthenticationRequired` conforme D2. Verificar: testes cobrindo a ausência da ação e a mensagem nova em português e inglês; `pnpm check` e `pnpm typecheck` limpos.

## 3. Documentação e plano antigo

- [ ] 3.1 Atualizar `docs/llm-providers.md` (tabela de módulos, linha do `agy` na geração pontual, "Antigravity execution context", continuidade e a seção "Antigravity authentication in Clovy", que sai), o bloco "Managed Antigravity context" do `AGENTS.md` do projeto, a menção em `docs/adr/0063-cli-turns-get-write-tools-through-an-approval-broker.md` com nota datada e o link de `docs/qa/agent-runtime-backlog.md`. Verificar: busca por `antigravity-paridade-completa`, "Autenticar no Clovy" e "Authenticate in Clovy" sem resultado fora de `openspec/changes/archive/` e desta change.

## 4. Verificação e integração

- [ ] 4.1 Rodar `cargo fmt --check`, `cargo clippy --all-targets`, os testes Rust de `llm` e `chat_engine`, `pnpm check`, `pnpm typecheck` e os testes de frontend da seção de provedores. Verificar: zero falhas.
- [ ] 4.2 Prova nativa no Mac mini. Conferir antes, sem imprimir segredo, se o `agy` está instalado e autenticado na máquina; se não estiver, parar e devolver ao orquestrador. Com build de desenvolvimento em identidade própria: abrir Configurações > Modelos, capturar a linha do Antigravity, clicar "Testar", escolher Antigravity em Atividade, mandar uma mensagem de chat que use uma ferramenta do Clovy e uma segunda mensagem na mesma conversa. Listar os arquivos de configuração da pasta de usuário do Antigravity antes e depois. Registrar as medições de D6 e D7. Verificar: `.tmp/verify/antigravity-login-do-computador/prova.md` com capturas, resultado do teste, as duas respostas, a comparação da pasta de usuário e as medições, sem conteúdo de credencial.
- [ ] 4.3 Conferir `gitleaks git --staged --redact --no-banner` e integrar na `main` somente os arquivos desta change, sem `--force`. Verificar: commit na `main` e relato ao dono declarando o Windows sem prova nativa, se a VM continuar indisponível.

## Workflow follow-up

- Arquivar esta change pelo CLI depois do aceite, rodar a sincronização e a limpeza dos checkouts usados.
- Publicação autorizada pelo dono em 15/12/2026, numa versão única com as quatro changes do dia, depois de todas integradas e verificadas. Apagar a pasta de perfil antiga continua dependendo de autorização do dono.
