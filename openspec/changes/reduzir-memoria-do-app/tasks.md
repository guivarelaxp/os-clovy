# Tasks

Pedido do dono em 15/12/2026. Prazo de 1 hora decidido por ele no mesmo dia. Testes do app macOS só no Mac-mini-M1-Dev, em perfil isolado, sem microfone do dono e sem baixar modelos além dos já presentes no perfil de teste. Cargo com `jobs = 2` e `sccache`. Ler `proposal.md`, `design.md` e o delta antes de executar.

## 1. Liberação do modelo ocioso

- [ ] 1.1 Em `src-tauri/src/providers/local_transcriber.rs`, escrever primeiro os testes com o auxiliar falso já existente (`fake`): vencido o prazo curto, o processo é encerrado; uma transcrição depois disso cria processo novo e envia `load` antes de `transcribe`; transcrições dentro do prazo mantêm o mesmo processo; uma chamada em andamento não é interrompida pelo vencimento. Implementar D1 com o prazo no construtor e 3.600 s em produção. Verificar: `cargo test --manifest-path src-tauri/Cargo.toml --locked local_transcriber` com os testes novos falhando antes e passando depois, e os testes existentes do módulo intactos.
- [ ] 1.2 Em `src-tauri/src/update_gate.rs`, expor a leitura de "tomada de ditado ou gravação em andamento" de D2, com teste de unidade para os três estados (nada ativo, tomada ativa, gravação ativa), e ligá-la à tarefa de ociosidade. Verificar: teste em `local_transcriber` em que a atividade registrada segura a liberação e o término dela a libera depois do prazo; `cargo test ... update_gate` passando.
- [ ] 1.3 Implementar `ensure_warm` (D3) e chamá-lo no registro da tomada em `src-tauri/src/dictation.rs` e no início de gravação em `src-tauri/src/audio/capture.rs`, sem bloquear a captura. Verificar: teste com o auxiliar falso em que, depois da liberação, `ensure_warm` envia só `load`; sem Local escolhido ou com processo vivo, nada é enviado; os testes afetados de ditado e de captura continuam passando.
- [ ] 1.4 Registrar `load_ms`, modelo, motivo da carga e cada liberação (D5), aceitar `CLOVY_LOCAL_MODEL_IDLE_SECS` somente em build de desenvolvimento (D6) e descrever o ciclo de vida em `docs/audio-pipeline.md`, na seção do auxiliar offline. Verificar: teste de unidade confere que o build de release ignora a variável; a documentação cita o prazo de 1 hora, o que conta como uso e a recarga.

## 2. Comandos sem uso

- [ ] 2.1 Para `chat_default_engine`, `chat_engine_catalog`, `choose_background_image`, `read_background_image`, `remove_background_image`, `get_microphone_permission_state`, `june_open_external_url` e `sticky_active_profile`, repetir a busca de D7 e remover os que não tiverem chamada, com o registro em `src-tauri/src/lib.rs`, o código exclusivo e os testes exclusivos. Verificar: a busca pelo nome de cada comando removido não devolve nada em `src/`, `src-tauri/` e `crates/`; `pnpm typecheck` e `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets` sem avisos novos; lista do que saiu e do que ficou, com motivo, em `.tmp/verify/reduzir-memoria-do-app/comandos.md`.

## 3. Verificação e integração

- [ ] 3.1 Rodar `cargo fmt --check`, `cargo clippy --all-targets` e os testes Rust dos módulos tocados (`local_transcriber`, `update_gate` e os de ditado e captura afetados), além de `pnpm check` e `pnpm typecheck`. Verificar: zero falhas.
- [ ] 3.2 Prova nativa no Mac mini com build de desenvolvimento em identidade própria e o prazo reduzido: medir a memória do auxiliar com o modelo carregado; esperar o prazo e conferir que o processo saiu; transcrever um áudio sintético em português e conferir que o texto volta pelo modelo local; repetir com uma gravação mais longa que o prazo reduzido e conferir que o modelo não sai no meio. Anotar `load_ms` dos modelos já instalados no perfil de teste. Verificar: tabela antes e depois, registros de carga e de liberação e os tempos em `.tmp/verify/reduzir-memoria-do-app/memory.md`.
- [ ] 3.3 Conferir `gitleaks git --staged --redact --no-banner` e integrar na `main` somente os arquivos desta change, sem `--force`. Verificar: commit na `main` e relato ao dono com a memória liberada e a espera medida na recarga.

## Workflow follow-up

- Arquivar esta change pelo CLI depois do aceite, rodar a sincronização e a limpeza dos checkouts usados.
- Publicação autorizada pelo dono em 15/12/2026, numa versão única com as quatro changes do dia, depois de todas integradas e verificadas.
