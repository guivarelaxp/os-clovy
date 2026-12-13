# Spec Delta

## MODIFIED Requirements

### Requirement: Disponibilidade do motor local por plataforma
O motor Local SHALL oferecer exatamente Whisper large-v3-turbo, Parakeet Ultra, Fluid Speech Pro, Phonon-2.5 e Cohere Transcribe 2 Nano em Macs Apple Silicon compatíveis. Cada modelo MUST informar sua exigência de macOS e ficar indisponível quando incompatível. Groq e OpenRouter SHALL continuar disponíveis nas plataformas suportadas pelo app; preferências locais legadas em plataforma incompatível preservam a migração existente para Groq.

#### Scenario: Mac com Apple Silicon
- **WHEN** o usuário abre Configurações > Modelos num Mac com Apple Silicon e macOS 14+
- **THEN** a linha de Transcrição oferece Groq, OpenRouter e os modelos locais compatíveis

#### Scenario: Windows
- **WHEN** o usuário abre Configurações > Modelos no Windows
- **THEN** a linha de Transcrição oferece Groq e OpenRouter e nenhum controle de instalação de modelo aparece

#### Scenario: Configuração salva com Local em plataforma sem suporte
- **WHEN** `provider-settings.json` tem `transcriptionProvider: "local"` e o app abre numa plataforma sem suporte
- **THEN** o motor efetivo é Groq e a interface mostra Groq selecionado

Test: unit (Rust) — sanitização por plataforma; unit (frontend) — linha de Transcrição com flag de plataforma.

#### Scenario: Requisito específico de sistema
- **WHEN** o usuário está num Mac compatível com Ultra mas incompatível com outro modelo do catálogo
- **THEN** Ultra continua utilizável e o outro modelo informa o requisito sem iniciar download
- Test: unit — elegibilidade por modelo e sistema.

#### Scenario: Instalação opcional do Cohere Transcribe 2 Nano
- **WHEN** o usuário abre Modelos em macOS 14 ou posterior com Apple Silicon
- **THEN** a única opção Cohere é o Transcribe 2 Nano, com tamanho de 942.511.868 bytes, estado e ação de gerenciamento
- **AND** instalar, interromper, retomar ou remover o Nano preserva os arquivos dos outros modelos. O modelo em uso continua selecionado até a confirmação de uma escolha válida
- Test: integração de catálogo, configuração e instalação em pastas isoladas, além da interação pelo seletor.

### Requirement: Transcrição local sem rede
Com o motor Local escolhido, ditado, notas e prévia ao vivo SHALL usar o modelo local selecionado e sua identidade específica. Nenhuma requisição de transcrição MUST sair da máquina, nenhuma chave remota MUST ser exigida e limites exclusivos de provedores remotos MUST NOT se aplicar. Falha local MUST NOT trocar de provedor. Downloads e verificações de instalação são ações distintas da inferência local.

#### Scenario: Ditado sem chave Groq
- **WHEN** o motor é Local, não há chave Groq salva e o usuário dita
- **THEN** o texto transcrito localmente é colado e nenhuma requisição de transcrição sai da máquina

#### Scenario: Nota longa
- **WHEN** o motor é Local e uma gravação de 40 minutos termina
- **THEN** todos os trechos são transcritos localmente, sem pausa por limite de taxa, e a nota é gerada

#### Scenario: Turnos locais sem mistura entre turnos
- **WHEN** o motor é Local e a transcrição final processa turnos de uma nota
- **THEN** cada turno é enviado numa requisição local individual e recebe somente o texto dessa requisição
- **AND** o caminho Local não agrega turnos em pacotes, evitando que tempos imprecisos e a agregação de tokens por pausa de 400 ms atribuam texto a outro turno
- **AND** o caminho Groq mantém seus pacotes com intervalo fixo de 500 ms entre turnos e divisão pelos tempos dos segmentos; essa regra não é alterada pelo motor Local

#### Scenario: Prévia ao vivo
- **WHEN** o motor é Local, a prévia ao vivo está ligada e um trecho fica pronto
- **THEN** o trecho é transcrito localmente e aparece na prévia, sem orçamento de segundos por hora

#### Scenario: Idioma do ditado
- **WHEN** o idioma do ditado está configurado como português
- **THEN** o modelo local recebe a dica de idioma e devolve o texto em português

Test: integration (Rust) — transcritor local falso nos caminhos de ditado, nota, turnos individuais e prévia, com servidor sentinela de rede recebendo zero requisições; regressão com três turnos e tempos imprecisos confere atribuição individual e preserva o intervalo de 500 ms dos pacotes Groq; unit — pacer não é consultado com motor Local.

#### Scenario: Quatro motores com português
- **WHEN** cada um dos quatro modelos originais é instalado e selecionado numa plataforma compatível
- **THEN** uma fixture de fala em português produz texto por aquele modelo, sem chamada de transcrição remota
- Test: native — quatro inferências com áudio sintético público em diretório isolado, sem microfone do dono.

#### Scenario: Ditado e gravação longa com o Cohere Transcribe 2 Nano
- **WHEN** o usuário escolhe o Nano, dita em português ou envia áudio maior que uma janela do modelo
- **THEN** o motor local utiliza o Nano, preserva a fala do início e do fim e devolve tempos válidos dentro da duração do áudio
- **AND** sem idioma explícito, o Nano detecta o idioma, sem forçar inglês ou enviar o áudio a um serviço externo
- Test: integração do auxiliar nativo com fala sintética em português curta e longa, repetida offline com o Nano em diretório isolado no Mac mini.
