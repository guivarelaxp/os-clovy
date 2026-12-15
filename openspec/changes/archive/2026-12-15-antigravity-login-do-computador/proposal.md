# Proposal

## Why

O Clovy roda o Antigravity com uma pasta de usuário própria (`<dados do app>/runtime-profiles/agy/home`), trocando `HOME` e as pastas de configuração só para esse CLI. Por isso o login que a pessoa já fez no computador não vale dentro do app, e as Configurações pedem um segundo login pelo botão "Autenticar no Clovy". Claude Code e Codex usam o login do computador sem nada disso. Em 15/12/2026 o dono pediu que o Antigravity funcione do mesmo jeito. O requisito canônico "Catálogo de provedores CLI detectados" já exige preservar o `HOME` real nas execuções; o código do Antigravity é a exceção.

Conferido no MacBook em 15/12/2026: `agy` 1.5.31 com o `HOME` real lista os modelos sem pedir login, e a pasta de perfil criada pelo Clovy está vazia.

## What Changes

- O Antigravity passa a rodar com o mesmo ambiente de usuário dos outros CLIs: `HOME`, pastas de configuração e, no Windows, `USERPROFILE` e `APPDATA` reais. Teste do provedor, notas, atividade e chat usam o login que já existe no computador.
- **BREAKING** Sai o botão "Autenticar no Clovy" das Configurações, com o comando `llm_open_agy_login` e o terminal aberto pelo app. Sem login no computador, a mensagem manda entrar pelo próprio Antigravity e testar de novo.
- A conexão temporária com as ferramentas do Clovy continua gravada só no diretório de execução do app. Nenhum arquivo de configuração pessoal do Antigravity é criado ou alterado pelo Clovy.
- Conversas do chat iniciadas no perfil próprio não são retomadas: a mensagem seguinte abre uma conversa nova do Antigravity com o histórico reenviado, pelo mecanismo que já existe.
- A pasta de perfil antiga deixa de ser lida e escrita. Ela não é migrada nem apagada nesta entrega.

Esta change substitui `antigravity-paridade-completa`, encerrada por decisão do dono na mesma data. Do plano antigo já estão no código o transporte temporário das ferramentas, o leitor de eventos do Antigravity e a proteção de retomada. Deixam de estar planejados: a qualificação do perfil privado com extensões pessoais ligadas, a identidade única de ferramentas entre os três motores, o Antigravity em rotinas e o aceite de paridade completa. Rotinas continuam sem oferecer o Antigravity.

## Capabilities

### New Capabilities

Nenhuma.

### Modified Capabilities

- `llm-providers`: o requisito do teste automático de Atividade é substituído por outro com o mesmo comportamento, sem "Autenticar no Clovy" nem perfil do Clovy, e entram três requisitos novos: login do computador, configuração pessoal intacta e perfil antigo preservado.

## Impact

Rust em `src-tauri/src/llm/` (`agy.rs`, `agy_login.rs`, `agy_private.rs`, `detect.rs`, `mod.rs`, `commands.rs`) e `src-tauri/src/chat_engine/` (`turn.rs`, `mod.rs`), registro em `src-tauri/src/lib.rs`; frontend em `src/lib/llm-providers.ts`, `src/components/settings/LlmProvidersSection.tsx` e mensagens em `src/i18n/messages/`; testes dos dois lados; `docs/llm-providers.md`, `AGENTS.md`, ADR-0063 e `docs/qa/agent-runtime-backlog.md`. macOS e Windows. Quem autenticou pelo botão antigo e não tem login no computador precisa entrar uma vez pelo Antigravity. Sem dependência nova.
