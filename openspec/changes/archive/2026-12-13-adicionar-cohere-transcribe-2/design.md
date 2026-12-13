# Design

## Context

O catálogo Rust fornece identidades e compatibilidade à interface. O instalador valida arquivos por tamanho e SHA-256. Um processo Swift mantém o modelo ativo e atende pedidos de ditado, notas e prévia. O auxiliar usa FluidAudio 0.18.3 e WhisperKit 1.1.1. Os requisitos atuais limitam a instalação ao Apple Silicon e nomeiam quatro modelos. A mudança amplia esse conjunto, preservando os demais contratos.

## Goals / Non-Goals

- Integrar o Nano aos controles existentes e tornar verificáveis a identidade, o consumo local, os tempos e o tamanho do download.
- Preservar o idioma automático ou explícito, os turnos individuais e a escolha efetiva até a conclusão de cada instalação.
- Excluir credenciais da Cohere, serviço remoto novo, mudança no aprimoramento do ditado e novos motores de plataforma. O pedido de instalação segue o escopo do catálogo atual.

## Decisions

1. Estender o catálogo apenas com `cohere-transcribe-2.0-nano`. Usar uma pasta e um recibo independentes. Nenhum caminho de instalação ou inferência deve buscar a variante grande. Um seletor separado para ditado criaria uma segunda preferência em conflito com a seleção compartilhada do Clovy.
2. Usar os artefatos Core ML em f16 com macOS 14 declarado nos metadados. Fixar a revisão do [Nano](https://huggingface.co/FluidInference/cohere-transcribe-2.0-nano-coreml/tree/79acae34e5ca9a7f6c21615788db8fd67305423e). Selecionar encoder v3, decoder cache externo v4, cabeça de alinhamento, tokenizador de alinhamento e vocabulário. Conferir 17 arquivos, total de 942.511.868 bytes e atribuições Apache-2.0. Uma cópia do repositório inteiro duplicaria pesos e variantes.
3. Atualizar o auxiliar para [FluidAudio 0.18.7](https://github.com/FluidInference/FluidAudio/releases/tag/v0.18.7), revisão `a4a2679591e9c9c2fa73c417f60c5cdc1930bdfb`, com bloqueio das dependências e conferência do hash de fontes. O pipeline nativo aceita diretórios locais e retorna tempos de palavras. Um novo runtime Python aumentaria a instalação e exigiria outro protocolo.
4. Carregar explicitamente a variante `.transcribe2Nano` a partir dos arquivos locais. Decodificar amostras mono de 16 kHz com transcrição literal, usando português para pt e pt-BR e detecção para idioma automático. Atender áudio longo por janelas com tempos ancorados no áudio original. Impedir truncamento silencioso quando houver esgotamento do limite de tokens. Manter o protocolo de texto, idioma, duração e tempos, sem fabricar marcações nem baixar arquivos durante a inferência.

## Risks / Trade-offs

- Evitar downloads maiores que o pacote anunciado. Conferir a identidade, o tamanho total e a integridade na instalação e na retomada.
- O motor é compartilhado com modelos anteriores. Cobrir os cinco IDs em testes sem pesos e provar a reutilização do Nano. O teste nativo baixa exclusivamente o Nano. Uma falha deve ficar no motor local e permitir nova tentativa.
- A box Linux não executa Core ML. A implementação nela produz testes portáveis, manifestos e código. O auxiliar, a resolução final SwiftPM e a prova com fala sintética rodam apenas no Mac-mini-M1-Dev, com perfil descartável e sem conceder permissões. O fluxo de gravação do Windows permanece em outra entrega.

## Migration Plan

Preservar IDs antigos e todos os dados de instalação. Só o Nano é adicionado ao catálogo para instalação sob demanda. Se for necessário reverter a integração, selecionar primeiro uma alternativa compatível pelo fluxo normal e preservar os pesos já instalados. A entrega não publica uma versão.
