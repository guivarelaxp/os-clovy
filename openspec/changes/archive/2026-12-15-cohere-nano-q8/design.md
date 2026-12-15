# Design

## Context

Origem atual: `FluidInference/cohere-transcribe-2.0-nano-coreml`, revisão `79acae34e5ca9a7f6c21615788db8fd67305423e`, fixada em `src-tauri/resources/local-transcriber-model-cohere-nano.json` e gerada por `scripts/pin-local-transcriber-model.mjs`. São 17 arquivos em `f16/`: encoder v3, decoder com cache externo v4, cabeça de alinhamento, `alignment_tokenizer.json` e `vocab.json`.

A mesma revisão tem a pasta `q8/` com os mesmos 17 caminhos. Conferido na árvore do repositório em 15/12/2026:

| | F16 | Q8 |
| --- | ---: | ---: |
| Total | 942.511.868 bytes | 585.262.001 bytes |
| Arquivos idênticos nas duas (decoder, alinhamento, tokenizador, vocabulário) | 12 arquivos, 224.002.897 bytes | os mesmos |
| Arquivos diferentes (os 5 do `cohere_encoder_v3.mlmodelc`) | 718.508.971 bytes | 361.259.104 bytes |

Só o encoder é quantizado (pesos INT8 por canal, ativações FP16). Paridade publicada pelo conversor, contra o modelo original em 28 trechos: F16 e Q8 com 26 trechos idênticos cada; a Q8 encerra um trecho em francês duas palavras antes. Não há taxa de erro publicada para este pacote em português.

Pontos do código:

- O auxiliar Swift fixa a subpasta: `main.swift:178` usa `directory.appendingPathComponent("f16")`.
- `transcription_model.rs` considera instalado o modelo cujo recibo `installed.json` é igual ao manifesto fixado e cujos arquivos têm o tamanho esperado (`marker_matches`, `installed`). Com o manifesto trocado, uma instalação F16 passaria a "ausente", e o modelo escolhido falharia com `local_model_not_installed`.
- O cliente do auxiliar reinicia o processo quando a pasta do modelo muda (`local_transcriber.rs`, comparação de `model_dir` em `call`).

## Goals / Non-Goals

**Goals:** Q8 como única versão instalada daqui em diante; quem tem F16 não fica sem transcrição em nenhum momento; nenhum arquivo é apagado antes de o substituto estar conferido.

**Non-Goals:** oferecer as duas versões para escolha; trocar o motor ou atualizar o FluidAudio (fica em 0.18.7); variantes abaixo de 8 bits; a versão grande do Cohere; mudar os outros quatro modelos.

## Decisions

### D1. Pasta `q8/` da mesma revisão, com os mesmos componentes

O manifesto fixado passa a listar os 17 arquivos de `q8/`, total de 585.262.001 bytes, gerado pelo mesmo script com os componentes trocados de `f16/` para `q8/`. Identificador (`cohere-transcribe-2.0-nano`), nome exibido e pasta do modelo (`cohere-transcribe-2.0-nano-coreml`) não mudam.

Alternativas descartadas: GGUF Q4 a Q6 e MLX de 6 ou 8 bits exigem outro motor de inferência; a conversão com encoder int8 de terceiros exige um decoder de outro projeto; os próprios autores dessas conversões avisam que os tempos por palavra pioram abaixo de Q8.

### D2. O Rust escolhe a versão e o auxiliar recebe a pasta dos pesos

A seleção local do Nano passa a carregar a pasta completa dos pesos (`.../q8` ou `.../f16`). O auxiliar deixa de acrescentar a subpasta por conta própria e carrega o que receber. Como o cliente já reinicia o processo quando a pasta muda, a passagem de F16 para Q8 usa o mecanismo existente.

Alternativa descartada: o auxiliar decidir olhando o disco, o que deixaria uma instalação parcial de Q8 ser carregada.

