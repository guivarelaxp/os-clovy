# activity-attribution Specification

## Purpose

Permitir que uma pessoa reconstrua o trabalho por objetivo e corrija interpretações sem perder a sequência de aplicativos observada.

## Requirements

### Requirement: Identificação verificável de projeto
O Clovy SHALL reconhecer projeto por arquivo exposto pelo editor, pasta de trabalho e marcadores de raiz. MUST indicar origem e confiança e admitir projeto desconhecido quando os sinais forem insuficientes ou contraditórios.

#### Scenario: Dois projetos com o mesmo nome
- **WHEN** dois arquivos de raízes Git distintas têm o mesmo nome de pasta e o editor expõe os documentos
- **THEN** os projetos permanecem distintos e o detalhe explica a origem sem expor o caminho completo na visão geral
- Test: unit — raízes aninhadas, permissões e homônimos

### Requirement: Integrações opcionais por objetivo
Com autorização por fonte, o Clovy SHALL relacionar conversas do Zeron, páginas do Aside, repositórios e PRs do GitHub, itens do Linear e conversas identificáveis do Telegram por referências estáveis. MUST indicar fonte indisponível, omitir conteúdo privado e manter a coleta local independente.

#### Scenario: Acompanhamento de uma entrega
- **WHEN** conversa, página de validação e PR autorizado remetem ao mesmo item
- **THEN** a atividade aparece no mesmo projeto com referências verificáveis, sem converter o estado do PR em prova de aprovação do cliente
- Test: integration — fontes simuladas, revogação e referência ambígua

### Requirement: Sessões por objetivo
O sistema SHALL agrupar registros por objetivo preservando a sequência original. Interrupções menores que dois minutos podem permanecer no bloco, mantendo seu tempo e categoria próprios. Um objetivo diferente confirmado ou lacuna superior a cinco minutos MUST separar blocos. Trocas de aplicativo e de objetivo MUST ter contagens distintas.

#### Scenario: Validação no navegador
- **WHEN** a pessoa usa Zeron, Aside e Zeron no mesmo item com uma consulta pessoal de 45 segundos entre eles
- **THEN** há um bloco principal, todas as transições continuam inspecionáveis e os 45 segundos ficam fora do total do projeto
- Test: unit — interrupções de 119 e 120 segundos, retorno e troca confirmada

### Requirement: Correção manual e regras reversíveis
O usuário SHALL poder rotular registros e intervalos, dividir ou unir blocos e criar regras por app, título, caminho ou URL limpa. MUST haver prévia de alcance histórico, prioridade explícita, desfazer e opção de aplicar só dali em diante. Sugestões aprendidas de correções MUST aguardar aceite. Múltiplas etiquetas MUST preservar um único total.

#### Scenario: Corrigir sem perder evidência
- **WHEN** uma regra afeta três registros e um já tem correção manual
- **THEN** a prévia sinaliza o conflito, a correção prevalece, os dois restantes mudam após confirmação e desfazer restaura os resultados anteriores
- Test: integration — reclassificação, atualização dos resumos e consulta de evidência

### Requirement: Sessão intencional
O usuário SHALL poder iniciar uma sessão com etiqueta e término manual ou programado, configurar interrupção por ausência e recuperar um término automático indevido. A sessão MUST respeitar pausa, privacidade e lacunas, inclusive após reinício, sem efeito sobre gravações de áudio.

#### Scenario: Sessão esquecida
- **WHEN** o computador fica suspenso além do limite configurado e volta no dia seguinte
- **THEN** a sessão termina no início da suspensão, há aviso com opção de corrigir e a noite fica fora do total
- Test: integration — relógio controlado com reinício e retomada
