# Tasks

Pedido do dono em 15/12/2026, a partir de duas capturas do seletor "Modelo de texto". Interface: seguir `/impeccable` do desenho à revisão. Testes do app macOS só no Mac-mini-M1-Dev. Ler `proposal.md`, `design.md` e o delta antes de executar.

## 1. Lista do seletor nas Configurações

- [x] 1.1 Criar `src/test/settings-model-picker.test.tsx` cobrindo a linha de modelo das Configurações: com dois nomes longos que só diferem no fim, cada opção da lista expõe o nome inteiro e o popover recebe a classe `settings-model-popover`. Em `src/styles/app.css`, sob `.settings-model-popover`, aplicar a largura e a quebra de linha de D2 sem tocar nas classes base. Verificar: o teste novo falha antes e passa depois; `src/test/model-picker-dialog.test.tsx` continua passando.
- [x] 1.2 Implementar a função pura de D3 (lado e altura máxima a partir do retângulo do botão e da altura da janela) com testes de unidade para três casos: espaço folgado abaixo, pouco espaço abaixo com mais espaço acima, e janela na altura mínima. Aplicar o resultado na linha de modelo de `src/components/settings/AppSettings.tsx`, recalculando em `resize` e na rolagem do painel enquanto a lista estiver aberta, e atualizar as faixas de esmaecimento depois de aplicar a altura. Verificar: testes de unidade passando e, no teste da linha, a variável de altura e o `data-side` presentes no popover aberto.
- [x] 1.3 Botão do seletor conforme D4: `max-width` de 100% da coluna e nome do modelo no rótulo acessível, nos dois idiomas. Verificar: teste de unidade confere que o nome acessível do botão contém o nome completo do modelo.

## 2. Verificação e integração

- [x] 2.1 Rodar `pnpm check`, `pnpm typecheck` e os testes afetados (`pnpm test src/test/settings-model-picker.test.tsx src/test/model-picker-dialog.test.tsx`). Verificar: zero falhas reais, julgando pela contagem de falhas.
- [x] 2.2 Verificação visual no app de desenvolvimento, no Mac mini, nos temas claro e escuro, guardando as capturas em `.tmp/verify/seletor-modelo-legivel/`: lista aberta com a busca "deepse" e todas as variantes legíveis; lista completa sem busca rolando por dentro com busca e "Privado" fixos; janela na altura mínima; seletor perto do rodapé abrindo para cima; cartão de detalhes dentro da janela; seletor do compositor igual ao de antes. Verificar: cada captura atende ao cenário correspondente do delta.
- [x] 2.3 Conferir `gitleaks git --staged --redact --no-banner` e integrar na `main` somente os arquivos desta change, sem `--force`. Verificar: commit na `main` contendo só o frontend, o teste e esta change.

## Workflow follow-up

- Arquivar esta change pelo CLI depois do aceite, rodar a sincronização e a limpeza dos checkouts usados.
- Publicação autorizada pelo dono em 15/12/2026, numa versão única com as quatro changes do dia, depois de todas integradas e verificadas.
