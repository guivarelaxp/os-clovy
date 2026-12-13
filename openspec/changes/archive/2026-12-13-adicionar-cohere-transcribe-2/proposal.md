# Proposal

## Why

O usuário quer instalar apenas o Cohere Transcribe 2 Nano para ditado e transcrição de áudio. O Clovy já gerencia quatro modelos locais em Macs com Apple Silicon. A seleção é compartilhada por ditado, notas e prévia.

## What Changes

- Oferecer o Nano como instalação opcional de 942,5 MB na opção Local em Configurações > Modelos > Transcrição de áudio. Mostrar tamanho, compatibilidade, progresso e ações de instalação e remoção.
- Usar o modelo escolhido para reconhecer fala inclusive em português, respeitando os controles de idioma e o processamento local sem chaves de API.
- Preservar o modelo em uso até a verificação e a gravação da nova escolha. Manter as instalações dos demais modelos e as opções de nuvem.

## Capabilities

### New Capabilities

Nenhuma.

### Modified Capabilities

- `local-transcription` passa a oferecer cinco modelos em Macs compatíveis e inclui provas de transcrição em português com o Nano.

## Impact

Afeta o catálogo e o manifesto Rust, o auxiliar Swift com FluidAudio, os testes de instalação e reconhecimento, o seletor existente e a documentação de áudio. O único pacote novo é o Nano, obtido sob demanda. Os testes do app macOS rodam exclusivamente no Mac mini. O escopo acompanha o instalador atual do macOS. O suporte local no Windows, a correção da gravação já em curso, mudanças na limpeza do ditado e a publicação de uma versão ficam fora desta entrega.
