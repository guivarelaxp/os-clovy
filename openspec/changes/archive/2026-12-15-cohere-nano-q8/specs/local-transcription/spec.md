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
- **THEN** a única opção Cohere é o Transcribe 2 Nano, na versão quantizada Q8, com tamanho de 585.262.001 bytes, estado e ação de gerenciamento
- **AND** instalar, interromper, retomar ou remover o Nano preserva os arquivos dos outros modelos. O modelo em uso continua selecionado até a confirmação de uma escolha válida
- Test: integração de catálogo, configuração e instalação em pastas isoladas, além da interação pelo seletor.

## ADDED Requirements

### Requirement: Troca automática do Cohere Nano instalado pela versão quantizada
Uma instalação íntegra do Cohere Transcribe 2 Nano na versão anterior (F16, 942.511.868 bytes) SHALL continuar pronta e utilizável depois de atualizar o app, e o app SHALL trocá-la pela versão Q8 em segundo plano, sem ação do usuário. A troca SHALL reaproveitar do disco os arquivos idênticos entre as duas versões, baixar somente os que mudam e verificar o SHA-256 de todos antes de usar a versão nova.

#### Scenario: Atualização com o Nano instalado
- **WHEN** o app atualizado abre e encontra o Nano F16 íntegro
- **THEN** o Nano aparece "pronto" e transcreve normalmente com a versão anterior enquanto 361.259.104 bytes são baixados em segundo plano
- **AND** ao fim da verificação o app passa a usar a versão Q8, apaga os arquivos F16 e mostra 585.262.001 bytes ocupados
- Test: integration (Rust) — servidor HTTP falso e pasta temporária com instalação F16 sintética; confere que só os arquivos diferentes são pedidos ao servidor, os idênticos vêm do disco e os F16 somem só depois do recibo novo.

#### Scenario: Instalação nova
- **WHEN** o usuário instala o Nano num Mac que não tem a versão anterior
- **THEN** só os 17 arquivos da versão Q8 são baixados e nenhum arquivo F16 é criado
- Test: integration (Rust) — instalação em pasta vazia contra o servidor falso.

### Requirement: Troca do Cohere Nano sem interromper o uso
Durante a troca para a versão Q8, os arquivos da versão anterior MUST permanecer no disco e em uso até a nova estar completa e verificada, e MUST ser removidos depois disso. Falha, falta de rede ou fechamento do app MUST manter a versão anterior funcionando e permitir retomar depois. A troca MUST NOT interromper uma transcrição em andamento, alterar o motor ou o modelo escolhido, nem tocar nos arquivos dos outros modelos.

#### Scenario: Falha ou falta de rede durante a troca
- **WHEN** o download falha, um arquivo chega com SHA-256 diferente ou o app é fechado no meio da troca
- **THEN** o Nano continua "pronto" com a versão anterior, nenhuma transcrição falha por isso e a próxima abertura do app retoma a troca reaproveitando os arquivos íntegros
- Test: integration (Rust) — hash divergente, queda de conexão e reabertura com arquivos parciais.

#### Scenario: Transcrição durante a troca
- **WHEN** uma transcrição está em andamento com a versão anterior no momento em que a nova fica pronta
- **THEN** a transcrição termina com a versão anterior e a seguinte já usa a nova, sem erro e sem resultado misturado
- Test: integration (Rust) — transcrição bloqueada em fixture enquanto a troca conclui.

#### Scenario: Remoção durante a troca
- **WHEN** o usuário remove o Nano enquanto a troca está em andamento
- **THEN** a troca é cancelada e os arquivos das duas versões são apagados, seguindo as regras de remoção existentes
- Test: integration (Rust) — remoção concorrente com download em andamento.
