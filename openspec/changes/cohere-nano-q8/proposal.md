# Proposal

## Why

O Cohere Transcribe 2 Nano instalado hoje é a versão F16, com 942.511.868 bytes em disco e cerca de 400 MB de memória quando carregado. O mesmo repositório e a mesma revisão já fixados no Clovy publicam a versão quantizada Q8, com 585.262.001 bytes, 38% menor. Pelo que o conversor publicou, as duas empatam em 26 de 28 trechos idênticos ao modelo original. Em 15/12/2026 o dono decidiu usar a Q8.

## What Changes

- O Clovy passa a instalar e usar a versão Q8 do Cohere Transcribe 2 Nano. Nome, identificador e lugar na lista continuam os mesmos, e o tamanho mostrado passa a 585,3 MB.
- Quem já tem a versão anterior instalada continua transcrevendo com ela depois de atualizar o app. A troca acontece sozinha em segundo plano: o app reaproveita do disco os 12 arquivos idênticos (224 MB), baixa só os 5 arquivos do encoder que mudam (361 MB), confere tudo e só então passa a usar a nova e apaga a antiga.
- Falha, falta de rede ou fechamento do app no meio da troca mantêm a versão anterior funcionando, e a troca é retomada na abertura seguinte.
- Antes de integrar, as duas versões são comparadas com os mesmos áudios em português. Perda real de qualidade volta ao dono antes de qualquer publicação.

O motor de transcrição e a biblioteca não mudam. As variantes ainda menores (335 a 421 MB) exigem outro motor e pioram a marcação de tempo das palavras; ficam de fora.

## Capabilities

### New Capabilities

Nenhuma.

### Modified Capabilities

- `local-transcription`: o tamanho do Nano no requisito de disponibilidade muda para a versão Q8, e entram dois requisitos novos para a troca automática de uma instalação existente sem interromper o uso.

## Impact

Manifesto em `src-tauri/resources/`, gerador `scripts/pin-local-transcriber-model.mjs`, instalação e estado em `src-tauri/src/transcription_model.rs`, seleção em `src-tauri/src/providers/transcription.rs`, auxiliar Swift em `src-tauri/native/mac-local-transcriber/Sources/main.swift`, testes em `src-tauri/src/transcription_model_tests.rs` e documentação em `docs/audio-pipeline.md`. Só macOS com Apple Silicon. Usuários com o Nano instalado baixam 361 MB uma vez, sem ação. Sem dependência nova.
