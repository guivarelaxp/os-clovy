# Spec Delta

## ADDED Requirements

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
