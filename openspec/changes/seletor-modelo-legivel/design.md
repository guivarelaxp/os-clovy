# Design

## Context

O seletor das Configurações é a linha de modelo de `AppSettings.tsx` (uso em `AppSettings.tsx:2685`), que abre `ModelPickerPopover` com `mode="generation"` e a classe extra `settings-model-popover`. Nesse modo o popover desenha direto a lista do catálogo: busca, filtro "Privado" e `.agent-composer-model-list-wrap` > `.agent-composer-model-list`.

Estado observado em `src/styles/app.css`:

- `.agent-composer-model-popover` (linha 732) tem `width: 232px`. A classe é compartilhada com o seletor do compositor.
- `.agent-composer-model-row-name` (linha 849) usa `white-space: nowrap` com reticências.
- `.settings-model-popover` (linha 10795) só reposiciona (`top`, `right`, `bottom`). Não define largura nem altura.
- `.agent-composer-model-list` já tem `overflow-y: auto` e `min-height: 0`, mas o popover das Configurações não tem teto de altura. Sem teto, os filhos flexíveis nunca encolhem e a lista cresce inteira.
- `.model-summary-button` (linha 10747) tem `max-width: 240px` dentro de `.settings-model-control`, que tem `width: min(380px, 44vw)`.
- O rótulo acessível do botão usa só o tipo do modelo, sem o nome do modelo escolhido.

## Goals / Non-Goals

**Goals:** nome inteiro na lista, botão com a largura livre da linha, lista contida na janela com rolagem própria.

**Non-Goals:** mudar o seletor do compositor ou o diálogo `ModelPickerDialog`; mudar busca, filtro, ordenação, cartão de detalhes ou o catálogo; redesenhar a linha de modelo.

## Decisions

### D1. Tudo restrito à variante das Configurações

As regras novas ficam sob `.settings-model-popover` e na linha de modelo das Configurações. As classes base `agent-composer-model-*` não mudam. Alternativa descartada: alargar a classe base, que mudaria o seletor do compositor sem pedido.

### D2. Lista mais larga com nome em mais de uma linha

Largura `min(420px, calc(100vw - 48px))`, ancorada à direita do botão como hoje. Dentro dessa variante o nome usa quebra de linha normal com `overflow-wrap: anywhere`, e a linha alinha logo, texto e selo pelo topo. Alternativa descartada: só alargar e manter as reticências, porque nomes de provedores agregados passam de qualquer largura fixa razoável.

### D3. Altura e lado medidos ao abrir

Uma função pura recebe o retângulo do botão e a altura da janela e devolve o lado (`bottom` ou `top`) e a altura máxima. Regra: usar o espaço abaixo do botão menos uma margem de 16 px; se esse espaço for menor que 240 px e o de cima for maior, abrir para cima com o espaço de cima; teto de 480 px. A linha de modelo aplica o resultado como variável CSS e atributo `data-side` no popover, e recalcula em `resize` e na rolagem do painel das Configurações enquanto a lista estiver aberta. O popover vira coluna flexível com esse teto, e o mecanismo de rolagem que já existe passa a funcionar.

Alternativa descartada: teto fixo só em CSS (`max-height: min(60vh, 420px)`). O popover é absoluto dentro de um painel que rola, então perto do rodapé ele continuaria aumentando a área rolável.

Depois de aplicar a altura, chamar a atualização das faixas de esmaecimento (`fade.update`) para a borda inferior aparecer já na abertura.

### D4. Botão com a largura da coluna

`max-width` do botão passa a `100%` da coluna de controle. As reticências continuam como último recurso. O rótulo acessível passa a incluir o nome do modelo escolhido. O cartão que já aparece ao passar o ponteiro continua sendo a forma visual de ler o nome completo.

## Risks / Trade-offs

- [Cartão de detalhes posicionado ao lado do popover] → com a lista mais larga, conferir na verificação visual que o cartão continua dentro da janela nos dois lados.
- [Lista aberta para cima] → as animações de entrada assumem abertura para baixo; ajustar a origem pela variante `data-side`, sem animação nova.
- [Regressão no seletor do compositor] → nenhuma regra base muda; a verificação visual inclui uma captura desse seletor.