### D3. Manifesto anterior guardado só para reconhecer instalações F16

O manifesto atual é mantido como `local-transcriber-model-cohere-nano-f16.json`, sem uso para instalação. Ele serve para reconhecer uma instalação F16 íntegra pelo recibo existente e para saber quais arquivos apagar depois. Estado do Nano ao abrir o app:

1. Q8 íntegro: pronto, usa `q8/`.
2. Q8 ausente e F16 íntegro: pronto, usa `f16/`, e a troca de D4 é agendada.
3. Nenhum dos dois: ausente, e a instalação baixa só Q8.

O recibo `installed.json` continua descrevendo a versão em uso. Ele só é regravado com o manifesto Q8 quando todos os arquivos Q8 estão verificados, de modo que uma queda no meio deixa o estado 2 intacto.

### D4. Troca em segundo plano com reaproveitamento local

Para cada arquivo de Q8: se o manifesto F16 tem um arquivo com o mesmo SHA-256 e tamanho, criar o arquivo novo por link físico, ou cópia quando o link falhar, e conferir o SHA-256; senão, baixar com o mecanismo de download existente, que já retoma e verifica. Com os 17 conferidos: gravar o recibo Q8, avisar a seleção para a próxima carga usar `q8/`, aquecer a versão nova se o Nano for o modelo escolhido e o auxiliar estiver livre, e apagar os arquivos F16 listados no manifesto anterior. A remoção dos F16 respeita a mesma recusa por uso em andamento que a remoção manual e é tentada de novo na abertura seguinte se sobrar algo.

A troca roda sem pergunta ao usuário: a decisão do dono é usar a Q8, e uma atualização opcional deixaria duas versões vivas no código por tempo indeterminado. Sem rede, a troca espera a próxima abertura do app. Não há mudança de interface: o Nano continua "pronto" e o tamanho ocupado reflete o que está em disco.

### D5. Comparação em português como condição de integração

No Mac mini, com o auxiliar compilado da árvore desta change e as duas pastas num diretório isolado, transcrever com F16 e com Q8: 50 trechos do conjunto de teste `pt_br` do FLEURS, com dica de idioma `pt`, e as fixtures sintéticas curta e longa já usadas no autoteste. Medir a taxa de erro por palavra contra as referências do FLEURS, com a mesma normalização nos dois lados.

A Q8 passa se a taxa de erro ficar no máximo 0,5 ponto percentual acima da F16, se no máximo 1 dos 50 trechos terminar duas ou mais palavras antes do resultado da F16, e se os tempos por palavra continuarem válidos dentro da duração do áudio. Fora disso, o trabalho para e o resultado volta ao dono com a tabela. Registrar também memória do auxiliar, tempo da primeira e da segunda carga e tempo de transcrição das duas versões.

## Risks / Trade-offs

- [Download de 361 MB sem pedido] → acontece uma vez, só para quem tem o Nano instalado, e a versão anterior segue em uso até o fim.
- [Espaço em disco durante a troca] → os links físicos evitam duplicar os 224 MB idênticos; o pico extra é de 361 MB. Sem espaço, a troca falha como um download comum e a versão anterior permanece.
- [Primeira carga da Q8 mais lenta, por preparo do Core ML] → D4 aquece a versão nova em segundo plano logo depois da troca; D5 mede a primeira e a segunda carga.
- [Perda de qualidade em português não coberta pelos números publicados] → D5 é condição para integrar.
- [Versão antiga do app aberta depois da troca] → não encontra os arquivos F16 e mostra o Nano como ausente; reinstalar resolve. Aceito.

## Migration Plan

A troca de D3 e D4 é a migração. O manifesto F16 e o código de reconhecimento ficam até uma versão futura decidir retirá-los, sem data nesta change. Voltar atrás no código significa restaurar o manifesto F16 como fixado; quem já trocou baixaria os 718 MB do encoder F16 pelo mesmo mecanismo, no sentido inverso.
