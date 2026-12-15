# Spec Delta

## MODIFIED Requirements

### Requirement: Lacunas e tempo real
O sistema SHALL registrar interrupções conhecidas desde seu início e lacunas superiores a cinco minutos sem quadro útil como ociosidade, suspensão comprovada, bloqueio, pausa, falta de permissão, erro ou causa desconhecida. MUST mostrar lacunas abertas até o momento atual e excluir seu tempo das sessões. Pausas manuais, por horário, pouco disco ou vídeo protegido MUST preservar o motivo.

#### Scenario: Mac suspenso
- **WHEN** não há quadros entre 12:00 e 13:10 porque o Mac dormiu
- **THEN** a linha do tempo mostra uma lacuna "suspensão" nesse intervalo e o tempo total do dia não a inclui
- Test: unit — classificação de lacunas com quadros sintéticos

### Requirement: Categorização determinística
Cada sessão fechada SHALL receber uma categoria entre: programação, revisão de código, reunião, comunicação, design, documentação, planejamento, deploy/devops, pesquisa, ocioso/pessoal ou desconhecida, por pontuação de evidências (app, título, texto capturado e presença de áudio de reunião), sem chamar modelo. Quando a confiança ficar abaixo do piso, a categoria MUST ser desconhecida.

#### Scenario: Sessão de reunião
- **WHEN** a sessão é do Zoom com áudio de reunião ativo
- **THEN** a categoria é reunião
- Test: unit — categorizador com amostras por categoria

### Requirement: Estatísticas do dia
A vista SHALL mostrar tempo de sessão em primeiro plano, interação observada, foco estimado, ociosidade, ausência comprovada e tempo desconhecido, os apps mais usados e a distribuição por categoria do dia selecionado, calculados a partir das sessões e lacunas gravadas.

#### Scenario: Totais coerentes
- **WHEN** o dia tem 6 h de sessões e 1 h de lacunas ociosas
- **THEN** as estatísticas mostram 6 h de sessão em primeiro plano e 1 h ociosa, e a soma por categoria é 6 h
- Test: unit — agregador de estatísticas

### Requirement: Quadro útil
Um quadro SHALL ser útil quando o app não é de tela bloqueada ou protetor de tela e ao menos um destes vale: a janela (app, título ou URL) mudou, o texto mudou, houve evento de entrada gravado perto do quadro, ou o tempo desde a última entrada do sistema é menor ou igual ao intervalo entre ticks mais 1 segundo. Os demais quadros SHALL ser ociosos. Sem o tempo do sistema no quadro, vale só o restante da regra.

#### Scenario: Leitura com rolagem
- **WHEN** o usuário passa 10 minutos lendo a mesma página, sem clique nem tecla, rolando a cada poucos segundos
- **THEN** os quadros são úteis, o intervalo conta como sessão com interação e não aparece lacuna ociosa
- Test: unit — construtor com quadros iguais e tempo desde a última entrada de 1 s

#### Scenario: Tela parada sem entrada
- **WHEN** a janela não muda por 6 minutos e o tempo desde a última entrada cresce em todos os quadros
- **THEN** os quadros são ociosos e o intervalo vira lacuna ociosa
- Test: unit — construtor com quadros iguais e tempo desde a última entrada crescente

#### Scenario: Quadros antigos sem o dado
- **WHEN** a linha do tempo é reconstruída com quadros gravados antes desta mudança
- **THEN** a classificação desses quadros é a mesma de antes
- Test: unit — construtor com quadros sem tempo desde a última entrada

### Requirement: Tela bloqueada no Windows
Quadros cujo app é a tela de bloqueio ou de login do Windows (`LockApp`, `LogonUI`) SHALL nunca ser úteis, mesmo com entrada do usuário. O intervalo de bloqueio MUST ser contabilizado como "Ausente", não como "Focado" ou "Ocioso", inclusive enquanto o bloqueio está em andamento. No macOS, bloqueio ou suspensão confirmados pelo sistema MUST contar como ausência, sem dedução a partir de silêncio.

#### Scenario: Windows bloqueado com o Clovy aberto
- **WHEN** o usuário bloqueia o Windows por 20 minutos com a captura ligada
- **THEN** o intervalo conta como "Ausente", não como tempo focado ou ocioso, tanto antes quanto depois do desbloqueio
- Test: unit — construtor com quadros de `LockApp` e `LogonUI` com entrada recente, incluindo prova separada de bloqueio confirmado no macOS; e2e — sessão Windows bloqueada e linha do tempo lida pelo app real

## ADDED Requirements

### Requirement: Evidência de presença
O Clovy SHALL distinguir interação, leitura provável, supervisão, reunião confirmada, ociosidade, ausência comprovada e situação indeterminada. A execução automática MUST ser medida separadamente. Som em segundo plano MUST ser opcional como pista. Quando o limite configurável de inatividade for atingido sem outra evidência, a estimativa de interação MUST recuar até a última entrada.

#### Scenario: Agente escrevendo sozinho
- **WHEN** uma resposta muda a tela por doze minutos e não há interação durante esse intervalo
- **THEN** esse tempo não vira automaticamente foco ou supervisão, e a execução só recebe duração se a fonte do agente a informar
- Test: unit — texto dinâmico, áudio, reunião simultânea e leitura estática

#### Scenario: Falha em dia com ditados
- **WHEN** os ciclos cessam, há ditados posteriores e falta registro de suspensão
- **THEN** os ditados permanecem pontuais e a lacuna não vira descanso, ausência nem tempo contínuo de trabalho
- Test: integration — base antiga com lacuna de origem incerta

### Requirement: Cobertura por período e fonte
A vista SHALL apresentar cobertura básica e de conteúdo, intervalos elegíveis, exclusões sem identidade, pausas, falhas e tempo sem diagnóstico por dia, semana ou mês. MUST distinguir dado importado, expirado, parcial e ausente de um zero medido. Um intervalo sem tempo elegível MUST mostrar cobertura não aplicável.

#### Scenario: Cobertura parcial
- **WHEN** 60 dos 100 minutos elegíveis possuem dados locais, 40 com conteúdo e mais dez cobertos somente por importação
- **THEN** a cobertura básica é 60%, a de conteúdo é 40% e a combinada é 70% com origem separada
- Test: unit — união de intervalos sobrepostos, virada de dia e mudança de fuso

### Requirement: Exploração por faixas
Em Hoje o usuário SHALL selecionar um período e navegar por projeto, etiqueta, app, arquivo ou domínio e página. Faixas paralelas MUST indicar o que ocorreu ao mesmo tempo, manter o total único, oferecer opção de lista acessível e permitir consultar origem, confiança e correção em português e inglês.

#### Scenario: Atividades simultâneas
- **WHEN** em 30 minutos com dois apps em primeiro plano sucessivos há 18 minutos de agente paralelo
- **THEN** a seleção mostra 30 minutos de sessão e os 18 em separado, com os mesmos valores por teclado e por ponteiro
- Test: component — faixa estreita, lista, teclado, claro e escuro
