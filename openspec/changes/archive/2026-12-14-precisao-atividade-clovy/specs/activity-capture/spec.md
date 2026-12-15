# Spec Delta

## MODIFIED Requirements

### Requirement: Captura opcional com permissões explícitas
A captura de atividade SHALL exigir as permissões aplicáveis a cada nível. No macOS, o Clovy MUST mostrar o estado de Acessibilidade, Gravação de Tela e Monitoramento de Entrada com atalhos para Ajustes e bloquear cada recurso sem sua permissão obrigatória. Sem escolha de continuidade, a falta de Acessibilidade ou Gravação de Tela MUST impedir toda captura. O Windows MUST capturar sem pedidos dessas permissões.

#### Scenario: Ligar sem permissão
- **WHEN** o usuário liga a captura no macOS sem ter concedido Acessibilidade e Gravação de Tela e sem escolher continuidade
- **THEN** a interface mostra as permissões faltantes com botões que abrem os Ajustes do Sistema e nenhum quadro é gravado
- Test: unit — máquina de estado da captura com verificador de permissões simulado

#### Scenario: Ligar no Windows
- **WHEN** a captura está ligada no Windows
- **THEN** a captura opera sem pedir permissão e os ajustes de atividade não mostram linhas de permissão
- Test: unit — máquina de estado com permissões não aplicáveis; component — seção de atividade no Windows

### Requirement: Somente texto, nunca pixels
No nível inteligente, o Clovy SHALL extrair texto da janela em foco via Acessibilidade no macOS ou UI Automation no Windows, habilitando a árvore de Chromium/Electron se necessário. Como alternativa SHALL usar OCR local (Apple Vision ou Windows.Media.Ocr). Imagens MUST ficar só em memória, nunca em disco. Cada quadro de conteúdo MUST registrar horário, app, título, URL se houver, texto e origem (acessibilidade ou OCR).

#### Scenario: Quadro capturado por acessibilidade
- **WHEN** a captura está ligada e o usuário está num editor que expõe a árvore de acessibilidade
- **THEN** em até 2 segundos um quadro é gravado com origem "acessibilidade", app e título corretos e nenhum arquivo de imagem é criado
- Test: e2e — captura real no app de desenvolvimento com leitura do banco pelo export de depuração, no macOS e no Windows

#### Scenario: Fallback de OCR
- **WHEN** a janela em foco não expõe texto pela acessibilidade
- **THEN** o quadro é gravado com origem "OCR" e o texto reconhecido localmente
- Test: integration — extrator com fonte de acessibilidade vazia e imagem de teste reconhecida pelo OCR do sistema

## ADDED Requirements

### Requirement: Continuidade com escolha explícita
O usuário SHALL poder escolher nível básico (app, duração e inatividade), contextual (acrescenta título, referência de arquivo e URL limpa) ou inteligente (também texto permitido). O nível efetivo MUST respeitar permissões, controles por campo e exclusões. Sem comprovar se uma janela é elegível, o Clovy MUST omitir seus dados em todas as faixas.

#### Scenario: Perda parcial de acesso
- **WHEN** o usuário autorizou continuidade e perde Gravação de Tela no macOS
- **THEN** o Clovy interrompe o conteúdo, indica o nível disponível, mantém apenas sinais permitidos e volta ao nível escolhido quando elegível
- Test: integration — matriz de permissões, opt-out, reinício e restauração

#### Scenario: Navegador não verificável
- **WHEN** o nível básico impede descartar janela privada ou domínio ignorado
- **THEN** nenhum dado da janela, evento ou faixa paralela é gravado e não há tentativa de OCR
- Test: unit — navegador sem identidade, modo privado, app excluído e DRM

### Requirement: Saúde e recuperação da captura
O Clovy SHALL registrar mudanças de estado e distinguir último ciclo, último dado salvo e processamento da linha do tempo. MUST avisar sobre perda de permissão, falha de escrita ou interrupção inesperada, oferecer ação de recuperação, limitar avisos repetidos e retomar somente quando as condições permitirem. Pausa manual, horário e filtros MUST prevalecer.

#### Scenario: Coleta travada
- **WHEN** passam 60 segundos com coleta esperada, sistema acordado e nenhum ciclo concluído
- **THEN** Hoje e o menu indicam falha, há um aviso por incidente e uma recuperação bem-sucedida fecha a lacuna sem fabricar dados
- Test: integration — atraso, disco cheio, bloqueio, pausa e restauração com relógio controlado

### Requirement: Registro orientado por mudanças
Além da cadência de dois segundos, a captura SHALL observar as trocas do app em primeiro plano, manter ordem e duração e reconciliar eventos com amostras periódicas. Eventos repetidos MUST NOT gerar uma troca adicional.

#### Scenario: Troca entre amostras
- **WHEN** A muda para B por 600 ms e volta para A entre dois ciclos com os dois eventos disponíveis
- **THEN** a sequência conserva B, duas transições e nenhum tempo sobreposto
- Test: integration — adaptadores macOS e Windows com repetição e evento atrasado

### Requirement: Contexto simultâneo opcional
Quando habilitadas, faixas independentes SHALL distinguir janela visível, app aberto oculto, saída de som e uso de microfone por app. MUST informar sinais indisponíveis e coletar somente estado e identidade permitida. O coletor MUST NOT iniciar, prolongar ou finalizar gravação de áudio ou reunião.

#### Scenario: Ditado durante uma execução
- **WHEN** há som, uso de microfone e várias janelas durante o mesmo período
- **THEN** só uma faixa ocupa o primeiro plano, a origem de microfone não comprova chamada e não há comando para o gravador
- Test: integration — microfone do ditado, áudio de fundo e contador de chamadas do gravador
