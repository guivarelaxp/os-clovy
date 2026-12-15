# Spec Delta

## RENAMED Requirements

- FROM: `### Requirement: Modelo carregado uma vez por sessão`
- TO: `### Requirement: Modelo carregado enquanto em uso`

## MODIFIED Requirements

### Requirement: Modelo carregado enquanto em uso
O helper local SHALL manter carregado o modelo ativo para reutilizar entre tomadas enquanto houver uso. Trocar de modelo ou sair de Local MUST liberar o modelo anterior, respeitando operações em andamento. A identidade do modelo e do provedor SHALL ser capturada pela operação para que uma troca nas Configurações não redirecione uma transcrição já iniciada.

#### Scenario: Segunda tomada
- **WHEN** o usuário dita duas vezes seguidas com o motor Local
- **THEN** a segunda tomada não recarrega o modelo e o texto é colado em menos tempo que a primeira

#### Scenario: Troca para Groq
- **WHEN** o usuário troca o motor de Local para Groq
- **THEN** o helper local é encerrado

Test: integration (Rust) — cliente do helper com processo falso contando cargas; manual — `dictation-events.log` com duas tomadas.

#### Scenario: Tomada mantém sua identidade
- **WHEN** uma transcrição foi iniciada com A e a configuração muda para B
- **THEN** a operação de A termina com A, sem liberar arquivos ainda em uso nem reutilizar seu resultado como sendo de B
- Test: integration — helper correlacionado e dois modelos.

## ADDED Requirements

### Requirement: Liberação do modelo local após uma hora sem uso
O helper local SHALL liberar o modelo carregado, encerrando o processo auxiliar, depois de 1 hora sem ditado, gravação ou transcrição. Tomada de ditado, gravação ou transcrição em andamento MUST impedir a liberação, e cada transcrição concluída MUST reiniciar a contagem. A liberação MUST NOT alterar o motor escolhido nem o estado de instalação do modelo.

#### Scenario: Uma hora sem uso
- **WHEN** o motor é Local e passa 1 hora sem ditado, gravação ou transcrição
- **THEN** o processo auxiliar é encerrado e a memória do modelo é liberada, e as Configurações continuam mostrando Local escolhido e o modelo "pronto"
- Test: integration (Rust) — cliente do helper com processo falso e prazo curto injetado; native — memória do auxiliar antes e depois no Mac mini.

#### Scenario: Uso constante
- **WHEN** o usuário dita ou transcreve em intervalos menores que 1 hora
- **THEN** o modelo continua carregado e nenhuma tomada espera por recarga
- Test: integration (Rust) — transcrições repetidas dentro do prazo reiniciam a contagem e o processo é o mesmo.

#### Scenario: Gravação mais longa que o prazo
- **WHEN** uma gravação ou uma tomada de ditado está em andamento quando o prazo de 1 hora vence
- **THEN** o modelo não é liberado até a gravação terminar e sua transcrição ser concluída
- Test: integration (Rust) — atividade registrada segura a liberação; unit — consulta de atividade em andamento.

#### Scenario: App aberto sem uso
- **WHEN** o app abre com o motor Local escolhido e ninguém dita, grava ou transcreve por 1 hora
- **THEN** o modelo carregado na abertura é liberado ao fim desse prazo
- Test: integration (Rust) — contagem iniciada pela carga de abertura.

### Requirement: Recarga do modelo local no primeiro uso depois da liberação
Depois da liberação por ociosidade, iniciar um ditado ou uma gravação SHALL recarregar o modelo em segundo plano, e uma transcrição pedida antes do fim da carga MUST esperar por ela, sem erro e sem trocar de provedor.

#### Scenario: Primeiro uso depois da liberação
- **WHEN** o modelo foi liberado por ociosidade e o usuário inicia um ditado ou uma gravação
- **THEN** a carga começa ao iniciar a captura, a transcrição espera a carga terminar se for pedida antes, e o texto é entregue pelo mesmo modelo local, sem erro e sem requisição a provedor remoto
- Test: integration (Rust) — após a liberação, o início da captura envia a carga antes de qualquer transcrição, e uma transcrição sem aquecimento prévio também carrega e conclui.
