# Proposal

## Why

No seletor de modelo das Configurações, a lista tem largura fixa de 232 px e o botão aceita no máximo 240 px. Modelos com nomes longos e parecidos, como as variantes do DeepSeek V4, aparecem com o mesmo texto cortado e não dá para saber qual é qual. A lista também não tem limite de altura: com dezenas de modelos ela cresce até o fim e estica a rolagem da página inteira.

## What Changes

- A lista do seletor nas Configurações fica mais larga e mostra o nome inteiro de cada modelo, quebrando a linha quando não couber.
- O botão do seletor usa a largura livre da linha antes de cortar o nome. Quando ainda assim cortar, o nome completo fica disponível ao passar o ponteiro e para leitores de tela.
- A lista ganha altura limitada ao espaço visível da janela e rolagem própria. A busca e o filtro "Privado" ficam fixos no topo, e abrir a lista deixa de aumentar a rolagem da página.
- Perto do rodapé da janela, a lista abre para o lado que tiver espaço, sem ficar cortada.
- O seletor usado fora das Configurações mantém o tamanho e o comportamento atuais.

## Capabilities

### New Capabilities

Nenhuma.

### Modified Capabilities

- `text-model-catalog`: novo requisito de legibilidade e rolagem própria do seletor de modelo nas Configurações.

## Impact

Só frontend. Afeta `src/styles/app.css` (`.settings-model-popover`, `.model-summary-button`), a linha de modelo em `src/components/settings/AppSettings.tsx` e, se necessário para a medição, `src/components/settings/ModelPickerPopover.tsx`. Acrescenta um teste em `src/test/`. Não muda catálogo, provedores, IPC nem o seletor do compositor. Verificação visual no app de desenvolvimento, no Mac mini.
