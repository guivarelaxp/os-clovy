# Design

## Context

Medição de leitura em 15/12/2026, v0.1.20 instalada, Cohere Transcribe 2 Nano escolhido e parado, valores de `phys_footprint`:

| Processo | Memória |
| --- | ---: |
| Auxiliar de transcrição local | 402 MB, mais 966 MB neural recuperável |
| WebKit, janela principal | 192 MB |
| WebKit, GPU | 133 MB |
| Núcleo `clovy` | 89 MB |
| WebKit, as duas janelas ocultas (`hud` e `meeting-hud`), sem atribuição medida por janela | 66 MB e 17 MB |
| Auxiliar de ditado | 16 MB |

Ciclo de vida atual em `src-tauri/src/providers/local_transcriber.rs`:

- `setup` e `selection_changed` carregam o modelo escolhido na abertura do app e a cada troca (`warm`).
- `LocalTranscriber` guarda um único processo num `Mutex`. `call` segura esse mutex durante toda a operação, cria o processo e envia `load` quando não há processo, e encerra o processo antigo quando o modelo pedido é outro.
- `retire_unselected` encerra o processo quando o modelo deixa de ser o escolhido. O teste `helper_reuses_each_local_model_and_reloads_on_switch` cobre a troca.
- Não existe liberação por tempo. O auxiliar devolve `load_ms` na resposta de `load`, e o Rust descarta esse valor.

`src-tauri/src/update_gate.rs` já registra tomadas de ditado (`begin_dictation_take`, `end_dictation_take`) e inícios de gravação (`begin_recording_start`) para segurar atualizações do app.

Comandos registrados em `src-tauri/src/lib.rs` sem nenhuma chamada em `src/`: `chat_default_engine`, `chat_engine_catalog`, `choose_background_image`, `read_background_image`, `remove_background_image`, `get_microphone_permission_state`, `june_open_external_url` e `sticky_active_profile`. Não há chamada a serviço aposentado: as menções a Venice que restam são a conversão de configurações antigas e seus testes.

## Goals / Non-Goals

**Goals:** liberar a memória do modelo local parado sem piorar o uso constante; medir a espera de recarga; tirar do binário os comandos sem uso.

**Non-Goals:**

- Prazo configurável nas Configurações. O dono fixou 1 hora.
- Criar as janelas `hud` e `meeting-hud` sob demanda. O ganho medido é de 83 MB, a janela de ditado é sensível a atraso na primeira tomada e tem ciclo de vida de ouvintes coberto por testes próprios. Fica registrado como possibilidade, fora desta entrega.
- Reduzir a memória da janela principal do WebKit ou do processo de GPU.
- Mudar a troca de modelo, que já encerra o processo anterior.
- Windows, que não tem modelo local.

## Decisions

### D1. Contagem de ociosidade dentro do cliente do auxiliar

`LocalTranscriber` passa a guardar o instante da última atividade, atualizado ao fim de cada `warm` e de cada transcrição. Uma tarefa única, armada no `setup`, dorme até o prazo. Ao vencer, ela adquire o mesmo mutex do processo, o que garante que nenhuma chamada está em andamento, confere de novo o prazo e a atividade de D2 e encerra o processo. O prazo entra pelo construtor, como o `timeout` atual: 3.600 s em produção e valor curto nos testes.

Encerrar o processo, em vez de enviar `unload` e mantê-lo vivo, devolve também a memória do próprio auxiliar e a reserva neural. Alternativa descartada: temporizador no auxiliar Swift, que não enxerga gravações nem tomadas em andamento.

### D2. "Em uso" vem do registro que já existe

Além da chamada em andamento, coberta pelo mutex, conta como uso uma tomada de ditado ativa ou uma gravação ativa. A tarefa de D1 consulta `update_gate` por uma leitura somente de estado, acrescentada ali se ainda não existir. Com atividade em andamento, a tarefa não libera e volta a conferir depois. A transcrição que encerra a gravação atualiza a última atividade, e a contagem recomeça daí.

Alternativa descartada: um segundo registro de atividade só para o modelo, que duplicaria o que `update_gate` já sabe.

### D3. Recarga ao iniciar a captura, com a carga sob demanda como reserva

Nova entrada pública `ensure_warm`: com Local escolhido e sem processo, dispara a carga em segundo plano. É chamada onde a tomada de ditado é registrada, em `dictation.rs`, e onde a gravação começa, em `audio/capture.rs`. Não bloqueia a captura. Se a transcrição chegar antes do fim da carga, ela espera no mutex. Se `ensure_warm` não tiver sido chamado, `call` continua criando o processo e carregando o modelo, como já faz hoje.

### D4. Abertura do app continua carregando o modelo

A primeira tomada depois de abrir o app continua rápida. A contagem começa nessa carga: sem uso, o modelo sai 1 hora depois da abertura.

### D5. Registro de carga e de liberação

O app passa a registrar `load_ms`, o modelo e o motivo da carga (abertura, troca, início de captura, sob demanda), e cada liberação por ociosidade. Sem áudio, texto ou caminho de arquivo pessoal. Esses registros são a fonte da medição nativa.

### D6. Prazo reduzido só em build de desenvolvimento

Para a prova nativa, um build com `debug_assertions` aceita `CLOVY_LOCAL_MODEL_IDLE_SECS`. O build de release ignora a variável.

### D7. Remoção dos comandos sem uso

Para cada um dos oito comandos, repetir a busca do nome em `src/`, `src-tauri/`, `crates/` e nos HTML de entrada. Sem chamada, remover a função, o registro em `lib.rs`, o código que só ele usava e os testes exclusivos. `background_image.rs` sai inteiro se os três comandos forem os únicos consumidores. Um comando com chamada encontrada fica e é citado no relato. Não remover leitura de configurações antigas: a conversão de ajustes legados continua.

## Risks / Trade-offs

- [Espera na primeira tomada depois de 1 hora parado] → D3 começa a carga junto com a captura; a medição de D5 informa a espera real por modelo e vai para o relato ao dono.
- [Corrida entre liberação e nova chamada] → liberação e chamadas disputam o mesmo mutex, e a liberação confere prazo e atividade depois de adquiri-lo. Teste com chamada concorrente.
- [Gravação longa sem prévia ao vivo] → nenhuma transcrição acontece durante a gravação; D2 segura a liberação pelo registro de gravação ativa.
- [Processo órfão ao fechar o app durante a contagem] → o encerramento existente (`shutdown`) continua dono do processo; a tarefa de ociosidade para com o mesmo sinal.
- [Comando removido que tinha uso fora da interface] → D7 busca em todo o repositório antes de cada remoção.
