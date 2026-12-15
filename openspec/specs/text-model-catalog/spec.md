# text-model-catalog Specification

## Purpose
Define de onde vem a lista de modelos de texto que o Clovy oferece nos seletores de modelo, quando ela é atualizada e o que o seletor informa sobre onde o modelo é usado.

## Requirements

### Requirement: Catálogo de texto do OpenRouter
A lista de modelos de texto SHALL vir de `GET https://openrouter.ai/api/v1/models`, com a chave OpenRouter do usuário quando salva. Todo modelo cuja saída inclui texto MUST aparecer selecionável com nome, contexto e preço, sem exigir suporte a ferramentas. Nenhuma outra fonte remota MUST ser consultada.

#### Scenario: Catálogo carregado
- **WHEN** o OpenRouter devolve três modelos de texto, um deles sem `tools` em `supported_parameters`
- **THEN** o seletor "Modelo de texto" mostra os três
- Test: unit (Rust) — servidor HTTP falso no lugar do OpenRouter; mapeamento de `context_length`, `pricing`, `supported_parameters` e `architecture`; component — os três selecionáveis

#### Scenario: Falha do catálogo
- **WHEN** o OpenRouter responde 500 ou não responde em 10 s
- **THEN** o seletor mostra o modelo salvo, um aviso de que a lista não carregou e a ação de tentar de novo
- Test: unit (Rust) — servidor falso com 500; component — aviso e nova tentativa

### Requirement: Recarga ao mudar a chave
Salvar ou remover a chave OpenRouter SHALL recarregar a lista de modelos de texto nos seletores abertos, sem reiniciar o app.

#### Scenario: Salvar a chave
- **WHEN** o usuário salva uma chave OpenRouter válida com as Configurações abertas
- **THEN** o seletor "Modelo de texto" carrega a lista de novo sem fechar as Configurações
- Test: component — `listProviderModels("generation")` chamado de novo após salvar e após remover

### Requirement: Escolha do modelo sem efeito no chat
Escolher um modelo de texto SHALL gravar só esse modelo e MUST NOT mudar o motor do chat nem o motor de nenhum outro uso.

#### Scenario: Chat no Claude Code
- **WHEN** o chat está no CLI `claude` e o usuário escolhe `anthropic/claude-sonnet-4.5` como modelo de texto
- **THEN** o chat continua no `claude` após salvar e após reiniciar
- Test: unit (Rust) — `set_provider_model` com `llm_usage.chat = cli:claude`

### Requirement: Uso do modelo informado no seletor
A descrição do seletor "Modelo de texto" SHALL dizer que o modelo gera as notas quando o motor de Notas é OpenRouter. Quando o motor de Notas é outro, a descrição MUST dizer qual motor gera as notas.

#### Scenario: Notas no Claude Code
- **WHEN** o motor de Notas é o CLI `claude`
- **THEN** a descrição informa que as notas são geradas pelo Claude Code e não por esse modelo
- Test: component — descrição para motor de Notas OpenRouter e CLI, em en e pt-BR

### Requirement: Nomes de modelo legíveis no seletor das Configurações
Nas Configurações, a lista do seletor de modelo SHALL mostrar o nome completo de cada modelo, quebrando a linha quando o nome não couber, e MUST NOT cortar nomes da lista com reticências. O botão do seletor SHALL usar a largura livre da linha antes de cortar o nome do modelo escolhido e, quando cortar, MUST oferecer o nome completo ao passar o ponteiro e no rótulo lido por leitores de tela.

#### Scenario: Variantes com nomes parecidos
- **WHEN** o catálogo tem modelos cujos nomes só diferem no final e o usuário abre a lista nas Configurações
- **THEN** cada linha mostra o nome inteiro, em uma ou mais linhas, e as variantes se distinguem pelo texto
- Test: unit (frontend) — `src/test/settings-model-picker.test.tsx` com dois nomes longos que só diferem no fim; visual — captura no app com a busca "deepse".

#### Scenario: Nome maior que o botão
- **WHEN** o nome do modelo escolhido não cabe no botão mesmo com a largura livre da linha
- **THEN** o botão corta o texto, e o nome completo aparece ao passar o ponteiro e no rótulo acessível do botão
- Test: unit (frontend) — nome acessível do botão contém o nome completo do modelo.

### Requirement: Lista do seletor de modelo com rolagem própria
Nas Configurações, a lista do seletor de modelo SHALL ter altura limitada ao espaço visível da janela e rolar dentro de si mesma, com a busca e o filtro "Privado" sempre visíveis. Abrir a lista MUST NOT aumentar a rolagem da página de Configurações nem deixar parte da lista fora da janela.

#### Scenario: Catálogo maior que a janela
- **WHEN** a lista tem mais modelos do que cabem na altura da janela
- **THEN** só a lista rola, a busca e o filtro "Privado" continuam visíveis e a altura da página de Configurações não muda
- Test: unit (frontend) — altura máxima calculada a partir da posição do botão e da altura da janela; visual — captura com a lista completa aberta.

#### Scenario: Pouco espaço abaixo do botão
- **WHEN** o seletor está perto da borda inferior da janela e há mais espaço acima do que abaixo
- **THEN** a lista abre para cima, inteira dentro da janela
- Test: unit (frontend) — cálculo do lado e da altura com pouco espaço abaixo e com a janela na altura mínima.
