# Spec Delta

## REMOVED Requirements

### Requirement: Teste automático ao escolher provedor de Atividade
**Reason**: o texto e um dos cenários mandam "Autenticar no Clovy" e falam do perfil do Clovy, que deixam de existir. O CLI não permite trocar o nome de um cenário por modificação, então o requisito sai e volta com o texto corrigido.
**Migration**: o comportamento do teste automático continua no requisito "Teste automático ao escolher CLI para Atividade", abaixo. Só muda a orientação dada quando falta login.

## ADDED Requirements

### Requirement: Teste automático ao escolher CLI para Atividade
Ao escolher para Atividade uma CLI instalada, com modo one-shot e sem nível de saída estruturada medido, o app SHALL rodar o teste do provedor antes de recusar a escolha e SHALL aplicá-la se o nível medido suportar JSON schema. Falhas MUST ser explicadas pela causa real: login ausente manda entrar pelo próprio CLI no computador e testar de novo; cota ou prazo esgotado têm mensagem própria; só o nível insuficiente mostra a mensagem de JSON schema.

#### Scenario: Antigravity autenticado sem teste anterior
- **WHEN** o usuário escolhe Antigravity em Atividade, o Antigravity já está autenticado no computador e não há nível medido
- **THEN** o app mostra que está testando, grava o nível medido e aplica a escolha, sem pedir login dentro do Clovy
- Test: unit (frontend) — seção de provedores com teste bem-sucedido do `agy`; integration (Rust) — CLI falso que só responde quando recebe o `HOME` do usuário.

#### Scenario: Antigravity sem login no computador
- **WHEN** o teste automático falha por falta de autenticação
- **THEN** a escolha não é aplicada e a mensagem manda entrar pelo Antigravity no computador e testar de novo, sem falar de JSON schema e sem oferecer login dentro do Clovy
- Test: unit (frontend) — erro de autenticação do `agy` mostra a mensagem nova e nenhum botão de autenticação.

### Requirement: Antigravity usa o login do computador
Toda execução do Antigravity pelo Clovy (detecção de versão, teste do provedor, geração pontual e chat) SHALL receber o mesmo ambiente de usuário entregue aos outros CLIs, com `HOME` e pastas de configuração reais e, no Windows, `USERPROFILE`, `APPDATA` e `LOCALAPPDATA` reais. As Configurações MUST NOT oferecer ação de autenticação do Antigravity dentro do Clovy, e o app MUST NOT expor comando que abra login do Antigravity.

#### Scenario: Antigravity já autenticado no computador
- **WHEN** o usuário tem o Antigravity autenticado no computador e clica "Testar" em Configurações > Modelos, sem nunca ter autenticado pelo Clovy
- **THEN** o teste passa e nenhuma tela, botão ou terminal de login é aberto pelo Clovy
- Test: integration (Rust) — CLI falso que grava o ambiente recebido; confere `HOME` e variáveis de configuração iguais às do ambiente de login, nas rotas de versão, teste, geração pontual e chat.

#### Scenario: Configurações sem autenticação própria
- **WHEN** o usuário abre a lista de CLIs com o Antigravity instalado
- **THEN** a linha do Antigravity mostra as mesmas ações dos outros CLIs, sem "Autenticar no Clovy"
- Test: unit (frontend) — a seção não renderiza a ação nem chama `llm_open_agy_login`; unit (Rust) — o comando não está registrado.

#### Scenario: Windows
- **WHEN** o Clovy executa o Antigravity no Windows
- **THEN** o processo recebe `USERPROFILE`, `APPDATA` e `LOCALAPPDATA` do usuário, sem redirecionamento para pasta do app
- Test: unit (Rust) — montagem do ambiente com mapa de variáveis do Windows, sem depender do sistema em que o teste roda.

### Requirement: Configuração pessoal do Antigravity intacta
A conexão temporária do Antigravity com as ferramentas do Clovy SHALL ficar somente no diretório de execução do app e ser removida ao fim do turno. O Clovy MUST NOT criar nem alterar arquivo de configuração na pasta de usuário do Antigravity.

#### Scenario: Turno com ferramentas do Clovy
- **WHEN** um turno de chat com Antigravity usa as ferramentas do Clovy e termina, com sucesso, erro ou cancelamento
- **THEN** a conexão temporária existiu só no diretório de execução do app e foi removida, e nenhum arquivo foi criado ou alterado pelo Clovy na pasta de usuário
- Test: integration (Rust) — `HOME` temporário com arquivos sentinela e CLI falso; compara a árvore do `HOME` antes e depois nos três desfechos.

### Requirement: Perfil antigo do Antigravity preservado e sem retomada
Uma pasta de perfil do Antigravity criada pelo Clovy em versão anterior MUST NOT ser lida, migrada, alterada nem apagada, e uma conversa iniciada nela MUST NOT ser retomada.

#### Scenario: Atualização vinda do perfil próprio
- **WHEN** o app atualizado abre num computador que tem a pasta de perfil antiga e uma conversa de chat iniciada nela
- **THEN** a pasta antiga fica como estava, e a mensagem seguinte dessa conversa abre uma conversa nova do Antigravity com o histórico reenviado, sem passar o identificador antigo ao CLI
- Test: integration (Rust) — pasta antiga com sentinelas e execução gravada com identificador do perfil antigo; confere sentinelas intactas e ausência de `--conversation` na chamada.
