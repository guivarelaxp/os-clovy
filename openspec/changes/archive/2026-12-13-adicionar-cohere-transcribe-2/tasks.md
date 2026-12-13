# Tasks

## 1. Catálogo e pacotes locais

- [x] 1.1 Cobrir em testes os cinco IDs e a elegibilidade de cada modelo. Acrescentar Cohere Transcribe 2 Nano ao catálogo Rust e à seleção persistida sem alterar padrões nem instalações existentes.
- [x] 1.2 Gerar e testar o manifesto fixo do Nano com caminhos, tamanhos de 64 bits, hashes e atribuições. Provar retomada, falha de integridade e isolamento entre os pacotes. Documentar fontes e tamanhos.

## 2. Reconhecimento e gerenciamento

- [x] 2.1 Estender os testes do auxiliar, fixar FluidAudio e integrar o carregamento offline do Nano, com português, modo automático, janelas longas e tempos. Atualizar o autoteste, as verificações do pacote e a documentação de áudio.
- [x] 2.2 Provar seleção, instalação, cancelamento, troca e remoção independente na interface com o Nano. Cobrir ditado, notas e prévia com a identidade correta e sem rota remota em caso de falha. Ajustar os consumidores que dependam da lista fixa.
- [x] 2.3 Limitar a entrega ao Nano. Remover a variante grande criada nesta mudança, incluindo manifesto, rotas, parâmetros de geração, documentação e autoteste. Provar na box que apenas o Nano e os quatro IDs anteriores estão disponíveis e que o pacote contém 17 arquivos e 942.511.868 bytes. Repetir os testes afetados.

## 3. Verificação por plataforma

- [x] 3.1 Rodar na box os testes afetados de frontend e verificações portáveis de manifestos, tipos e formatação. Registrar falhas antes das correções e resultados com a lista e os hashes dos arquivos da entrega.
- [x] 3.2 Exclusivamente no Mac-mini-M1-Dev, resolver e verificar a dependência fixada, compilar o auxiliar e testar a instalação e o reconhecimento em perfil isolado com áudio sintético em português, incluindo o fim de um áudio longo, troca e reutilização. Baixar somente o Nano. Cobrir os demais modelos com testes sem pesos. Conferir a interface do app nativo sem conceder permissões.

## 4. Integração

- [x] 4.1 Conferir provas, testes afetados e build do aplicativo no Mac mini. Validar e arquivar a mudança, executar gitleaks nos arquivos preparados e sincronizar apenas esta entrega, preservando o trabalho pendente do Windows.
- [x] 4.2 Limpar recursos exclusivos nos checkouts usados e registrar comprovantes, espaço liberado e eventuais bloqueios.
