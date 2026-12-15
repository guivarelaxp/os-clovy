# Proposal

## Why

O dono pediu uma verificação do consumo de memória do Clovy. Medição na v0.1.20 recém-aberta, com o Cohere Transcribe 2 Nano escolhido e parado: cerca de 960 MB no total, dos quais 402 MB são do auxiliar de transcrição local, além de 966 MB de memória do chip neural marcada como recuperável. Hoje o modelo local é carregado quando o app abre e só sai da memória ao fechar o app, trocar de modelo ou removê-lo. Nada o libera por falta de uso.

A mesma verificação encontrou oito comandos internos registrados no app que a interface não chama mais.

## What Changes

- O modelo local passa a ser liberado, com o encerramento do auxiliar, depois de 1 hora sem ditado, gravação ou transcrição. Prazo fixado pelo dono em 15/12/2026: 5 minutos foi recusado porque atrapalha o uso constante.
- Uso em andamento impede a liberação, e cada transcrição reinicia a contagem.
- Depois da liberação, iniciar um ditado ou uma gravação recarrega o modelo em segundo plano. Uma transcrição pedida antes do fim da carga espera por ela.
- O app registra o tempo de carga e as liberações, sem conteúdo, para medir a espera real.
- Remoção dos oito comandos internos sem chamada na interface, depois de confirmar cada um.

A troca de modelo não muda: o código já encerra o processo anterior antes de carregar o novo, com teste existente.

## Capabilities

### New Capabilities

Nenhuma.

### Modified Capabilities

- `local-transcription`: o requisito "Modelo carregado uma vez por sessão" é renomeado para "Modelo carregado enquanto em uso", e entram dois requisitos novos: liberação depois de 1 hora sem uso e recarga no primeiro uso seguinte.

## Impact

Rust em `src-tauri/src/providers/local_transcriber.rs`, `src-tauri/src/update_gate.rs`, os pontos de início de tomada em `src-tauri/src/dictation.rs` e de gravação em `src-tauri/src/audio/capture.rs`, e o registro de comandos em `src-tauri/src/lib.rs`. Documentação em `docs/audio-pipeline.md`. Vale só para Macs com modelo local; no Windows não há modelo local e nada muda. Sem mudança de interface.

Fora do escopo, com os números da medição: criar sob demanda as janelas ocultas de ditado e de reunião (83 MB somadas) e reduzir a memória da janela principal do WebKit (192 MB).
