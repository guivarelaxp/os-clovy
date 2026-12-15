# Design

## Context

`src-tauri/src/llm/agy.rs` monta para o Antigravity um perfil do app:

- `HostContext::profile()` cria `<dados do app>/runtime-profiles/agy/home` e define `HOME`, `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` e `XDG_RUNTIME_DIR` apontando para dentro dela. No Windows também `USERPROFILE`, `HOMEDRIVE`, `HOMEPATH`, `APPDATA` e `LOCALAPPDATA`.
- `Execution::environment()` reduz o ambiente a uma lista curta (`PATH`, pastas temporárias, idioma, terminal) e aplica as variáveis do perfil por cima.
- O identificador `agy-profile-v1:<sha256>` desse perfil é gravado em cada execução de chat como `cliProfileId`. `chat_engine/turn.rs` só retoma a conversa do CLI quando o identificador gravado é igual ao atual.
- `install_mcp` grava a conexão temporária em `.agents/mcp_config.json` dentro do diretório de execução do app, com recibo, e `finish` a remove. O diretório de execução fica sob `runtime-profiles/agy/` e é cercado por uma raiz Git vazia do app.
- `llm_open_agy_login` (`llm/commands.rs`, `llm/agy_login.rs`) abre um terminal com o CLI nesse perfil. O frontend o chama por `openAntigravityLogin` no botão "Autenticar no Clovy" de `LlmProvidersSection.tsx`.

Os outros CLIs recebem `shell_env::cli_environment(...)`: o ambiente do shell de login sem as credenciais do Clovy.

Divergência já existente, fora desta change: o requisito canônico "Execução isolada de CLIs em geração pontual" ainda lista `agy` e `codex` como recusados para notas e atividade, enquanto o código os aceita no modo de menor privilégio (`CliKind::one_shot_allowed`) e o requisito do teste automático de Atividade cita o Antigravity. Esta change não mexe nisso.

## Goals / Non-Goals

**Goals:** o login do computador vale no Clovy; nenhuma autenticação própria; nenhuma escrita na configuração pessoal do Antigravity; quem atualiza não perde nada do que já existe em disco.

**Non-Goals:** Antigravity em rotinas; o restante do plano `antigravity-paridade-completa`; mudar as flags de execução, o modo de segurança ou o broker de aprovação; migrar ou apagar a pasta de perfil antiga; mudar Claude Code, Codex ou os outros CLIs.

## Decisions

### D1. Mesmo ambiente dos outros CLIs

As execuções do Antigravity recebem `shell_env::cli_environment(...)`, sem a lista curta e sem variáveis de perfil. Somem de `agy.rs` a criação da subpasta `home`, as variáveis `HOME`/`XDG_*` e os equivalentes do Windows. Vale para as quatro rotas: versão (`llm/detect.rs`), teste e geração pontual (`llm/mod.rs`) e chat (`chat_engine/turn.rs`).

Alternativas descartadas: copiar ou ligar as credenciais do computador para dentro do perfil do app (duplica segredo e quebra quando o CLI renova o token); manter o perfil e só trocar o texto do botão (não resolve o pedido).

Consequência aceita: variáveis do shell do usuário que o Antigravity leia, como chave de API, passam a valer, como já acontece com os outros CLIs e com o `agy` no terminal.

### D2. Sem autenticação no app

Removidos: comando `llm_open_agy_login` e seu registro em `lib.rs`, módulo `llm/agy_login.rs` e seus testes, função `openAntigravityLogin`, o bloco do botão e seus estados em `LlmProvidersSection.tsx`, e as chaves `settingsPanels.llm.agyLogin`, `agyLoginOpening`, `agyLoginDescription` e `agyLoginError` nos dois idiomas. A chave `lib.errors.llm.agyAuthenticationRequired` fica, com texto novo: entrar pelo Antigravity no computador (por exemplo `agy login` no terminal) e testar de novo. O reconhecimento do erro de autenticação pelo texto do CLI continua igual.

### D3. Diretório de execução e conexão temporária continuam do app

O diretório de execução, a raiz Git vazia, o recibo e a limpeza da conexão em `.agents/mcp_config.json` não mudam, e continuam sob `<dados do app>/runtime-profiles/agy/`. O Clovy não chama `agy mcp` nem grava em `~/.gemini`, `~/.antigravity` ou `~/.agents`. As configurações transitórias por chamada (`--settings` com permissões, `--sandbox`, `--disable-slash-commands`) continuam como estão.

### D4. Identificador novo para não retomar conversa do perfil antigo

O `cliProfileId` passa a ter outro prefixo (`agy-host-v1:`), calculado sobre a pasta de dados do app e o `HOME` real. Execuções gravadas com `agy-profile-v1:` deixam de coincidir, e a regra existente em `turn.rs` abre uma conversa nova com o histórico reenviado. Nenhuma migração de conversa.

### D5. Pasta de perfil antiga fica intocada

`runtime-profiles/agy/home` não é lida, validada, migrada nem apagada. As verificações de `agy.rs` que hoje recusam a execução quando essa pasta tem formato inesperado saem junto, para que uma pasta antiga nunca bloqueie o uso. Apagar a pasta depende de autorização do dono; no MacBook dele ela está vazia.

### D6. Extensões pessoais do Antigravity

Com o `HOME` real, o CLI passa a enxergar o que o usuário configurou globalmente (servidores MCP, hooks, habilidades), como já acontece com Claude Code e Codex. A geração pontual segue em diretório vazio, com ferramentas e MCP negados pelas configurações transitórias. A prova nativa registra o que carrega e o que as configurações transitórias de fato desligam, e isso vai para `docs/llm-providers.md`. Se a medição mostrar ferramenta pessoal agindo numa geração pontual sem pedido, o trabalho para e o caso volta ao dono antes de integrar.

### D7. Histórico do Antigravity

As conversas do CLI passam a ficar na pasta de usuário, junto das que o usuário cria no terminal. A prova nativa registra se as chamadas de geração pontual aparecem no histórico do Antigravity e se a ingestão de sessões do Clovy as ignora pelo marcador de autoria. Aparecer no histórico do CLI é aceito, igual aos outros motores; reaparecer no Clovy como sessão do usuário é defeito e bloqueia.

## Risks / Trade-offs

- [Quem autenticou pelo botão antigo e não tem login no computador perde o acesso] → a mensagem de erro diz como entrar; um login resolve.
- [Hook ou MCP pessoal interferindo numa execução do Clovy] → D6 mede e documenta; a geração pontual continua com ferramentas negadas.
- [Geração pontual poluindo o histórico do Antigravity] → D7 mede; reaparição no Clovy bloqueia.
- [Windows sem prova nativa enquanto a VM de teste estiver fora] → cobertura por testes de unidade da montagem do ambiente; o relato declara a falta da prova nativa.
- [Código de isolamento sem uso depois da mudança] → remover o que ficar sem chamador em `agy.rs`, `agy_private.rs` e nos testes de perfil, mantendo o que protege o diretório de execução.

## Migration Plan

Sem migração de dados. Na primeira abertura depois de atualizar, o Antigravity usa o login do computador. Voltar atrás é reverter o commit; a pasta de perfil antiga continua no lugar, com o que tinha.

## Open Questions

- Apagar `runtime-profiles/agy/home` das instalações existentes numa versão futura: decisão do dono, fora desta change.
