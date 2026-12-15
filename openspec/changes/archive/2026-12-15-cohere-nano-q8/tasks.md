# Tasks

Decisão do dono em 15/12/2026: usar a versão Q8. Testes do app macOS e toda inferência só no Mac-mini-M1-Dev, em diretório e perfil isolados, sem microfone do dono. Baixar somente os arquivos do Nano; a versão grande do Cohere continua proibida. Cargo com `jobs = 2` e `sccache`. Ler `proposal.md`, `design.md` e o delta antes de executar.

## 1. Manifesto Q8 e pasta dos pesos

- [x] 1.1 Em `scripts/pin-local-transcriber-model.mjs`, trocar os componentes do Nano de `f16/` para `q8/`, guardar o manifesto atual como `src-tauri/resources/local-transcriber-model-cohere-nano-f16.json` e regenerar `local-transcriber-model-cohere-nano.json`. Verificar: o manifesto novo tem 17 arquivos em `q8/`, total de 585.262.001 bytes e a revisão `79acae34e5ca9a7f6c21615788db8fd67305423e`; o manifesto F16 guardado é idêntico byte a byte ao anterior; os dois passam na validação de manifesto dos testes Rust.
- [x] 1.2 Fazer o Rust informar ao auxiliar a pasta completa dos pesos do Nano e remover a subpasta fixa de `src-tauri/native/mac-local-transcriber/Sources/main.swift` (D2). Atualizar os testes de `src-tauri/src/transcription_model_tests.rs` que usam caminhos `f16/` e o autoteste do auxiliar. Verificar: testes Rust do módulo passando; `pnpm local-transcriber:prepare` e `pnpm local-transcriber:self-test` passando no Mac mini.

## 2. Comparação em português

- [x] 2.1 Executar a comparação de D5 no Mac mini com o auxiliar desta árvore: 50 trechos `pt_br` do FLEURS e as duas fixtures sintéticas, em F16 e em Q8. Verificar: tabela em `.tmp/verify/cohere-nano-q8/comparacao.md` com taxa de erro das duas versões, trechos com final cortado, validade dos tempos, memória do auxiliar, primeira e segunda carga e tempo de transcrição. Se algum critério de D5 falhar, parar aqui e devolver a tabela ao orquestrador para o dono decidir.

## 3. Troca automática de instalações existentes

- [x] 3.1 Em `src-tauri/src/transcription_model.rs` e `src-tauri/src/providers/transcription.rs`, implementar os três estados de D3, com testes escritos antes: Q8 íntegro usa `q8/`; F16 íntegro sem Q8 fica pronto e usa `f16/`; nenhum fica ausente. Verificar: testes de integração em pasta temporária para os três estados e para a reabertura com Q8 parcial, sem alterar o estado dos outros modelos.
- [x] 3.2 Implementar a troca de D4 com o servidor HTTP falso já usado nos testes de instalação: reaproveitamento local dos 12 arquivos idênticos, download só dos 5 diferentes, recibo regravado ao fim, aviso à seleção, aquecimento e remoção dos F16. Verificar: testes de integração para os cinco cenários dos dois requisitos novos do delta, conferindo as requisições recebidas pelo servidor e o conteúdo do disco antes e depois.
- [x] 3.3 Atualizar `docs/audio-pipeline.md`: tamanho do Nano na tabela, pasta `q8/`, a troca automática e o manifesto F16 guardado. Verificar: a documentação cita 585,262,001 bytes e não descreve mais `f16/` como destino de instalação.

## 4. Verificação e integração

- [x] 4.1 Rodar `cargo fmt --check`, `cargo clippy --all-targets`, os testes Rust dos módulos tocados (`transcription_model`, `providers::transcription`, `local_transcriber`), `pnpm check`, `pnpm typecheck` e os testes de frontend da linha de transcrição local. Verificar: zero falhas.
- [x] 4.2 Prova nativa no Mac mini com build de desenvolvimento em identidade própria: perfil com o Nano F16 instalado, abrir o app desta árvore, transcrever um áudio sintético em português durante a troca, esperar a troca terminar, transcrever de novo e conferir o disco. Repetir com a rede cortada no meio. Verificar: registro em `.tmp/verify/cohere-nano-q8/troca.md` com estado "pronto" o tempo todo, bytes baixados, arquivos presentes antes e depois e os dois textos transcritos.
- [x] 4.3 Conferir `gitleaks git --staged --redact --no-banner` e integrar na `main` somente os arquivos desta change, sem `--force`. Verificar: commit na `main` e relato ao dono com a comparação de D5 e a memória medida.

## Workflow follow-up

- Arquivar esta change pelo CLI depois do aceite, rodar a sincronização e a limpeza dos checkouts usados, incluindo os trechos do FLEURS baixados para a comparação.
- Publicação autorizada pelo dono em 15/12/2026, numa versão única com as quatro changes do dia, depois de todas integradas e verificadas.
